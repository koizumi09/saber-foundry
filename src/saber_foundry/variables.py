"""Graph variable sidecar (``flow.vars``) loading and validation.

Graph variables are either language agnostic (canonical Saber types, including
the ``queue`` resource) or language specific (Python values with inferred types,
Rust values with explicitly declared Rust types).  All value variables are
mutable shared state for the lifetime of one graph activation.
"""

from __future__ import annotations

import copy
import json
from dataclasses import dataclass
from pathlib import Path
from typing import Any

from .diagnostics import Diagnostic
from .types import TypeParseError, TypeSpec, format_type, parse_type

VARS_SUFFIX = ".vars"
DEFAULT_QUEUE_CAPACITY = 64
SUPPORTED_ON_FULL = frozenset({"error", "wait"})
DEFAULT_ON_FULL = "error"
SUPPORTED_VARIABLE_LANGUAGES = frozenset({"python", "rust"})
SUPPORTED_VARIABLE_TYPES = frozenset(
    {"queue", "bool", "int", "float", "string", "bytes", "any", "list", "map"}
)

_MISSING = object()

_RUST_INT_TYPES = frozenset(
    {
        "i8",
        "i16",
        "i32",
        "i64",
        "i128",
        "isize",
        "u8",
        "u16",
        "u32",
        "u64",
        "u128",
        "usize",
    }
)
_RUST_FLOAT_TYPES = frozenset({"f32", "f64"})


@dataclass(frozen=True, slots=True)
class GraphVariable:
    id: str
    name: str
    type: str
    capacity: int = DEFAULT_QUEUE_CAPACITY
    kind: str = "queue"
    on_full: str = DEFAULT_ON_FULL
    language: str | None = None
    declared_type: str | None = None
    initial_value: object | None = None

    @property
    def is_queue(self) -> bool:
        return self.kind == "queue" or self.type == "queue"

    @property
    def is_language_specific(self) -> bool:
        return self.language is not None


def variables_path_for(graph_path: Path) -> Path:
    return graph_path.with_suffix(VARS_SUFFIX)


# ---------------------------------------------------------------------------
# Type helpers
# ---------------------------------------------------------------------------


def _parse_value_type(text: str) -> TypeSpec:
    spec = parse_type(text)
    if spec.kind in {"queue", "callable", "job"}:
        raise TypeParseError(
            f"type {text!r} is a resource type; use 'queue' only for queue variables"
        )
    return spec


def infer_python_type(value: object) -> str:
    """Infer the canonical Saber type of a Python/JSON value."""
    if value is None:
        return "any"
    if isinstance(value, bool):
        return "bool"
    if isinstance(value, int):
        return "int"
    if isinstance(value, float):
        return "float"
    if isinstance(value, str):
        return "string"
    if isinstance(value, (bytes, bytearray)):
        return "bytes"
    if isinstance(value, (list, tuple)):
        if not value:
            return "list<any>"
        item_types = {infer_python_type(item) for item in value}
        if len(item_types) == 1:
            item_type = next(iter(item_types))
            if item_type != "any":
                return f"list<{item_type}>"
        return "list<any>"
    if isinstance(value, dict):
        if not value or not all(isinstance(key, str) for key in value):
            return "map<string, any>"
        value_types = {infer_python_type(item) for item in value.values()}
        if len(value_types) == 1:
            value_type = next(iter(value_types))
            if value_type != "any":
                return f"map<string, {value_type}>"
        return "map<string, any>"
    return "any"


class _RustTypeParser:
    def __init__(self, text: str) -> None:
        self.text = text
        self.pos = 0

    def parse(self) -> str:
        result = self._parse_type()
        self._skip_ws()
        if self.pos != len(self.text):
            raise ValueError(
                f"unexpected trailing input at position {self.pos + 1}"
            )
        return result

    def _skip_ws(self) -> None:
        while self.pos < len(self.text) and self.text[self.pos].isspace():
            self.pos += 1

    def _peek(self) -> str | None:
        self._skip_ws()
        return self.text[self.pos] if self.pos < len(self.text) else None

    def _expect(self, char: str) -> None:
        self._skip_ws()
        if self.pos >= len(self.text) or self.text[self.pos] != char:
            raise ValueError(f"expected {char!r} at position {self.pos + 1}")
        self.pos += 1

    def _identifier(self) -> str:
        self._skip_ws()
        start = self.pos
        while self.pos < len(self.text):
            char = self.text[self.pos]
            if char.isalnum() or char == "_":
                self.pos += 1
            else:
                break
        if start == self.pos:
            raise ValueError(f"expected a type name at position {self.pos + 1}")
        return self.text[start : self.pos]

    def _parse_type(self) -> str:
        self._skip_ws()
        if self._peek() == "&":
            self.pos += 1
            self._skip_ws()
            if self._peek() == "'":
                # Skip a lifetime such as 'static.
                self.pos += 1
                while self.pos < len(self.text) and (
                    self.text[self.pos].isalnum() or self.text[self.pos] == "_"
                ):
                    self.pos += 1
            return self._parse_type()
        name = self._identifier()
        if name == "bool":
            return "bool"
        if name in _RUST_INT_TYPES or name == "int":
            return "int"
        if name in _RUST_FLOAT_TYPES or name == "float":
            return "float"
        if name in {"String", "str", "string"}:
            return "string"
        if name in {"bytes", "Bytes"}:
            return "bytes"
        if name in {"any", "SaberValue"}:
            return "any"
        if name in {"Vec", "list"}:
            self._expect("<")
            inner_name = self._peek_identifier()
            inner = self._parse_type()
            self._expect(">")
            if name == "Vec" and inner_name == "u8":
                return "bytes"
            return f"list<{inner}>"
        if name in {"HashMap", "BTreeMap", "map"}:
            self._expect("<")
            key = self._parse_type()
            if key != "string":
                raise ValueError("map keys must be String")
            self._expect(",")
            value = self._parse_type()
            self._expect(">")
            return f"map<string, {value}>"
        raise ValueError(
            f"unsupported Rust type '{name}'; supported types include bool, "
            "integer types, float types, String/&str, Vec<T>, "
            "HashMap<String, T>, and BTreeMap<String, T>"
        )

    def _peek_identifier(self) -> str:
        self._skip_ws()
        start = self.pos
        pos = self.pos
        while pos < len(self.text):
            char = self.text[pos]
            if char.isalnum() or char == "_":
                pos += 1
            else:
                break
        return self.text[start:pos]


def parse_rust_variable_type(text: str) -> str:
    """Map an explicitly declared Rust type to its canonical Saber type."""
    if not isinstance(text, str) or not text.strip():
        raise ValueError("Rust variables require an explicit type")
    return _RustTypeParser(text.strip()).parse()


def default_value_for_type(type_name: str) -> object:
    spec = _parse_value_type(type_name)
    if spec.kind == "bool":
        return False
    if spec.kind == "int":
        return 0
    if spec.kind == "float":
        return 0.0
    if spec.kind == "string":
        return ""
    if spec.kind == "bytes":
        return b""
    if spec.kind == "any":
        return None
    if spec.kind == "list":
        return []
    if spec.kind == "map":
        return {}
    raise ValueError(f"unsupported variable type {type_name!r}")


def coerce_value_for_type(
    value: object,
    type_name: str,
    *,
    from_json: bool = False,
) -> object:
    """Validate and convert a value to the canonical type's runtime value."""
    spec = _parse_value_type(type_name)
    return _coerce_value(value, spec, from_json=from_json, path="value")


def _coerce_value(
    value: object,
    spec: TypeSpec,
    *,
    from_json: bool,
    path: str,
) -> object:
    if spec.kind == "any":
        return copy.deepcopy(value)
    if spec.kind == "bool":
        if not isinstance(value, bool):
            raise ValueError(f"{path} must be bool, got {type(value).__name__}")
        return value
    if spec.kind == "int":
        if isinstance(value, bool) or not isinstance(value, int):
            raise ValueError(f"{path} must be int, got {type(value).__name__}")
        return value
    if spec.kind == "float":
        if isinstance(value, bool) or not isinstance(value, (int, float)):
            raise ValueError(f"{path} must be float, got {type(value).__name__}")
        return float(value)
    if spec.kind == "string":
        if not isinstance(value, str):
            raise ValueError(f"{path} must be string, got {type(value).__name__}")
        return value
    if spec.kind == "bytes":
        if isinstance(value, (bytes, bytearray)):
            return bytes(value)
        if from_json and isinstance(value, str):
            return value.encode("utf-8")
        if from_json and isinstance(value, list) and all(
            isinstance(item, int) and not isinstance(item, bool) and 0 <= item <= 255
            for item in value
        ):
            return bytes(value)
        raise ValueError(f"{path} must be bytes, got {type(value).__name__}")
    if spec.kind == "list":
        if not isinstance(value, (list, tuple)):
            raise ValueError(f"{path} must be a list, got {type(value).__name__}")
        return [
            _coerce_value(item, spec.args[0], from_json=from_json, path=f"{path}[{index}]")
            for index, item in enumerate(value)
        ]
    if spec.kind == "map":
        if not isinstance(value, dict):
            raise ValueError(f"{path} must be a map, got {type(value).__name__}")
        result: dict[str, object] = {}
        for key, item in value.items():
            if not isinstance(key, str):
                raise ValueError(f"{path} keys must be string, got {type(key).__name__}")
            result[key] = _coerce_value(
                item, spec.args[0], from_json=from_json, path=f"{path}[{key!r}]"
            )
        return result
    raise ValueError(f"unsupported variable type {format_type(spec)!r}")


def _diagnostic(code: str, path_name: str, message: str) -> Diagnostic:
    return Diagnostic(
        code=code,
        message=f"{path_name}: {message}",
        severity="error",
    )


def load_graph_variables(
    graph_path: Path,
) -> tuple[dict[str, GraphVariable], list[Diagnostic]]:
    """Load ``<graph>.vars`` sidecar declarations. Missing file means no variables."""
    path = variables_path_for(graph_path)
    diagnostics: list[Diagnostic] = []
    if not path.is_file():
        return {}, diagnostics
    try:
        raw = json.loads(path.read_text(encoding="utf-8"))
    except (OSError, json.JSONDecodeError) as exc:
        diagnostics.append(
            _diagnostic(
                "vars-invalid",
                path.name,
                f"invalid graph variables JSON: {exc}",
            )
        )
        return {}, diagnostics
    if not isinstance(raw, dict):
        diagnostics.append(
            _diagnostic("vars-invalid", path.name, "root must be a JSON object")
        )
        return {}, diagnostics
    version = raw.get("version", 1)
    if version != 1:
        diagnostics.append(
            _diagnostic(
                "vars-version",
                path.name,
                f"unsupported vars version {version!r}",
            )
        )
    raw_vars = raw.get("variables", [])
    if not isinstance(raw_vars, list):
        diagnostics.append(
            _diagnostic("vars-invalid", path.name, "'variables' must be an array")
        )
        return {}, diagnostics
    variables: dict[str, GraphVariable] = {}
    seen_ids: set[str] = set()
    for index, entry in enumerate(raw_vars):
        if not isinstance(entry, dict):
            diagnostics.append(
                _diagnostic(
                    "vars-invalid",
                    path.name,
                    f"variables[{index}] must be an object",
                )
            )
            continue
        var_id = entry.get("id")
        name = entry.get("name")
        if not isinstance(var_id, str) or not var_id.strip():
            diagnostics.append(
                _diagnostic(
                    "vars-invalid",
                    path.name,
                    f"variables[{index}].id must be a non-empty string",
                )
            )
            continue
        if not isinstance(name, str) or not name.strip():
            diagnostics.append(
                _diagnostic(
                    "vars-invalid",
                    path.name,
                    f"variable '{var_id}' needs a non-empty name",
                )
            )
            continue
        var_id = var_id.strip()
        name = name.strip()
        if var_id in seen_ids or name in variables:
            diagnostics.append(
                _diagnostic(
                    "vars-duplicate",
                    path.name,
                    f"duplicate variable id '{var_id}' or name '{name}'",
                )
            )
            continue

        language_raw = entry.get("language")
        language: str | None = None
        if language_raw is not None:
            if not isinstance(language_raw, str) or language_raw not in SUPPORTED_VARIABLE_LANGUAGES:
                diagnostics.append(
                    _diagnostic(
                        "vars-language",
                        path.name,
                        f"variable '{name}' has unsupported language {language_raw!r}; "
                        "supported languages are: "
                        + ", ".join(sorted(SUPPORTED_VARIABLE_LANGUAGES)),
                    )
                )
                continue
            language = language_raw

        raw_type = entry.get("type")
        initializer = entry.get("initializer", {})
        if not isinstance(initializer, dict):
            diagnostics.append(
                _diagnostic(
                    "vars-initializer",
                    path.name,
                    f"variable '{name}' initializer must be an object",
                )
            )
            continue

        if language is None and raw_type == "queue":
            capacity = initializer.get("capacity", DEFAULT_QUEUE_CAPACITY)
            if isinstance(capacity, bool) or not isinstance(capacity, int) or capacity < 1:
                diagnostics.append(
                    _diagnostic(
                        "vars-capacity",
                        path.name,
                        f"variable '{name}' capacity must be a positive integer",
                    )
                )
                capacity = DEFAULT_QUEUE_CAPACITY
            on_full = initializer.get("onFull", DEFAULT_ON_FULL)
            if not isinstance(on_full, str) or on_full not in SUPPORTED_ON_FULL:
                diagnostics.append(
                    _diagnostic(
                        "vars-on-full",
                        path.name,
                        f"variable '{name}' onFull must be one of: "
                        + ", ".join(sorted(SUPPORTED_ON_FULL)),
                    )
                )
                on_full = DEFAULT_ON_FULL
            seen_ids.add(var_id)
            variables[name] = GraphVariable(
                id=var_id,
                name=name,
                type="queue",
                capacity=capacity,
                kind="queue",
                on_full=on_full,
            )
            continue

        raw_value = initializer.get("value", _MISSING)
        if language == "python":
            if raw_type is not None and not isinstance(raw_type, str):
                diagnostics.append(
                    _diagnostic(
                        "vars-type",
                        path.name,
                        f"variable '{name}' type must be a string",
                    )
                )
                continue
            inferred = infer_python_type(None if raw_value is _MISSING else raw_value)
            if (
                isinstance(raw_type, str)
                and raw_type.strip()
                and raw_type.strip() != "any"
                and raw_type.strip() != inferred
            ):
                diagnostics.append(
                    _diagnostic(
                        "vars-type",
                        path.name,
                        f"Python variable '{name}' type is inferred from its initializer "
                        f"value as '{inferred}', not '{raw_type.strip()}'",
                    )
                )
                continue
            value = None if raw_value is _MISSING else raw_value
            try:
                initial_value = coerce_value_for_type(value, inferred, from_json=True)
            except (ValueError, TypeParseError) as exc:
                diagnostics.append(
                    _diagnostic(
                        "vars-value",
                        path.name,
                        f"variable '{name}' initializer value is invalid: {exc}",
                    )
                )
                continue
            seen_ids.add(var_id)
            variables[name] = GraphVariable(
                id=var_id,
                name=name,
                type=inferred,
                kind="value",
                language="python",
                initial_value=initial_value,
            )
            continue

        if language == "rust":
            if not isinstance(raw_type, str) or not raw_type.strip():
                diagnostics.append(
                    _diagnostic(
                        "vars-type",
                        path.name,
                        f"Rust variable '{name}' needs an explicit type",
                    )
                )
                continue
            try:
                canonical = parse_rust_variable_type(raw_type)
            except ValueError as exc:
                diagnostics.append(
                    _diagnostic(
                        "vars-type",
                        path.name,
                        f"Rust variable '{name}' has invalid type {raw_type!r}: {exc}",
                    )
                )
                continue
            try:
                if raw_value is _MISSING:
                    initial_value = default_value_for_type(canonical)
                else:
                    initial_value = coerce_value_for_type(
                        raw_value, canonical, from_json=True
                    )
            except (ValueError, TypeParseError) as exc:
                diagnostics.append(
                    _diagnostic(
                        "vars-value",
                        path.name,
                        f"Rust variable '{name}' initializer value is invalid: {exc}",
                    )
                )
                continue
            seen_ids.add(var_id)
            variables[name] = GraphVariable(
                id=var_id,
                name=name,
                type=canonical,
                kind="value",
                language="rust",
                declared_type=raw_type.strip(),
                initial_value=initial_value,
            )
            continue

        # Language-agnostic value variable.
        if not isinstance(raw_type, str) or not raw_type.strip():
            diagnostics.append(
                _diagnostic(
                    "vars-type",
                    path.name,
                    f"variable '{name}' needs a type",
                )
            )
            continue
        type_text = raw_type.strip()
        try:
            spec = _parse_value_type(type_text)
            canonical = format_type(spec)
        except TypeParseError as exc:
            diagnostics.append(
                _diagnostic(
                    "vars-type",
                    path.name,
                    f"variable '{name}' has unsupported type {raw_type!r}: {exc}",
                )
            )
            continue
        try:
            if raw_value is _MISSING:
                initial_value = default_value_for_type(canonical)
            else:
                initial_value = coerce_value_for_type(
                    raw_value, canonical, from_json=True
                )
        except (ValueError, TypeParseError) as exc:
            diagnostics.append(
                _diagnostic(
                    "vars-value",
                    path.name,
                    f"variable '{name}' initializer value is invalid: {exc}",
                )
            )
            continue
        seen_ids.add(var_id)
        variables[name] = GraphVariable(
            id=var_id,
            name=name,
            type=canonical,
            kind="value",
            initial_value=initial_value,
        )
    return variables, diagnostics
