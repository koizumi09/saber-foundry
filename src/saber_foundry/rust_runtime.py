"""Runtime support for compiling and invoking Rust node scripts.

Each Rust script function is wrapped in a small generated harness and compiled
with ``rustc`` into a cache directory outside the user's project.  The harness
speaks a length-prefixed protobuf worker protocol over dedicated pipes and
decodes/encodes node payloads as generated protobuf messages.
"""

from __future__ import annotations

import codecs
import hashlib
import json
import os
import re
import shutil
import struct
import subprocess
import sys
import tempfile
import threading
import tomllib
from dataclasses import dataclass
from pathlib import Path
from typing import Any

from .catalog import NodeSpec
from .types import (
    NodePayloadSchema,
    PayloadError,
    TypeParseError,
    TypeSpec,
    build_node_schema,
    decode_worker_response,
    encode_worker_request,
    format_type,
    parse_type,
)

_PACKAGE_DIR = Path(__file__).resolve().parent
_SUPPORT_PATH = _PACKAGE_DIR / "rust_support.rs"
_SCHEMA_CACHE: dict[tuple[Any, ...], NodePayloadSchema] = {}
_BINARY_CACHE: dict[str, Path] = {}
_MAX_FRAME_BYTES = 256 * 1024 * 1024

_SETUP_STATUS = 2
_ERROR_STATUS = 1


class RustCompileError(Exception):
    """Raised when a Rust node harness cannot be compiled."""


class RustSetupError(Exception):
    """Raised when the Rust worker cannot be started or misbehaves."""


class RustInvocationError(Exception):
    """Raised when the Rust node function fails at runtime."""

    def __init__(self, exception_type: str, message: str, stack: str = "") -> None:
        super().__init__(f"{exception_type}: {message}")
        self.exception_type = exception_type
        self.message = message
        self.stack = stack or message


def _support_source() -> str:
    return _SUPPORT_PATH.read_text(encoding="utf-8")


def schema_for_spec(spec: NodeSpec) -> NodePayloadSchema:
    key = (
        tuple((pin.name, pin.type) for pin in spec.inputs),
        tuple((pin.name, pin.type) for pin in spec.outputs),
    )
    cached = _SCHEMA_CACHE.get(key)
    if cached is not None:
        return cached
    try:
        schema = build_node_schema(key[0], key[1])
    except TypeParseError as exc:
        raise RustSetupError(
            f"node '{spec.name}' has an unsupported pin type: {exc}"
        ) from exc
    _SCHEMA_CACHE[key] = schema
    return schema


def _rust_type(spec: TypeSpec) -> str:
    if spec.kind == "bool":
        return "bool"
    if spec.kind == "int":
        return "i64"
    if spec.kind == "float":
        return "f64"
    if spec.kind == "string":
        return "String"
    if spec.kind == "bytes":
        return "Vec<u8>"
    if spec.kind == "any":
        return "SaberValue"
    if spec.kind == "list":
        return f"Vec<{_rust_type(spec.args[0])}>"
    if spec.kind == "map":
        return f"HashMap<String, {_rust_type(spec.args[0])}>"
    raise ValueError(f"unsupported type {spec.kind}")


class _HarnessGenerator:
    def __init__(self, spec: NodeSpec, script: Path) -> None:
        self.spec = spec
        self.script = script
        self.input_types = [parse_type(pin.type) for pin in spec.inputs]
        self.output_types = [parse_type(pin.type) for pin in spec.outputs]
        self._helper_ids: dict[TypeSpec, int] = {}
        self._next_id = 0

    def generate(self) -> str:
        type_helpers = self._collect_type_helpers()
        parts = [
            _support_source(),
            "\n",
            "mod __saber_node {\n",
            f"    include!({_rust_string_path(self.script)});\n",
            "    use super::*;\n",
            "\n",
        ]
        parts.extend(type_helpers)
        parts.append(self._decode_inputs_fn())
        parts.append(self._dispatch_fn())
        parts.extend(["}\n", "fn main() {\n",
                      "    let code = __saber_worker_main("
                      "__saber_open_transport, __saber_node::__saber_dispatch);\n",
                      "    std::process::exit(code);\n",
                      "}\n"])
        return "".join(parts)

    def _type_id(self, spec: TypeSpec) -> int:
        cached = self._helper_ids.get(spec)
        if cached is not None:
            return cached
        identifier = self._next_id
        self._next_id += 1
        self._helper_ids[spec] = identifier
        return identifier

    def _collect_type_helpers(self) -> list[str]:
        # Visit nested message types first so helper ids exist for all types.
        specs: list[TypeSpec] = []

        def visit(spec: TypeSpec) -> None:
            if spec.kind in {"list", "map"}:
                if spec not in self._helper_ids:
                    self._type_id(spec)
                    specs.append(spec)
                    visit(spec.args[0])
            elif spec.kind == "any":
                return

        for spec in self.input_types + self.output_types:
            visit(spec)
        generated: list[str] = []
        for spec in specs:
            generated.append(self._generate_type_helper(spec))
        return generated

    def _generate_type_helper(self, spec: TypeSpec) -> str:
        helper_id = self._type_id(spec)
        if spec.kind == "list":
            return self._generate_list_helper(spec, helper_id)
        if spec.kind == "map":
            return self._generate_map_helper(spec, helper_id)
        raise ValueError(f"no helper for {spec.kind}")

    def _decode_expr(self, spec: TypeSpec, bytes_expr: str) -> str:
        if spec.kind == "any":
            return f"__decode_saber_any({bytes_expr})?"
        helper_id = self._type_id(spec)
        return f"__saber_ty_{helper_id}_decode({bytes_expr})?"

    def _encode_expr(self, spec: TypeSpec, value_expr: str) -> str:
        if spec.kind == "any":
            return f"__encode_saber_any({value_expr})"
        helper_id = self._type_id(spec)
        return f"__saber_ty_{helper_id}_encode({value_expr})"

    def _read_scalar_expr(self, spec: TypeSpec, reader: str, wire: str) -> str:
        names = {
            "bool": "__read_bool_field",
            "int": "__read_i64_field",
            "float": "__read_f64_field",
            "string": "__read_string_field",
            "bytes": "__read_bytes_field",
        }
        return f"{names[spec.kind]}({reader}, {wire})?"

    def _write_scalar_lines(
        self, spec: TypeSpec, out: str, field: int, value_expr: str
    ) -> str:
        if spec.kind == "bool":
            return f"__write_bool_field({out}, {field}, {value_expr});"
        if spec.kind == "int":
            return f"__write_i64_field({out}, {field}, {value_expr});"
        if spec.kind == "float":
            return f"__write_f64_field({out}, {field}, {value_expr});"
        if spec.kind == "string":
            return f"__write_string_field({out}, {field}, &{value_expr});"
        if spec.kind == "bytes":
            return f"__write_bytes_field({out}, {field}, &{value_expr});"
        raise ValueError(f"not a scalar: {spec.kind}")

    def _generate_list_helper(self, spec: TypeSpec, helper_id: int) -> str:
        item = spec.args[0]
        rust_type = _rust_type(spec)
        item_type = _rust_type(item)
        lines = [
            f"fn __saber_ty_{helper_id}_decode(__data: &[u8]) "
            f"-> Result<{rust_type}, String> {{\n",
            "    let mut __r = __SaberReader::new(__data);\n",
            f"    let mut __out: {rust_type} = Vec::new();\n",
            "    while let Some((__field, __wire)) = __r.next_field()? {\n",
            "        if __field == 1 {\n",
        ]
        if item.kind in {"bool", "int", "float"}:
            packed = {
                "bool": "__saber_packed_bools",
                "int": "__saber_packed_i64s",
                "float": "__saber_packed_f64s",
            }[item.kind]
            read_expr = self._read_scalar_expr(item, "&mut __r", "__wire")
            lines.extend(
                [
                    "            if __wire == 2 {\n",
                    f"                __out.extend({packed}(__r.read_len()?)?);\n",
                    "            } else {\n",
                    f"                __out.push({read_expr});\n",
                    "            }\n",
                ]
            )
        elif item.kind in {"string", "bytes"}:
            read_expr = self._read_scalar_expr(item, "&mut __r", "__wire")
            lines.append(f"            __out.push({read_expr});\n")
        else:
            decode_expr = self._decode_expr(item, "__r.read_len()?")
            lines.extend(
                [
                    "            if __wire != 2 {\n",
                    f"                return Err(format!(\"expected length-delimited "
                    f"field, got {{}}\", __wire));\n",
                    "            }\n",
                    f"            __out.push({decode_expr});\n",
                ]
            )
        lines.extend(
            [
                "        } else {\n",
                "            __r.skip(__wire)?;\n",
                "        }\n",
                "    }\n",
                "    Ok(__out)\n",
                "}\n",
            ]
        )
        # Encoder
        lines.extend(
            [
                f"fn __saber_ty_{helper_id}_encode(__value: &{rust_type}) "
                "-> Vec<u8> {\n",
                "    let mut __out = Vec::new();\n",
                "    for __item in __value {\n",
            ]
        )
        if item.kind in {"bool", "int", "float"}:
            lines.append(
                "        "
                + self._write_scalar_lines(
                    item, "&mut __out", 1, "*__item"
                )
                + "\n"
            )
        elif item.kind in {"string", "bytes"}:
            lines.append(
                "        "
                + self._write_scalar_lines(item, "&mut __out", 1, "__item")
                + "\n"
            )
        else:
            encode_expr = self._encode_expr(item, "__item")
            lines.extend(
                [
                    f"        let __encoded = {encode_expr};\n",
                    "        __write_len_field(&mut __out, 1, &__encoded);\n",
                ]
            )
        lines.extend(["    }\n", "    __out\n", "}\n"])
        del item_type
        return "".join(lines)

    def _generate_map_helper(self, spec: TypeSpec, helper_id: int) -> str:
        value = spec.args[0]
        rust_type = _rust_type(spec)
        value_type = _rust_type(value)
        lines = [
            f"fn __saber_ty_{helper_id}_decode(__data: &[u8]) "
            f"-> Result<{rust_type}, String> {{\n",
            "    let mut __r = __SaberReader::new(__data);\n",
            f"    let mut __out: {rust_type} = HashMap::new();\n",
            "    while let Some((__field, __wire)) = __r.next_field()? {\n",
            "        if __field == 1 {\n",
            "            if __wire != 2 {\n",
            "                return Err(format!(\"expected length-delimited map entry, "
            "got {}\", __wire));\n",
            "            }\n",
            "            let mut __entry = __SaberReader::new(__r.read_len()?);\n",
            "            let mut __key = String::new();\n",
            f"            let mut __item: Option<{value_type}> = None;\n",
            "            while let Some((__ef, __ew)) = __entry.next_field()? {\n",
            "                match __ef {\n",
            "                    1 => __key = __read_string_field(&mut __entry, __ew)?,\n",
            "                    2 => {\n",
        ]
        if value.kind in {"bool", "int", "float", "string", "bytes"}:
            read_expr = self._read_scalar_expr(value, "&mut __entry", "__ew")
            lines.append(f"                        __item = Some({read_expr});\n")
        else:
            decode_expr = self._decode_expr(value, "__entry.read_len()?")
            lines.extend(
                [
                    "                        if __ew != 2 {\n",
                    "                            return Err(format!(\"expected "
                    "length-delimited field, got {}\", __ew));\n",
                    "                        }\n",
                    f"                        __item = Some({decode_expr});\n",
                ]
            )
        lines.extend(
            [
                "                    }\n",
                "                    _ => __entry.skip(__ew)?,\n",
                "                }\n",
                "            }\n",
                "            __out.insert(__key, __item.unwrap_or_default());\n",
                "        } else {\n",
                "            __r.skip(__wire)?;\n",
                "        }\n",
                "    }\n",
                "    Ok(__out)\n",
                "}\n",
            ]
        )
        # Encoder
        lines.extend(
            [
                f"fn __saber_ty_{helper_id}_encode(__value: &{rust_type}) "
                "-> Vec<u8> {\n",
                "    let mut __out = Vec::new();\n",
                "    let mut __keys: Vec<&String> = __value.keys().collect();\n",
                "    __keys.sort();\n",
                "    for __key in __keys {\n",
                "        let __item = &__value[__key];\n",
                "        let mut __entry = Vec::new();\n",
                "        __write_string_field(&mut __entry, 1, __key);\n",
            ]
        )
        if value.kind in {"bool", "int", "float"}:
            lines.append(
                "        "
                + self._write_scalar_lines(value, "&mut __entry", 2, "*__item")
                + "\n"
            )
        elif value.kind in {"string", "bytes"}:
            lines.append(
                "        "
                + self._write_scalar_lines(value, "&mut __entry", 2, "__item")
                + "\n"
            )
        else:
            encode_expr = self._encode_expr(value, "__item")
            lines.extend(
                [
                    f"        let __encoded = {encode_expr};\n",
                    "        __write_len_field(&mut __entry, 2, &__encoded);\n",
                ]
            )
        lines.extend(
            [
                "        __write_len_field(&mut __out, 1, &__entry);\n",
                "    }\n",
                "    __out\n",
                "}\n",
            ]
        )
        return "".join(lines)

    def _decode_inputs_fn(self) -> str:
        count = len(self.input_types)
        if count == 0:
            return_type = "()"
            result_expr = "Ok(())"
        else:
            tuple_types = ", ".join(_rust_type(t) for t in self.input_types)
            if count == 1:
                tuple_types += ","
            return_type = f"({tuple_types})"
            defaults = ", ".join(
                f"__pin{index}.unwrap_or_default()"
                for index in range(count)
            )
            if count == 1:
                defaults += ","
            result_expr = f"Ok(({defaults}))"
        lines = [
            f"fn __saber_decode_inputs(__inputs: &[u8]) "
            f"-> Result<{return_type}, String> {{\n",
            "    let mut __r = __SaberReader::new(__inputs);\n",
        ]
        for index, type_spec in enumerate(self.input_types):
            lines.append(
                f"    let mut __pin{index}: Option<{_rust_type(type_spec)}> = None;\n"
            )
        if count:
            lines.append(
                "    while let Some((__field, __wire)) = __r.next_field()? {\n"
            )
            lines.append("        match __field {\n")
            for index, type_spec in enumerate(self.input_types):
                lines.append(f"            {index + 1} => {{\n")
                if type_spec.kind in {
                    "bool",
                    "int",
                    "float",
                    "string",
                    "bytes",
                }:
                    read_expr = self._read_scalar_expr(
                        type_spec, "&mut __r", "__wire"
                    )
                    lines.append(
                        f"                __pin{index} = Some({read_expr});\n"
                    )
                else:
                    decode_expr = self._decode_expr(
                        type_spec, "__r.read_len()?"
                    )
                    lines.extend(
                        [
                            "                if __wire != 2 {\n",
                            "                    return Err(format!(\"expected "
                            "length-delimited field, got {}\", __wire));\n",
                            "                }\n",
                            f"                __pin{index} = Some({decode_expr});\n",
                        ]
                    )
                lines.append("            }\n")
            lines.extend(
                [
                    "            _ => __r.skip(__wire)?,\n",
                    "        }\n",
                    "    }\n",
                ]
            )
        lines.append(f"    {result_expr}\n")
        lines.append("}\n")
        return "".join(lines)

    def _dispatch_fn(self) -> str:
        arg_names = [f"__arg{index}" for index in range(len(self.input_types))]
        lines = [
            "pub fn __saber_dispatch(__inputs: &[u8]) "
            "-> Result<Vec<u8>, (u8, String, String)> {\n",
            "    let __outcome = catch_unwind(AssertUnwindSafe(|| {\n",
        ]
        if len(self.input_types) == 0:
            lines.append(
                "        __saber_decode_inputs(__inputs)"
                ".map_err(|message| (2u8, \"DecodeError\".to_string(), message))?;\n"
            )
        elif len(self.input_types) == 1:
            lines.append(
                "        let (__arg0,) = __saber_decode_inputs(__inputs)"
                ".map_err(|message| (2u8, \"DecodeError\".to_string(), message))?;\n"
            )
        else:
            destructure = ", ".join(arg_names)
            lines.append(
                f"        let ({destructure}) = __saber_decode_inputs(__inputs)"
                ".map_err(|message| (2u8, \"DecodeError\".to_string(), message))?;\n"
            )
        call = f"{self.spec.name}({', '.join(arg_names)})"
        if len(self.output_types) == 0:
            lines.append(f"        let __ret: () = {call};\n")
            lines.append("        let _ = __ret;\n")
            lines.append("        let mut __out = Vec::new();\n")
            lines.append("        Ok(__out)\n")
        elif len(self.output_types) == 1:
            lines.append(
                f"        let __out0: {_rust_type(self.output_types[0])} = {call};\n"
            )
            lines.append("        let mut __out = Vec::new();\n")
            lines.append(self._encode_output_lines(0, 1, "__out0", "__out"))
            lines.append("        Ok(__out)\n")
        else:
            types = ", ".join(_rust_type(t) for t in self.output_types)
            names = ", ".join(
                f"__out{index}" for index in range(len(self.output_types))
            )
            lines.append(
                f"        let ({names}): ({types}) = {call};\n"
            )
            lines.append("        let mut __out = Vec::new();\n")
            for index, type_spec in enumerate(self.output_types):
                lines.append(
                    self._encode_output_lines(index, index + 1, f"__out{index}", "__out")
                )
            lines.append("        Ok(__out)\n")
        lines.extend(
            [
                "    }));\n",
                "    match __outcome {\n",
                "        Ok(result) => result,\n",
                "        Err(payload) => {\n",
                "            let message = if let Some(text) = "
                "payload.downcast_ref::<&str>() {\n",
                "                (*text).to_string()\n",
                "            } else if let Some(text) = "
                "payload.downcast_ref::<String>() {\n",
                "                text.clone()\n",
                "            } else {\n",
                "                \"panic\".to_string()\n",
                "            };\n",
                "            Err((1u8, \"panic\".to_string(), message))\n",
                "        }\n",
                "    }\n",
                "}\n",
            ]
        )
        return "".join(lines)

    def _encode_output_lines(
        self, output_index: int, field: int, var: str, out: str
    ) -> str:
        spec = self.output_types[output_index]
        if spec.kind in {
            "bool",
            "int",
            "float",
            "string",
            "bytes",
        }:
            return (
                "        "
                + self._write_scalar_lines(spec, f"&mut {out}", field, var)
                + "\n"
            )
        encode_expr = self._encode_expr(spec, f"&{var}")
        return (
            f"        let __encoded = {encode_expr};\n"
            f"        __write_len_field(&mut {out}, {field}, &__encoded);\n"
        )


def _rust_string_path(path: Path) -> str:
    return json.dumps(str(path))


def _strip_inner_attributes(source: str) -> str:
    """Turn leading ``#![...]`` crate attributes into comments, preserving lines.

    The user script is included inside a generated module, where inner
    attributes are not accepted.  Replacing them with same-line comments keeps
    rustc diagnostics aligned with the original source file.
    """
    lines = source.splitlines(keepends=True)
    output: list[str] = []
    in_attribute = False
    bracket_depth = 0
    seen_leading = False
    for line in lines:
        stripped = line.lstrip()
        if in_attribute:
            note = line.count("[") - line.count("]")
            bracket_depth += note
            output.append("//" + line)
            if bracket_depth <= 0:
                in_attribute = False
            continue
        if not seen_leading:
            if not stripped or stripped.startswith("//") or stripped.startswith("/*"):
                output.append(line)
                continue
            if stripped.startswith("#!["):
                in_attribute = True
                bracket_depth = line.count("[") - line.count("]")
                output.append("//" + line)
                if bracket_depth <= 0:
                    in_attribute = False
                continue
            seen_leading = True
        output.append(line)
    return "".join(output)

def _node_file_fingerprints(spec: NodeSpec) -> list[tuple[str, str]]:
    catalog_root = (
        Path(spec.catalog_dir).resolve()
        if spec.catalog_dir is not None
        else (spec.script.resolve().parent if spec.script is not None else None)
    )
    entries: list[tuple[str, str]] = []
    for file_path in spec.files:
        resolved = Path(file_path).resolve()
        try:
            label = (
                resolved.relative_to(catalog_root).as_posix()
                if catalog_root is not None
                else resolved.as_posix()
            )
        except ValueError:
            label = resolved.as_posix()
        try:
            digest = hashlib.sha256(resolved.read_bytes()).hexdigest()
        except OSError as exc:
            raise RustCompileError(
                f"cannot read Rust helper file '{resolved}': {exc}"
            ) from exc
        entries.append((label, digest))
    entries.sort()
    return entries


def _harness_key(spec: NodeSpec, script: Path, source: str, support: str) -> str:
    pieces = [
        "v2",
        support,
        str(script.resolve()),
        source,
        spec.name,
        spec.language_version or "",
        ",".join(format_type(parse_type(pin.type)) for pin in spec.inputs),
        "->",
        ",".join(format_type(parse_type(pin.type)) for pin in spec.outputs),
    ]
    for label, digest in _node_file_fingerprints(spec):
        pieces.append(f"file:{label}:{digest}")
    if spec.files:
        pieces.append("mode:cargo")
    return hashlib.sha256("\0".join(pieces).encode("utf-8")).hexdigest()


def _toml_key(name: str) -> str:
    if re.fullmatch(r"[A-Za-z0-9_-]+", name):
        return name
    return json.dumps(name)


def _toml_value(value: Any) -> str:
    if isinstance(value, bool):
        return "true" if value else "false"
    if isinstance(value, (int, float)):
        return repr(value)
    if isinstance(value, str):
        return json.dumps(value)
    if isinstance(value, (list, tuple)):
        return "[" + ", ".join(_toml_value(item) for item in value) + "]"
    if isinstance(value, dict):
        parts = []
        for key in sorted(value):
            item = value[key]
            if item is None:
                continue
            parts.append(f"{_toml_key(str(key))} = {_toml_value(item)}")
        return "{ " + ", ".join(parts) + " }"
    raise RustCompileError(
        f"unsupported Cargo dependency value {value!r} in dependency manifest"
    )


def _parse_cargo_dependencies(
    manifest_path: Path | None,
) -> tuple[str, str]:
    if manifest_path is None:
        return "2021", ""
    try:
        raw = tomllib.loads(manifest_path.read_text(encoding="utf-8"))
    except OSError as exc:
        raise RustCompileError(
            f"cannot read Cargo manifest '{manifest_path}': {exc}"
        ) from exc
    except tomllib.TOMLDecodeError as exc:
        raise RustCompileError(
            f"invalid Cargo manifest '{manifest_path}': {exc}"
        ) from exc
    package = raw.get("package")
    edition = "2021"
    if isinstance(package, dict):
        raw_edition = package.get("edition")
        if isinstance(raw_edition, str) and raw_edition.strip():
            edition = raw_edition.strip()
    dependencies = raw.get("dependencies", {})
    if not isinstance(dependencies, dict):
        raise RustCompileError(
            f"Cargo manifest '{manifest_path}': [dependencies] must be a table"
        )
    lines: list[str] = []
    for name in sorted(dependencies):
        value = dependencies[name]
        if isinstance(value, dict) and "path" in value:
            raw_path = value["path"]
            if not isinstance(raw_path, str):
                raise RustCompileError(
                    f"Cargo manifest '{manifest_path}': dependency '{name}' has invalid path"
                )
            dep_path = Path(raw_path)
            if not dep_path.is_absolute():
                dep_path = (manifest_path.parent / dep_path).resolve()
            value = {**value, "path": dep_path.as_posix()}
        if not isinstance(value, (str, dict)):
            raise RustCompileError(
                f"Cargo manifest '{manifest_path}': dependency '{name}' must be a version string or table"
            )
        lines.append(f"{_toml_key(str(name))} = {_toml_value(value)}")
    return edition, "\n".join(lines)


def _staged_relative_path(path: Path, catalog_root: Path) -> Path:
    resolved = Path(path).resolve()
    try:
        return resolved.relative_to(catalog_root)
    except ValueError as exc:
        raise RustCompileError(
            f"Rust node dependency '{resolved}' must stay inside the catalog directory"
        ) from exc


def _compile_cargo_harness(
    spec: NodeSpec,
    script: Path,
    source: str,
    support: str,
    key: str,
    cache_dir: Path,
) -> Path:
    suffix = ".exe" if os.name == "nt" else ""
    binary = cache_dir / f"saber_rust_cargo_{key[:24]}{suffix}"
    cached = _BINARY_CACHE.get(key)
    if cached is not None and cached.is_file():
        return cached
    if binary.is_file():
        _BINARY_CACHE[key] = binary
        return binary
    try:
        cache_dir.mkdir(parents=True, exist_ok=True)
    except OSError as exc:
        raise RustCompileError(
            f"node '{spec.name}': cannot create Rust cache directory "
            f"'{cache_dir}': {exc}"
        ) from exc

    package_name = f"saber_node_{key[:12]}"
    build_dir = Path(
        tempfile.mkdtemp(prefix="saber_cargo_", dir=cache_dir)
    )
    try:
        src_dir = build_dir / "src"
        src_dir.mkdir()
        catalog_root = (
            Path(spec.catalog_dir).resolve()
            if spec.catalog_dir is not None
            else script.resolve().parent
        )
        script_rel = _staged_relative_path(script, catalog_root)
        staged_script = src_dir / script_rel
        staged_script.parent.mkdir(parents=True, exist_ok=True)
        staged_script.write_text(source, encoding="utf-8")

        manifest_path: Path | None = None
        manifest_original: Path | None = None
        path_replacements: dict[str, str] = {
            str(staged_script): str(script.resolve())
        }
        for helper in spec.files:
            resolved = Path(helper).resolve()
            rel = _staged_relative_path(resolved, catalog_root)
            if resolved.name == "Cargo.toml":
                if manifest_original is None:
                    manifest_original = resolved
                    manifest_path = resolved
                continue
            if resolved.name == "Cargo.lock":
                shutil.copy2(resolved, build_dir / "Cargo.lock")
                continue
            destination = src_dir / rel
            destination.parent.mkdir(parents=True, exist_ok=True)
            shutil.copy2(resolved, destination)
            path_replacements[str(destination)] = str(resolved)

        harness_rel = script_rel.parent / "__saber_main.rs"
        harness_path = src_dir / harness_rel
        generator = _HarnessGenerator(spec, staged_script.resolve())
        try:
            harness_source = generator.generate()
        except (TypeParseError, ValueError) as exc:
            raise RustCompileError(
                f"node '{spec.name}': cannot generate Rust harness: {exc}"
            ) from exc
        harness_path.write_text(harness_source, encoding="utf-8")
        path_replacements[str(harness_path)] = f"{script.resolve()} (generated harness)"

        edition, dep_lines = _parse_cargo_dependencies(manifest_path)
        cargo_toml = [
            "[package]",
            f'name = "{package_name}"',
            'version = "0.0.0"',
            f'edition = "{edition}"',
            "",
            "[[bin]]",
            f'name = "{package_name}"',
            f'path = "{(Path("src") / harness_rel).as_posix()}"',
            "",
            "[dependencies]",
            dep_lines,
            "",
            "[workspace]",
            "",
        ]
        (build_dir / "Cargo.toml").write_text(
            "\n".join(cargo_toml), encoding="utf-8"
        )
        cargo = os.environ.get("SABER_CARGO", "cargo")
        target_dir = build_dir / "target"
        try:
            completed = subprocess.run(
                [
                    cargo,
                    "build",
                    "--release",
                    "--manifest-path",
                    str(build_dir / "Cargo.toml"),
                ],
                capture_output=True,
                text=True,
                env={**os.environ, "CARGO_TARGET_DIR": str(target_dir)},
            )
        except FileNotFoundError as exc:
            raise RustCompileError(
                f"node '{spec.name}': Cargo compiler '{cargo}' was not found; "
                "install Rust (Cargo) or set SABER_CARGO"
            ) from exc
        except OSError as exc:
            raise RustCompileError(
                f"node '{spec.name}': failed to run Cargo compiler '{cargo}': {exc}"
            ) from exc
        if completed.returncode != 0:
            details = (completed.stderr or completed.stdout or "").strip()
            for staged, original in path_replacements.items():
                details = details.replace(staged, original)
            raise RustCompileError(
                f"node '{spec.name}' failed to compile Rust script '{script}':\n"
                f"{details or 'cargo exited without diagnostics'}"
            )
        built_binary = target_dir / "release" / f"{package_name}{suffix}"
        if not built_binary.is_file():
            raise RustCompileError(
                f"node '{spec.name}': Cargo build produced no binary at {built_binary}"
            )
        fd, temp_name = tempfile.mkstemp(
            suffix=suffix, prefix="saber_build_", dir=cache_dir
        )
        os.close(fd)
        output_temp = Path(temp_name)
        try:
            shutil.copy2(built_binary, output_temp)
            if os.name != "nt":
                os.chmod(output_temp, 0o755)
            os.replace(output_temp, binary)
            output_temp = None
        finally:
            if output_temp is not None:
                try:
                    output_temp.unlink()
                except OSError:
                    pass
        _BINARY_CACHE[key] = binary
        return binary
    finally:
        shutil.rmtree(build_dir, ignore_errors=True)


def _cache_dir() -> Path:
    override = os.environ.get("SABER_RUST_CACHE")
    if override:
        return Path(override)
    return Path(tempfile.gettempdir()) / "saber-foundry-rust-cache"


def _compile_harness(spec: NodeSpec, script: Path) -> Path:
    support = _support_source()
    try:
        source = script.read_text(encoding="utf-8")
    except OSError as exc:
        raise RustCompileError(
            f"node '{spec.name}': cannot read Rust script '{script}': {exc}"
        ) from exc
    key = _harness_key(spec, script, source, support)
    cached = _BINARY_CACHE.get(key)
    if cached is not None and cached.is_file():
        return cached
    cache_dir = _cache_dir()
    if spec.files:
        return _compile_cargo_harness(
            spec, script, source, support, key, cache_dir
        )
    suffix = ".exe" if os.name == "nt" else ""
    binary = cache_dir / f"saber_rust_{key[:24]}{suffix}"
    if binary.is_file():
        _BINARY_CACHE[key] = binary
        return binary
    try:
        cache_dir.mkdir(parents=True, exist_ok=True)
    except OSError as exc:
        raise RustCompileError(
            f"node '{spec.name}': cannot create Rust cache directory "
            f"'{cache_dir}': {exc}"
        ) from exc

    rustc = os.environ.get("SABER_RUSTC", "rustc")
    harness_path: Path | None = None
    output_temp: Path | None = None
    user_copy_path: Path | None = None
    try:
        sanitized = _strip_inner_attributes(source)
        with tempfile.NamedTemporaryFile(
            "w",
            encoding="utf-8",
            suffix=".rs",
            prefix="saber_source_",
            dir=cache_dir,
            delete=False,
        ) as source_file:
            source_file.write(sanitized)
            user_copy_path = Path(source_file.name)
        generator = _HarnessGenerator(spec, script.resolve())
        # Include a line-preserving copy when crate inner attributes were
        # stripped; otherwise include the original script path directly.
        include_path = (
            user_copy_path
            if sanitized != source
            else script.resolve()
        )
        generator.script = include_path
        try:
            harness_source = generator.generate()
        except (TypeParseError, ValueError) as exc:
            raise RustCompileError(
                f"node '{spec.name}': cannot generate Rust harness: {exc}"
            ) from exc
        with tempfile.NamedTemporaryFile(
            "w",
            encoding="utf-8",
            suffix=".rs",
            prefix="saber_harness_",
            dir=cache_dir,
            delete=False,
        ) as harness_file:
            harness_file.write(harness_source)
            harness_path = Path(harness_file.name)
        fd, temp_name = tempfile.mkstemp(
            suffix=suffix, prefix="saber_build_", dir=cache_dir
        )
        os.close(fd)
        output_temp = Path(temp_name)
        try:
            completed = subprocess.run(
                [
                    rustc,
                    "--edition=2021",
                    str(harness_path),
                    "-o",
                    str(output_temp),
                ],
                capture_output=True,
                text=True,
            )
        except FileNotFoundError as exc:
            raise RustCompileError(
                f"node '{spec.name}': Rust compiler '{rustc}' was not found; "
                "install Rust (rustc) or set SABER_RUSTC"
            ) from exc
        except OSError as exc:
            raise RustCompileError(
                f"node '{spec.name}': failed to run Rust compiler '{rustc}': {exc}"
            ) from exc
        if completed.returncode != 0:
            details = (completed.stderr or completed.stdout or "").strip()
            if user_copy_path is not None and sanitized != source:
                details = details.replace(
                    str(user_copy_path), str(script.resolve())
                )
            raise RustCompileError(
                f"node '{spec.name}' failed to compile Rust script '{script}':\n"
                f"{details or 'rustc exited without diagnostics'}"
            )
        if os.name != "nt":
            os.chmod(output_temp, 0o755)
        os.replace(output_temp, binary)
        output_temp = None
        _BINARY_CACHE[key] = binary
        return binary
    except OSError as exc:
        raise RustCompileError(
            f"node '{spec.name}': failed to build Rust harness: {exc}"
        ) from exc
    finally:
        for path in (harness_path, output_temp, user_copy_path):
            if path is not None:
                try:
                    path.unlink()
                except OSError:
                    pass


class _RustWorker:
    def __init__(self, binary: Path) -> None:
        self.binary = binary
        self._proc: subprocess.Popen[bytes] | None = None
        self._request_fd: int | None = None
        self._response_fd: int | None = None
        self._threads: list[threading.Thread] = []
        self._tails: dict[str, bytearray] = {
            "stdout": bytearray(),
            "stderr": bytearray(),
        }

    def start(self) -> None:
        if os.name != "posix":
            raise RustSetupError(
                "Rust worker transport currently requires POSIX file descriptor "
                "passing"
            )
        request_r, request_w = os.pipe()
        response_r, response_w = os.pipe()
        env = os.environ.copy()
        env["SABER_REQUEST_FD"] = str(request_r)
        env["SABER_RESPONSE_FD"] = str(response_w)
        try:
            self._proc = subprocess.Popen(
                [str(self.binary)],
                stdin=subprocess.DEVNULL,
                stdout=subprocess.PIPE,
                stderr=subprocess.PIPE,
                pass_fds=(request_r, response_w),
                env=env,
                close_fds=True,
            )
        except OSError as exc:
            for fd in (request_r, request_w, response_r, response_w):
                try:
                    os.close(fd)
                except OSError:
                    pass
            raise RustSetupError(
                f"failed to start Rust worker '{self.binary}': {exc}"
            ) from exc
        os.close(request_r)
        os.close(response_w)
        self._request_fd = request_w
        self._response_fd = response_r
        stdout_target = sys.stdout
        stderr_target = sys.stderr
        assert self._proc.stdout is not None
        assert self._proc.stderr is not None
        for stream, target, name in (
            (self._proc.stdout, stdout_target, "stdout"),
            (self._proc.stderr, stderr_target, "stderr"),
        ):
            thread = threading.Thread(
                target=self._pump,
                args=(stream, target, name),
                daemon=True,
            )
            thread.start()
            self._threads.append(thread)

    def _pump(self, stream: Any, target: Any, name: str) -> None:
        decoder = codecs.getincrementaldecoder("utf-8")("replace")
        tail = self._tails[name]
        try:
            while True:
                chunk = stream.read(4096)
                if not chunk:
                    text = decoder.decode(b"", final=True)
                    if text:
                        self._write_target(target, text)
                    break
                tail.extend(chunk)
                if len(tail) > 8192:
                    del tail[:-8192]
                text = decoder.decode(chunk)
                if text:
                    self._write_target(target, text)
        except Exception:
            pass

    @staticmethod
    def _write_target(target: Any, text: str) -> None:
        try:
            target.write(text)
            target.flush()
        except Exception:
            pass

    def _tail(self, name: str) -> str:
        return bytes(self._tails[name]).decode("utf-8", errors="replace").strip()

    def request(self, node_name: str, inputs: bytes) -> Any:
        assert self._proc is not None
        assert self._request_fd is not None
        assert self._response_fd is not None
        payload = encode_worker_request(node_name, inputs)
        frame = struct.pack(">I", len(payload)) + payload
        try:
            self._write_all(self._request_fd, frame)
        except OSError as exc:
            raise RustSetupError(
                f"Rust worker for node '{node_name}' is not accepting requests: "
                f"{exc}{self._failure_tail()}"
            ) from exc
        header = self._read_exact(self._response_fd, 4, node_name)
        length = struct.unpack(">I", header)[0]
        if length > _MAX_FRAME_BYTES:
            raise RustSetupError(
                f"Rust worker for node '{node_name}' returned an oversized frame"
            )
        body = self._read_exact(self._response_fd, length, node_name)
        try:
            return decode_worker_response(body)
        except Exception as exc:
            raise RustSetupError(
                f"Rust worker for node '{node_name}' returned an invalid "
                f"response: {type(exc).__name__}: {exc}"
            ) from exc

    def _failure_tail(self) -> str:
        tail = self._tail("stderr")
        return f"\nworker stderr:\n{tail}" if tail else ""

    @staticmethod
    def _write_all(fd: int, data: bytes) -> None:
        view = memoryview(data)
        written = 0
        while written < len(view):
            count = os.write(fd, view[written:])
            if count <= 0:
                raise OSError("short write to Rust worker")
            written += count

    def _read_exact(self, fd: int, size: int, node_name: str) -> bytes:
        chunks: list[bytes] = []
        remaining = size
        while remaining > 0:
            try:
                chunk = os.read(fd, remaining)
            except OSError as exc:
                raise RustSetupError(
                    f"failed to read from Rust worker for node '{node_name}': "
                    f"{exc}{self._failure_tail()}"
                ) from exc
            if not chunk:
                code = self._proc.poll() if self._proc is not None else None
                raise RustSetupError(
                    f"Rust worker for node '{node_name}' exited before responding"
                    + (f" (exit code {code})" if code is not None else "")
                    + self._failure_tail()
                )
            chunks.append(chunk)
            remaining -= len(chunk)
        return b"".join(chunks)

    def close(self) -> None:
        proc = self._proc
        request_fd = self._request_fd
        response_fd = self._response_fd
        self._request_fd = None
        self._response_fd = None
        if request_fd is not None:
            try:
                os.close(request_fd)
            except OSError:
                pass
        if proc is not None:
            try:
                proc.wait(timeout=5)
            except subprocess.TimeoutExpired:
                proc.terminate()
                try:
                    proc.wait(timeout=2)
                except subprocess.TimeoutExpired:
                    proc.kill()
                    try:
                        proc.wait(timeout=2)
                    except subprocess.TimeoutExpired:
                        pass
            for stream in (proc.stdout, proc.stderr):
                if stream is not None:
                    try:
                        stream.close()
                    except OSError:
                        pass
        if response_fd is not None:
            try:
                os.close(response_fd)
            except OSError:
                pass
        for thread in self._threads:
            thread.join(timeout=2)
        self._threads = []


def compile_rust_node(spec: NodeSpec) -> Path:
    """Compile (or reuse) a node's Rust harness and return its binary path."""
    if spec.script is None:
        raise RustSetupError(f"node '{spec.name}' has no Rust script")
    return _compile_harness(spec, spec.script)


def invoke_rust_node(
    spec: NodeSpec,
    inputs: tuple[object, ...],
    *,
    node_id: str | None = None,
) -> tuple[object, ...]:
    """Invoke a Rust script node in a fresh worker process."""
    if spec.script is None:
        raise RustSetupError(f"node '{spec.name}' has no Rust script")
    schema = schema_for_spec(spec)
    encoded_inputs = schema.encode_inputs(inputs)
    binary = compile_rust_node(spec)
    worker = _RustWorker(binary)
    response: Any
    try:
        worker.start()
        response = worker.request(spec.name, encoded_inputs)
    finally:
        worker.close()
    status = int(response.status)
    if status == 0:
        try:
            return schema.decode_outputs(response.outputs)
        except PayloadError as exc:
            raise RustInvocationError(
                exc.exception_type,
                str(exc),
                str(exc),
            ) from exc
    if status == _ERROR_STATUS:
        error_type = response.error_type or "RustError"
        message = response.error_message or response.error_type or "Rust node failed"
        stack = response.error_stack or message
        raise RustInvocationError(error_type, message, stack)
    if status == _SETUP_STATUS:
        message = (
            response.error_message
            or response.error_type
            or "Rust worker setup failed"
        )
        raise RustSetupError(message)
    raise RustSetupError(
        f"Rust worker for node '{spec.name}' returned unknown status {status}"
    )


__all__ = [
    "RustCompileError",
    "RustInvocationError",
    "RustSetupError",
    "compile_rust_node",
    "invoke_rust_node",
    "schema_for_spec",
]
