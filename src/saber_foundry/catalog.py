"""Loading and validation of ``.saber`` node catalogs."""

from __future__ import annotations

import ast
import json
import os
import re
from dataclasses import dataclass
from enum import StrEnum
from pathlib import Path
from typing import Any

from .canonical import CanonicalError, coerce_canonical_value
from .types import RESOURCE_TYPES, TypeParseError, parse_type

SABER_FILE = ".saber"
_RESERVED_NODE_NAMES = frozenset(
    {
        "start", "branch", "return", "literal", "fork", "join", "sequence",
        "emit", "listen", "var", "queue_add", "queue_pop", "queue_close",
        "queue_wait", "activation", "callable_runner", "await", "break_tuple",
    }
)

_SCRIPT_REQUIRED_FIELDS = frozenset(
    {"language", "languageVersion", "script", "exec", "inputs", "outputs"}
)
_SCRIPT_ALLOWED_FIELDS = _SCRIPT_REQUIRED_FIELDS | frozenset({"error", "kind", "files"})
_GRAPH_REQUIRED_FIELDS = frozenset({"kind", "graph", "exec", "inputs", "outputs"})
_GRAPH_ALLOWED_FIELDS = _GRAPH_REQUIRED_FIELDS | frozenset({"error"})
_PIN_FIELDS = frozenset({"name", "type"})
_PIN_ALLOWED_FIELDS = frozenset({"name", "type", "default"})
_EXEC_FIELDS = frozenset({"in", "out"})
_SKIP_DIRS = frozenset(
    {".git", ".obsidian", ".venv", "venv", "__pycache__", "node_modules"}
)


class CatalogError(Exception):
    """Raised when a catalog or one of its referenced scripts is invalid."""


SUPPORTED_LANGUAGES = frozenset({"python", "rust"})
_RUST_IDENTIFIER = re.compile(r"^[A-Za-z_][A-Za-z0-9_]*$")
_RUST_KEYWORDS = frozenset(
    {
        "as", "break", "const", "continue", "crate", "else", "enum",
        "extern", "false", "fn", "for", "if", "impl", "in", "let",
        "loop", "match", "mod", "move", "mut", "pub", "ref", "return",
        "self", "Self", "static", "struct", "super", "trait", "true",
        "type", "unsafe", "use", "where", "while", "async", "await",
        "dyn", "abstract", "become", "box", "do", "final", "macro",
        "override", "priv", "typeof", "unsized", "virtual", "yield",
        "try", "union", "gen",
    }
)


def _validate_script_pin_types(
    inputs: tuple[PinSpec, ...],
    outputs: tuple[PinSpec, ...],
    path: Path,
    context: str,
) -> None:
    for side, pins in (("inputs", inputs), ("outputs", outputs)):
        for index, pin in enumerate(pins):
            type_text = pin.type.strip()
            if type_text in RESOURCE_TYPES:
                raise _error(
                    path,
                    f"{context}.{side}[{index}].type: resource type "
                    f"'{type_text}' is not allowed on script nodes",
                )
            try:
                parsed = parse_type(type_text)
            except TypeParseError:
                continue
            if parsed.contains_resource:
                raise _error(
                    path,
                    f"{context}.{side}[{index}].type: resource types are not "
                    "allowed on script nodes",
                )


def _validate_rust_node_contract(
    node_name: str,
    inputs: tuple[PinSpec, ...],
    outputs: tuple[PinSpec, ...],
    path: Path,
    context: str,
) -> None:
    if not _RUST_IDENTIFIER.match(node_name) or node_name in _RUST_KEYWORDS:
        raise _error(
            path,
            f"{context}: Rust node name '{node_name}' must be a valid Rust "
            "function identifier",
        )
    _validate_script_pin_types(inputs, outputs, path, context)
    for side, pins in (("inputs", inputs), ("outputs", outputs)):
        for index, pin in enumerate(pins):
            try:
                parse_type(pin.type)
            except TypeParseError as exc:
                raise _error(
                    path, f"{context}.{side}[{index}].type: {exc}"
                ) from exc


class NodeKind(StrEnum):
    SCRIPT = "script"
    GRAPH = "graph"


@dataclass(frozen=True, slots=True)
class PinSpec:
    name: str
    type: str
    has_default: bool = False
    default: Any = None


@dataclass(frozen=True, slots=True)
class ExecSpec:
    inputs: int
    outputs: int


@dataclass(frozen=True, slots=True)
class NodeSpec:
    name: str
    language: str | None
    language_version: str | None
    script: Path | None
    exec: ExecSpec
    inputs: tuple[PinSpec, ...]
    outputs: tuple[PinSpec, ...]
    error: PinSpec | None = None
    kind: NodeKind = NodeKind.SCRIPT
    graph: Path | None = None
    files: tuple[Path, ...] = ()
    catalog_dir: Path | None = None

    @property
    def is_graph(self) -> bool:
        return self.kind is NodeKind.GRAPH


@dataclass(frozen=True, slots=True)
class Catalog:
    path: Path
    nodes: dict[str, NodeSpec]


def _error(path: Path, message: str) -> CatalogError:
    return CatalogError(f"{path}: {message}")


def _require_object(value: Any, path: Path, context: str) -> dict[str, Any]:
    if not isinstance(value, dict):
        raise _error(path, f"{context} must be an object")
    return value


def _require_keys(
    value: dict[str, Any],
    required: frozenset[str],
    allowed: frozenset[str],
    path: Path,
    context: str,
) -> None:
    keys = set(value)
    missing = sorted(required - keys)
    unknown = sorted(keys - allowed)
    if missing:
        raise _error(path, f"{context} is missing required field(s): {', '.join(missing)}")
    if unknown:
        raise _error(path, f"{context} has unknown field(s): {', '.join(unknown)}")


def _require_string(value: Any, path: Path, context: str) -> str:
    if not isinstance(value, str) or not value.strip():
        raise _error(path, f"{context} must be a non-empty string")
    return value


def _require_count(value: Any, path: Path, context: str) -> int:
    if isinstance(value, bool) or not isinstance(value, int) or value < 0:
        raise _error(path, f"{context} must be a non-negative integer")
    return value


def _parse_pins(
    value: Any,
    path: Path,
    context: str,
    *,
    allow_defaults: bool,
) -> tuple[PinSpec, ...]:
    if not isinstance(value, list):
        raise _error(path, f"{context} must be an array")
    pins: list[PinSpec] = []
    seen: set[str] = set()
    for index, raw_pin in enumerate(value):
        pin_context = f"{context}[{index}]"
        pin_obj = _require_object(raw_pin, path, pin_context)
        _require_keys(pin_obj, _PIN_FIELDS, _PIN_ALLOWED_FIELDS, path, pin_context)
        name = _require_string(pin_obj["name"], path, f"{pin_context}.name")
        type_name = _require_string(pin_obj["type"], path, f"{pin_context}.type")
        if name in seen:
            raise _error(path, f"{context} has duplicate pin name '{name}'")
        seen.add(name)
        has_default = "default" in pin_obj
        default: object | None = None
        if has_default:
            if not allow_defaults:
                raise _error(
                    path,
                    f"{pin_context}.default: defaults are only allowed on input pins",
                )
            try:
                parsed_type = parse_type(type_name.strip())
            except TypeParseError as exc:
                raise _error(path, f"{pin_context}.type: {exc}") from exc
            if parsed_type.is_resource or parsed_type.contains_resource:
                raise _error(
                    path,
                    f"{pin_context}.default: resource types cannot have default values",
                )
            try:
                default = coerce_canonical_value(
                    pin_obj["default"],
                    parsed_type,
                    source="json",
                    path=f"{pin_context}.default",
                )
            except (CanonicalError, ValueError) as exc:
                raise _error(path, f"{pin_context}.default: {exc}") from exc
        pins.append(
            PinSpec(
                name=name,
                type=type_name,
                has_default=has_default,
                default=default,
            )
        )
    return tuple(pins)


def _parse_exec(entry: dict[str, Any], path: Path, context: str) -> tuple[int, int, ExecSpec]:
    exec_obj = _require_object(entry["exec"], path, f"{context}.exec")
    _require_keys(exec_obj, _EXEC_FIELDS, _EXEC_FIELDS, path, f"{context}.exec")
    exec_in = _require_count(exec_obj["in"], path, f"{context}.exec.in")
    exec_out = _require_count(exec_obj["out"], path, f"{context}.exec.out")
    return exec_in, exec_out, ExecSpec(inputs=exec_in, outputs=exec_out)


def _parse_error(
    entry: dict[str, Any],
    path: Path,
    context: str,
    exec_in: int,
    exec_out: int,
    outputs: tuple[PinSpec, ...],
) -> PinSpec | None:
    if "error" not in entry or entry["error"] is None:
        return None
    error_context = f"{context}.error"
    error_obj = _require_object(entry["error"], path, error_context)
    _require_keys(error_obj, _PIN_FIELDS, _PIN_FIELDS, path, error_context)
    error_name = _require_string(error_obj["name"], path, f"{error_context}.name")
    error_type = _require_string(error_obj["type"], path, f"{error_context}.type")
    if any(pin.name == error_name for pin in outputs):
        raise _error(
            path,
            f"{error_context}.name '{error_name}' conflicts with an output pin name",
        )
    if exec_in == 0 and exec_out == 0:
        raise _error(
            path,
            f"{error_context} requires at least one normal exec pin",
        )
    return PinSpec(name=error_name, type=error_type)


def _top_level_functions(script: Path) -> frozenset[str]:
    try:
        source = script.read_text(encoding="utf-8")
    except OSError as exc:
        raise _error(script, f"cannot read script: {exc.strerror or exc}") from exc
    try:
        tree = ast.parse(source, filename=str(script))
    except SyntaxError as exc:
        location = f"line {exc.lineno}" if exc.lineno is not None else "unknown line"
        raise _error(script, f"Python syntax error ({location}): {exc.msg}") from exc
    return frozenset(
        node.name
        for node in tree.body
        if isinstance(node, (ast.FunctionDef, ast.AsyncFunctionDef))
    )


def _parse_node_files(
    raw_files: Any,
    catalog_path: Path,
    context: str,
) -> tuple[Path, ...]:
    if raw_files is None:
        return ()
    if not isinstance(raw_files, list):
        raise _error(catalog_path, f"{context}.files must be an array of relative paths")
    catalog_dir = catalog_path.parent.resolve()
    collected: list[Path] = []
    seen: set[Path] = set()
    skip_dirs = frozenset({"__pycache__", ".git", ".venv", "venv", "node_modules"})
    for index, raw in enumerate(raw_files):
        entry_context = f"{context}.files[{index}]"
        if not isinstance(raw, str) or not raw.strip():
            raise _error(catalog_path, f"{entry_context} must be a non-empty string")
        relative = Path(raw)
        if relative.is_absolute():
            raise _error(catalog_path, f"{entry_context} must be a relative path")
        target = (catalog_path.parent / relative).resolve()
        try:
            target.relative_to(catalog_dir)
        except ValueError as exc:
            raise _error(
                catalog_path,
                f"{entry_context}: helper path must stay inside the catalog directory",
            ) from exc
        if not target.exists():
            raise _error(catalog_path, f"{entry_context}: path not found: {target}")
        if target.is_file():
            candidates = [target]
        elif target.is_dir():
            candidates = []
            for dirpath, dirnames, filenames in os.walk(target):
                dirnames[:] = sorted(
                    name for name in dirnames if name not in skip_dirs
                )
                for filename in sorted(filenames):
                    if filename.endswith((".pyc", ".pyo")):
                        continue
                    candidates.append(Path(dirpath) / filename)
        else:
            raise _error(catalog_path, f"{entry_context}: not a file or directory: {target}")
        for candidate in candidates:
            resolved = candidate.resolve()
            if resolved not in seen:
                seen.add(resolved)
                collected.append(resolved)
    return tuple(sorted(collected, key=lambda item: item.as_posix()))


def _parse_node_entry(
    node_name: str,
    raw_entry: Any,
    path: Path,
    function_cache: dict[Path, frozenset[str]],
) -> NodeSpec:
    context = f"nodes.{node_name}"
    if not node_name.strip():
        raise _error(path, "node names must be non-empty")
    if node_name in _RESERVED_NODE_NAMES:
        raise _error(
            path,
            f"node name '{node_name}' is reserved for a built-in node",
        )

    entry = _require_object(raw_entry, path, context)
    raw_kind = entry.get("kind", NodeKind.SCRIPT)
    if not isinstance(raw_kind, str) or raw_kind not in {
        NodeKind.SCRIPT,
        NodeKind.GRAPH,
    }:
        raise _error(path, f"{context}.kind must be 'script' or 'graph'")
    kind = NodeKind(raw_kind)

    if kind is NodeKind.SCRIPT:
        _require_keys(entry, _SCRIPT_REQUIRED_FIELDS, _SCRIPT_ALLOWED_FIELDS, path, context)
    else:
        _require_keys(entry, _GRAPH_REQUIRED_FIELDS, _GRAPH_ALLOWED_FIELDS, path, context)

    exec_in, exec_out, exec_spec = _parse_exec(entry, path, context)
    inputs = _parse_pins(
        entry["inputs"], path, f"{context}.inputs", allow_defaults=True
    )
    outputs = _parse_pins(
        entry["outputs"], path, f"{context}.outputs", allow_defaults=False
    )
    error = _parse_error(entry, path, context, exec_in, exec_out, outputs)

    if kind is NodeKind.SCRIPT:
        language = _require_string(entry["language"], path, f"{context}.language")
        if language not in SUPPORTED_LANGUAGES:
            raise _error(
                path,
                f"{context}.language '{language}' is not supported; "
                f"expected one of: {', '.join(sorted(SUPPORTED_LANGUAGES))}",
            )
        language_version = _require_string(
            entry["languageVersion"], path, f"{context}.languageVersion"
        )
        script_value = _require_string(entry["script"], path, f"{context}.script")
        relative_script = Path(script_value)
        if relative_script.is_absolute():
            raise _error(path, f"{context}.script must be a relative path")
        script = (path.parent / relative_script).resolve()
        if not script.is_file():
            raise _error(path, f"{context}.script: script file not found: {script}")

        files = _parse_node_files(entry.get("files"), path, context)
        if language == "python":
            _validate_script_pin_types(inputs, outputs, path, context)
            if script not in function_cache:
                function_cache[script] = _top_level_functions(script)
            if node_name not in function_cache[script]:
                raise _error(
                    path,
                    f"{context}: script {script} has no top-level function named "
                    f"'{node_name}'",
                )
        else:
            _validate_rust_node_contract(
                node_name, inputs, outputs, path, context
            )
        return NodeSpec(
            name=node_name,
            language=language,
            language_version=language_version,
            script=script,
            exec=exec_spec,
            inputs=inputs,
            outputs=outputs,
            error=error,
            kind=NodeKind.SCRIPT,
            graph=None,
            files=files,
            catalog_dir=path.parent.resolve(),
        )

    graph_value = _require_string(entry["graph"], path, f"{context}.graph")
    relative_graph = Path(graph_value)
    if relative_graph.is_absolute():
        raise _error(path, f"{context}.graph must be a relative path")
    graph_path = (path.parent / relative_graph).resolve()
    if not graph_path.is_file():
        raise _error(path, f"{context}.graph: graph file not found: {graph_path}")
    if graph_path.suffix != ".excalidraw":
        raise _error(path, f"{context}.graph must point to an .excalidraw file")
    if (exec_in, exec_out) not in ((0, 0), (1, 1)):
        raise _error(
            path,
            f"{context}.exec: graph nodes must have exec in/out of 0/0 (pure) or 1/1 (control)",
        )
    if exec_in == 0 and exec_out == 0 and not outputs:
        raise _error(
            path,
            f"{context}: pure graph nodes require at least one output",
        )
    return NodeSpec(
        name=node_name,
        language=None,
        language_version=None,
        script=None,
        exec=exec_spec,
        inputs=inputs,
        outputs=outputs,
        error=error,
        kind=NodeKind.GRAPH,
        graph=graph_path,
    )


def _read_catalog_nodes(path: Path) -> dict[str, Any]:
    try:
        raw = path.read_text(encoding="utf-8")
    except OSError as exc:
        raise _error(path, f"cannot read catalog: {exc.strerror or exc}") from exc
    try:
        data = json.loads(raw)
    except json.JSONDecodeError as exc:
        raise _error(
            path,
            f"invalid JSON at line {exc.lineno}, column {exc.colno}: {exc.msg}",
        ) from exc

    top = _require_object(data, path, "catalog")
    _require_keys(top, frozenset({"nodes"}), frozenset({"nodes"}), path, "catalog")
    return _require_object(top["nodes"], path, "nodes")


def load_catalog_node(path: Path, node_name: str) -> NodeSpec:
    """Validate and parse a single node entry without loading sibling nodes."""
    path = Path(path)
    raw_nodes = _read_catalog_nodes(path)
    if node_name not in raw_nodes:
        raise _error(path, f"node '{node_name}' not found")
    return _parse_node_entry(node_name, raw_nodes[node_name], path, {})


def load_catalog(path: Path) -> Catalog:
    """Load and validate a single ``.saber`` catalog file."""
    path = Path(path)
    raw_nodes = _read_catalog_nodes(path)
    function_cache: dict[Path, frozenset[str]] = {}
    nodes: dict[str, NodeSpec] = {}
    for node_name, raw_entry in raw_nodes.items():
        nodes[node_name] = _parse_node_entry(node_name, raw_entry, path, function_cache)
    return Catalog(path=path.resolve(), nodes=nodes)


def discover_catalogs(root: Path) -> list[Path]:
    """Find all ``.saber`` dotfiles at or below ``root``."""
    root = Path(root)
    if not root.is_dir():
        raise CatalogError(f"{root}: catalog search root is not a directory")
    found: list[Path] = []
    for dirpath, dirnames, filenames in os.walk(root):
        dirnames[:] = sorted(name for name in dirnames if name not in _SKIP_DIRS)
        if SABER_FILE in filenames:
            found.append(Path(dirpath) / SABER_FILE)
    return sorted(found)


def load_workspace(root: Path) -> dict[str, NodeSpec]:
    """Load every catalog under ``root`` and merge them into one node map."""
    nodes: dict[str, NodeSpec] = {}
    origins: dict[str, Path] = {}
    for catalog_path in discover_catalogs(root):
        catalog = load_catalog(catalog_path)
        for node_name, spec in catalog.nodes.items():
            if node_name in nodes:
                raise CatalogError(
                    f"duplicate node '{node_name}' in {origins[node_name]} and {catalog.path}"
                )
            nodes[node_name] = spec
            origins[node_name] = catalog.path
    return nodes


@dataclass(frozen=True, slots=True)
class _IndexEntry:
    catalog_path: Path
    raw_entry: Any


class CatalogIndex:
    """Lazy catalog index: scans catalogs but validates only requested nodes."""

    def __init__(self, root: Path) -> None:
        self.root = Path(root)
        self._entries: dict[str, list[_IndexEntry]] = {}
        self._function_cache: dict[Path, frozenset[str]] = {}
        self._resolved: dict[str, NodeSpec | None] = {}
        self._scan()

    def _scan(self) -> None:
        for catalog_path in discover_catalogs(self.root):
            try:
                raw = catalog_path.read_text(encoding="utf-8")
                data = json.loads(raw)
            except (OSError, json.JSONDecodeError):
                continue
            if not isinstance(data, dict):
                continue
            raw_nodes = data.get("nodes")
            if not isinstance(raw_nodes, dict):
                continue
            for node_name, raw_entry in raw_nodes.items():
                if isinstance(node_name, str) and node_name.strip():
                    self._entries.setdefault(node_name, []).append(
                        _IndexEntry(catalog_path=catalog_path, raw_entry=raw_entry)
                    )

    def resolve(self, node_name: str) -> NodeSpec | None:
        if node_name in self._resolved:
            return self._resolved[node_name]
        entries = self._entries.get(node_name)
        if not entries:
            self._resolved[node_name] = None
            return None
        if len(entries) > 1:
            paths = ", ".join(str(entry.catalog_path) for entry in entries)
            raise CatalogError(f"duplicate node '{node_name}' in {paths}")
        entry = entries[0]
        spec = _parse_node_entry(
            node_name,
            entry.raw_entry,
            entry.catalog_path,
            self._function_cache,
        )
        self._resolved[node_name] = spec
        return spec
