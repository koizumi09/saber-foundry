"""Standalone, dependency-free Saber wire codec for the Python worker.

This module is embedded into the `saber` binary and materialized next to the
worker script at runtime.  It is standalone and intentionally does not import
any host Python package or `google.protobuf`.
"""

from __future__ import annotations

import math

PROTOCOL_VERSION = 6
MAX_FRAME_BYTES = 256 * 1024 * 1024
MAX_NESTING_DEPTH = 128

SESSION_FRAME_COMMAND = 1
SESSION_FRAME_EVENT = 2
SESSION_FRAME_COMPLETE = 3
SESSION_FRAME_CANCEL = 4
SESSION_FRAME_CLOSE = 5

WIRE_VARINT = 0
WIRE_FIXED64 = 1
WIRE_LENGTH_DELIMITED = 2
WIRE_FIXED32 = 5

INT64_MIN = -(2**63)
INT64_MAX = 2**63 - 1
PRIMITIVE_TYPES = {"bool", "int", "float", "string", "bytes", "Value"}
RESOURCE_TYPES = {"queue"}


class WireError(Exception):
    def __init__(self, message: str, exception_type: str = "ProtocolError") -> None:
        super().__init__(message)
        self.message = message
        self.exception_type = exception_type


class PayloadError(WireError):
    def __init__(self, message: str, exception_type: str = "TypeError") -> None:
        super().__init__(message, exception_type)


class TypeSpec:
    __slots__ = ("kind", "arg", "name")

    def __init__(
        self,
        kind: str,
        arg: object = None,
        name: str | None = None,
    ) -> None:
        self.kind = kind
        self.arg = arg
        self.name = name

    @property
    def is_message(self) -> bool:
        return self.kind in {"Value", "dynamic", "list", "map", "nominal"}

    def __repr__(self) -> str:
        if self.kind == "nominal":
            return f"TypeSpec('nominal', {self.arg!r}, {self.name!r})"
        return f"TypeSpec({self.kind!r}, {self.arg!r})"


def _type_error(text: str, message: str) -> PayloadError:
    return PayloadError(f"invalid type {text!r}: {message}", "TypeParseError")


def parse_type(text: str) -> TypeSpec:
    if not isinstance(text, str):
        raise _type_error(text, "type must be a string")
    pos = 0
    length = len(text)

    def skip_ws() -> None:
        nonlocal pos
        while pos < length and text[pos].isspace():
            pos += 1

    def identifier() -> str:
        nonlocal pos
        skip_ws()
        start = pos
        while pos < length and (text[pos].isalnum() or text[pos] == "_"):
            pos += 1
        if start == pos:
            raise _type_error(text, f"expected a type name at position {pos + 1}")
        return text[start:pos]

    def expect(char: str) -> None:
        nonlocal pos
        skip_ws()
        if pos >= length or text[pos] != char:
            raise _type_error(text, f"expected {char!r} at position {pos + 1}")
        pos += 1

    def parse_inner(depth: int = 0) -> TypeSpec:
        nonlocal pos
        if depth > MAX_NESTING_DEPTH:
            raise _type_error(text, f"type nesting depth exceeds {MAX_NESTING_DEPTH}")
        name = identifier()
        if name == "any":
            raise _type_error(text, "any is retired; use Value instead")
        if name == "dynamic":
            if depth > 0:
                raise _type_error(text, "'dynamic' is only allowed as a top-level pin type")
            return TypeSpec("dynamic")
        if name == "queue":
            skip_ws()
            if pos >= length or text[pos] != "<":
                raise _type_error(
                    text,
                    "bare 'queue' is no longer supported; use parameterized queue<T> with a canonical element type (for example queue<Value>)",
                )
            expect("<")
            item = parse_inner(depth + 1)
            expect(">")
            if _contains_resource(item):
                raise _type_error(text, "queue element type cannot itself be a resource")
            if item.kind == "dynamic":
                raise _type_error(text, "queue element type cannot be the 'dynamic' pin type")
            return TypeSpec("queue", item)
        if name in ("callable", "job"):
            raise _type_error(
                text,
                f"resource type '{name}' has been retired; queues are now parameterized queue<T> data buffers",
            )
        if name in PRIMITIVE_TYPES:
            return TypeSpec(name)
        if name == "list":
            expect("<")
            item = parse_inner(depth + 1)
            expect(">")
            if item.kind in RESOURCE_TYPES:
                raise _type_error(text, "resource types cannot be nested in list or map")
            return TypeSpec("list", item)
        if name == "map":
            expect("<")
            key = parse_inner(depth + 1)
            if key.kind != "string":
                raise _type_error(text, "map keys must be 'string'")
            expect(",")
            value = parse_inner(depth + 1)
            expect(">")
            if value.kind in RESOURCE_TYPES:
                raise _type_error(text, "resource types cannot be nested in list or map")
            return TypeSpec("map", value)
        # Workers do not receive the catalog's NominalRegistry. Nominal and
        # prelude type names (PascalCase, optionally generic, e.g. ``Point``,
        # ``Shape``, ``Result<Point>``, ``Error``) are carried as dynamic
        # structural shapes and encoded/decoded like ``Value`` maps; the core
        # boundary validates the exact nominal record/enum/Error/Result shape.
        if name and name[0].isupper():
            args: list[TypeSpec] = []
            has_arguments = False
            skip_ws()
            if pos < length and text[pos] == "<":
                has_arguments = True
                expect("<")
                while True:
                    arg = parse_inner(depth + 1)
                    if _contains_resource(arg):
                        raise _type_error(
                            text,
                            "resource types cannot be nested in nominal type arguments",
                        )
                    args.append(arg)
                    skip_ws()
                    if pos < length and text[pos] == ",":
                        pos += 1
                        continue
                    break
                expect(">")
            if name == "Result":
                if not has_arguments or len(args) != 1:
                    raise _type_error(
                        text,
                        "prelude type 'Result' expects 1 type argument: Result<T>",
                    )
            elif name == "Error":
                if has_arguments:
                    raise _type_error(
                        text,
                        "prelude type 'Error' takes no type arguments",
                    )
            return TypeSpec("nominal", tuple(args), name)
        raise _type_error(text, f"unsupported type '{name}'")

    spec = parse_inner()
    skip_ws()
    if pos != length:
        raise _type_error(text, f"unexpected trailing input at position {pos + 1}")
    return spec


def _contains_resource(spec: TypeSpec) -> bool:
    if spec.kind in RESOURCE_TYPES:
        return True
    if spec.kind in {"list", "map"}:
        return _contains_resource(spec.arg)
    if spec.kind == "nominal":
        return any(_contains_resource(arg) for arg in spec.arg)
    return False


def format_type(spec: TypeSpec) -> str:
    if spec.kind == "list":
        return f"list<{format_type(spec.arg)}>"
    if spec.kind == "map":
        return f"map<string, {format_type(spec.arg)}>"
    if spec.kind == "queue":
        return f"queue<{format_type(spec.arg)}>"
    if spec.kind == "nominal":
        if spec.arg:
            return f"{spec.name}<{', '.join(format_type(arg) for arg in spec.arg)}>"
        return str(spec.name)
    return spec.kind


def py_repr_string(value: str) -> str:
    return repr(value)


def encode_varint(value: int) -> bytes:
    out = bytearray()
    while True:
        byte = value & 0x7F
        value >>= 7
        if value:
            byte |= 0x80
        out.append(byte)
        if not value:
            return bytes(out)


def zigzag_encode(value: int) -> int:
    return ((value << 1) ^ (value >> 63)) & ((1 << 64) - 1)


def zigzag_decode(value: int) -> int:
    return (value >> 1) ^ -(value & 1)


def write_tag(out: bytearray, field: int, wire: int) -> None:
    out.extend(encode_varint((field << 3) | wire))


def write_varint_field(out: bytearray, field: int, value: int) -> None:
    write_tag(out, field, WIRE_VARINT)
    out.extend(encode_varint(value & ((1 << 64) - 1)))


def write_bool_field(out: bytearray, field: int, value: bool) -> None:
    write_tag(out, field, WIRE_VARINT)
    out.extend(encode_varint(1 if value else 0))


def write_int32_field(out: bytearray, field: int, value: int) -> None:
    write_tag(out, field, WIRE_VARINT)
    out.extend(encode_varint(value & ((1 << 64) - 1)))


def write_i64_field(out: bytearray, field: int, value: int) -> None:
    write_tag(out, field, WIRE_VARINT)
    out.extend(encode_varint(zigzag_encode(value)))


def write_f64_field(out: bytearray, field: int, value: float) -> None:
    import struct

    write_tag(out, field, WIRE_FIXED64)
    out.extend(struct.pack("<d", value))


def write_len_field(out: bytearray, field: int, data: bytes) -> None:
    write_tag(out, field, WIRE_LENGTH_DELIMITED)
    out.extend(encode_varint(len(data)))
    out.extend(data)


def write_string_field(out: bytearray, field: int, value: str) -> None:
    write_len_field(out, field, value.encode("utf-8"))


class Reader:
    __slots__ = ("data", "pos")

    def __init__(self, data: bytes) -> None:
        self.data = data
        self.pos = 0

    def remaining(self) -> int:
        return len(self.data) - self.pos

    def read_varint(self) -> int:
        result = 0
        shift = 0
        for index in range(10):
            if self.pos >= len(self.data):
                raise WireError("unexpected end of protobuf message")
            byte = self.data[self.pos]
            self.pos += 1
            if index == 9 and byte > 1:
                raise WireError("protobuf varint overflow")
            result |= (byte & 0x7F) << shift
            if not (byte & 0x80):
                return result
            shift += 7
        raise WireError("protobuf varint overflow")

    def next_field(self) -> tuple[int, int] | None:
        if self.pos >= len(self.data):
            return None
        key = self.read_varint()
        field = key >> 3
        wire = key & 7
        if field == 0 or field > 0x1FFFFFFF:
            raise WireError("protobuf field number out of range")
        return field, wire

    def read_len(self) -> bytes:
        length = self.read_varint()
        if length > self.remaining():
            raise WireError("protobuf length-delimited field overruns message")
        start = self.pos
        self.pos += length
        return self.data[start : self.pos]

    def read_fixed64(self) -> int:
        import struct

        if self.remaining() < 8:
            raise WireError("unexpected end of fixed64 field")
        value = struct.unpack_from("<Q", self.data, self.pos)[0]
        self.pos += 8
        return value

    def read_fixed32(self) -> int:
        import struct

        if self.remaining() < 4:
            raise WireError("unexpected end of fixed32 field")
        value = struct.unpack_from("<I", self.data, self.pos)[0]
        self.pos += 4
        return value

    def skip(self, wire: int) -> None:
        if wire == WIRE_VARINT:
            self.read_varint()
        elif wire == WIRE_FIXED64:
            self.read_fixed64()
        elif wire == WIRE_LENGTH_DELIMITED:
            self.read_len()
        elif wire == WIRE_FIXED32:
            self.read_fixed32()
        else:
            raise WireError(f"unsupported protobuf wire type {wire}")


def coerce_value(
    value: object, spec: TypeSpec, path: str, depth: int = 0
) -> object:
    if depth > MAX_NESTING_DEPTH:
        raise PayloadError(
            f"{path}: maximum nesting depth exceeded (limit {MAX_NESTING_DEPTH})"
        )
    kind = spec.kind
    if kind == "bool":
        if not isinstance(value, bool):
            raise PayloadError(f"{path} expects bool, got {type(value).__name__}")
        return value
    if kind == "int":
        if isinstance(value, bool) or not isinstance(value, int):
            raise PayloadError(f"{path} expects int, got {type(value).__name__}")
        if not INT64_MIN <= value <= INT64_MAX:
            raise PayloadError(
                f"{path}: integer {value} is outside the signed 64-bit range"
            )
        return value
    if kind == "float":
        if isinstance(value, bool) or not isinstance(value, (int, float)):
            raise PayloadError(f"{path} expects float, got {type(value).__name__}")
        if isinstance(value, int):
            if not INT64_MIN <= value <= INT64_MAX:
                raise PayloadError(
                    f"{path}: integer {value} is outside the signed 64-bit range"
                )
            result = float(value)
        else:
            result = value
        if not math.isfinite(result):
            raise PayloadError(
                f"{path}: non-finite float {value!r} is not canonical"
            )
        return result
    if kind == "string":
        if not isinstance(value, str):
            raise PayloadError(f"{path} expects string, got {type(value).__name__}")
        return value
    if kind == "bytes":
        if isinstance(value, (bytes, bytearray)):
            return bytes(value)
        raise PayloadError(f"{path} expects bytes, got {type(value).__name__}")
    if kind == "list":
        if not isinstance(value, (list, tuple)):
            raise PayloadError(
                f"{path} expects {format_type(spec)}, got {type(value).__name__}"
            )
        return [
            coerce_value(item, spec.arg, f"{path}[{index}]", depth + 1)
            for index, item in enumerate(value)
        ]
    if kind == "map":
        if not isinstance(value, dict):
            raise PayloadError(
                f"{path} expects {format_type(spec)}, got {type(value).__name__}"
            )
        result: dict[str, object] = {}
        for key, item in value.items():
            if not isinstance(key, str):
                raise PayloadError(
                    f"{path}: Value-map keys must be strings, got {type(key).__name__}"
                )
            result[key] = coerce_value(item, spec.arg, f"{path}[{key!r}]", depth + 1)
        return result
    if kind in {"Value", "dynamic", "nominal"}:
        return coerce_any(value, path, depth)
    if kind in RESOURCE_TYPES:
        raise PayloadError(f"{path}: resource type '{kind}' is not a canonical data value")
    raise PayloadError(f"{path}: unsupported canonical type {kind!r}")


def coerce_any(value: object, path: str, depth: int = 0) -> object:
    if depth > MAX_NESTING_DEPTH:
        raise PayloadError(
            f"{path}: maximum nesting depth exceeded (limit {MAX_NESTING_DEPTH})"
        )
    if value is None:
        return None
    if isinstance(value, bool):
        return value
    if isinstance(value, int):
        if not INT64_MIN <= value <= INT64_MAX:
            raise PayloadError(
                f"{path}: integer {value} is outside the signed 64-bit range"
            )
        return value
    if isinstance(value, float):
        if not math.isfinite(value):
            raise PayloadError(
                f"{path}: non-finite float {value!r} is not JSON-compatible"
            )
        return value
    if isinstance(value, str):
        return value
    if isinstance(value, (bytes, bytearray)):
        return bytes(value)
    if isinstance(value, (list, tuple)):
        return [coerce_any(item, path, depth + 1) for item in value]
    if isinstance(value, dict):
        result: dict[str, object] = {}
        for key, item in value.items():
            if not isinstance(key, str):
                raise PayloadError(
                    f"{path}: Value-map keys must be strings, got {type(key).__name__}"
                )
            result[key] = coerce_any(item, path, depth + 1)
        return result
    raise PayloadError(
        f"{path}: value of type {type(value).__name__} is not canonical for type 'Value'"
    )


def _is_default_scalar(spec: TypeSpec, value: object) -> bool:
    if spec.kind == "bool":
        return value is False
    if spec.kind == "int":
        return value == 0
    if spec.kind == "float":
        import struct

        return struct.pack("<d", value) == b"\x00" * 8
    if spec.kind == "string":
        return value == ""
    if spec.kind == "bytes":
        return value == b""
    return False


def _write_scalar(
    out: bytearray, field: int, spec: TypeSpec, value: object, path: str
) -> None:
    if spec.kind == "bool":
        write_bool_field(out, field, bool(value))
    elif spec.kind == "int":
        write_i64_field(out, field, int(value))
    elif spec.kind == "float":
        if not math.isfinite(float(value)):
            raise PayloadError(f"{path}: non-finite float is not canonical")
        write_f64_field(out, field, float(value))
    elif spec.kind == "string":
        write_string_field(out, field, str(value))
    elif spec.kind == "bytes":
        write_len_field(out, field, bytes(value))
    else:
        raise PayloadError(f"{path}: unsupported scalar type {spec.kind}")


def _encode_list_value(items: list[bytes]) -> bytes:
    nested = bytearray()
    for encoded in items:
        write_len_field(nested, 1, encoded)
    out = bytearray()
    write_len_field(out, 6, bytes(nested))
    return bytes(out)


def _encode_map_value(entries: list[tuple[str, bytes]]) -> bytes:
    nested = bytearray()
    for key, encoded in entries:
        entry = bytearray()
        if key:
            write_string_field(entry, 1, key)
        write_len_field(entry, 2, encoded)
        write_len_field(nested, 1, bytes(entry))
    out = bytearray()
    write_len_field(out, 7, bytes(nested))
    return bytes(out)


def _encode_any(value: object, path: str, depth: int) -> bytes:
    if depth > MAX_NESTING_DEPTH:
        raise PayloadError(
            f"{path}: maximum nesting depth exceeded (limit {MAX_NESTING_DEPTH})"
        )
    out = bytearray()
    if value is None:
        write_bool_field(out, 1, True)
    elif isinstance(value, bool):
        write_bool_field(out, 2, value)
    elif isinstance(value, int):
        write_i64_field(out, 3, value)
    elif isinstance(value, float):
        if not math.isfinite(value):
            raise PayloadError(
                f"{path}: non-finite float {value!r} is not JSON-compatible"
            )
        write_f64_field(out, 4, value)
    elif isinstance(value, str):
        write_string_field(out, 5, value)
    elif isinstance(value, (bytes, bytearray)):
        write_len_field(out, 8, bytes(value))
    elif isinstance(value, list):
        if depth + 1 > MAX_NESTING_DEPTH:
            raise PayloadError(
                f"{path}: maximum nesting depth exceeded (limit {MAX_NESTING_DEPTH})"
            )
        return _encode_list_value(
            [_encode_any(item, path, depth + 1) for item in value]
        )
    elif isinstance(value, dict):
        if depth + 1 > MAX_NESTING_DEPTH:
            raise PayloadError(
                f"{path}: maximum nesting depth exceeded (limit {MAX_NESTING_DEPTH})"
            )
        # Plain `Value` and map values always encode map entries in canonical
        # lexicographic key order.
        return _encode_map_value(
            [
                (key, _encode_any(value[key], path, depth + 1))
                for key in sorted(value)
            ]
        )
    else:
        raise PayloadError(
            f"{path}: value of type {type(value).__name__} is not canonical for type 'Value'"
        )
    return bytes(out)


def _encode_dynamic_nominal(value: object, path: str, depth: int) -> bytes:
    """Encode an unregistered nominal/dynamic shape.

    Workers do not receive the catalog's nominal registry, so a nominal
    record/enum has to travel as a dynamic SaberAny map. Keep the top-level
    dict insertion order (which mirrors the wire/declaration order for values
    decoded from the host), while nested maps use canonical sorted-key order
    so plain `map`/`Value` fields stay lexicographically ordered. Preserving
    declaration order for nested records through a registry-less worker remains
    a documented limitation; the core boundary re-encodes records in
    declaration order from the structural map.
    """
    if not isinstance(value, dict):
        return _encode_any(value, path, depth)
    if depth + 1 > MAX_NESTING_DEPTH:
        raise PayloadError(
            f"{path}: maximum nesting depth exceeded (limit {MAX_NESTING_DEPTH})"
        )
    return _encode_map_value(
        [
            (key, _encode_any(value[key], f"{path}.{key}", depth + 1))
            for key in value
        ]
    )


def _encode_error_nominal(value: object, path: str, depth: int) -> bytes:
    if not isinstance(value, dict):
        return _encode_any(value, path, depth)
    if depth + 1 > MAX_NESTING_DEPTH:
        raise PayloadError(
            f"{path}: maximum nesting depth exceeded (limit {MAX_NESTING_DEPTH})"
        )
    entries: list[tuple[str, bytes]] = []
    seen: set[str] = set()
    for field in ("category", "code", "message", "blame", "details", "trace", "stack"):
        if field not in value:
            continue
        seen.add(field)
        item = value[field]
        field_path = f"{path}.{field}"
        if field == "blame" and isinstance(item, dict):
            blame_entries: list[tuple[str, bytes]] = []
            blame_seen: set[str] = set()
            for blame_field in ("side", "node", "pin"):
                if blame_field in item:
                    blame_seen.add(blame_field)
                    blame_entries.append(
                        (
                            blame_field,
                            _encode_any(
                                item[blame_field],
                                f"{field_path}.{blame_field}",
                                depth + 2,
                            ),
                        )
                    )
            for key in sorted(key for key in item if key not in blame_seen):
                blame_entries.append(
                    (
                        key,
                        _encode_any(item[key], f"{field_path}.{key}", depth + 2),
                    )
                )
            entries.append((field, _encode_map_value(blame_entries)))
        else:
            entries.append(
                (field, _encode_any(item, field_path, depth + 1))
            )
    for key in sorted(key for key in value if key not in seen):
        entries.append((key, _encode_any(value[key], f"{path}.{key}", depth + 1)))
    return _encode_map_value(entries)


def _encode_result_nominal(spec: TypeSpec, value: object, path: str, depth: int) -> bytes:
    args = spec.arg if isinstance(spec.arg, tuple) else ()
    if not isinstance(value, dict):
        return _encode_any(value, path, depth)
    tag = value.get("tag")
    fields = value.get("fields")
    if not isinstance(tag, str) or not isinstance(fields, dict):
        return _encode_dynamic_nominal(value, path, depth)
    if depth + 1 > MAX_NESTING_DEPTH:
        raise PayloadError(
            f"{path}: maximum nesting depth exceeded (limit {MAX_NESTING_DEPTH})"
        )
    preferred = "value" if tag == "Ok" else ("error" if tag == "Err" else None)
    key_order: list[str] = []
    if preferred is not None and preferred in fields:
        key_order.append(preferred)
    key_order.extend(sorted(key for key in fields if key not in key_order))
    field_entries: list[tuple[str, bytes]] = []
    for key in key_order:
        item = fields[key]
        item_path = f"{path}.{key}"
        if key == "value" and tag == "Ok" and len(args) == 1:
            encoded = _encode_spec_value(args[0], item, item_path, depth + 2)
        elif key == "error" and tag == "Err":
            error_spec = TypeSpec("nominal", (), "Error")
            encoded = _encode_spec_value(error_spec, item, item_path, depth + 2)
        else:
            encoded = _encode_any(item, item_path, depth + 2)
        field_entries.append((key, encoded))
    return _encode_map_value(
        [
            ("tag", _encode_any(tag, f"{path}.tag", depth + 1)),
            ("fields", _encode_map_value(field_entries)),
        ]
    )


def _encode_spec_value(spec: TypeSpec, value: object, path: str, depth: int) -> bytes:
    if depth > MAX_NESTING_DEPTH:
        raise PayloadError(
            f"{path}: maximum nesting depth exceeded (limit {MAX_NESTING_DEPTH})"
        )
    if spec.kind in {"Value", "dynamic"}:
        return _encode_any(value, path, depth)
    if spec.kind == "list":
        if not isinstance(value, (list, tuple)):
            return _encode_any(value, path, depth)
        if depth + 1 > MAX_NESTING_DEPTH:
            raise PayloadError(
                f"{path}: maximum nesting depth exceeded (limit {MAX_NESTING_DEPTH})"
            )
        return _encode_list_value(
            [
                _encode_spec_value(spec.arg, item, f"{path}[{index}]", depth + 1)
                for index, item in enumerate(value)
            ]
        )
    if spec.kind == "map":
        if not isinstance(value, dict):
            return _encode_any(value, path, depth)
        if depth + 1 > MAX_NESTING_DEPTH:
            raise PayloadError(
                f"{path}: maximum nesting depth exceeded (limit {MAX_NESTING_DEPTH})"
            )
        return _encode_map_value(
            [
                (
                    key,
                    _encode_spec_value(spec.arg, value[key], f"{path}[{key!r}]", depth + 1),
                )
                for key in sorted(value)
            ]
        )
    if spec.kind == "nominal":
        if spec.name == "Error":
            return _encode_error_nominal(value, path, depth)
        if spec.name == "Result":
            return _encode_result_nominal(spec, value, path, depth)
        return _encode_dynamic_nominal(value, path, depth)
    return _encode_any(value, path, depth)


def _encode_message(spec: TypeSpec, value: object, path: str, depth: int) -> bytes:
    if depth > MAX_NESTING_DEPTH:
        raise PayloadError(
            f"{path}: maximum nesting depth exceeded (limit {MAX_NESTING_DEPTH})"
        )
    if spec.kind in {"Value", "dynamic"}:
        return _encode_any(value, path, depth)
    if spec.kind == "nominal":
        return _encode_spec_value(spec, value, path, depth)
    if spec.kind == "list":
        item_spec = spec.arg
        assert isinstance(value, list)
        out = bytearray()
        for index, item in enumerate(value):
            item_path = f"{path}[{index}]"
            if item_spec.is_message:
                encoded = _encode_message(item_spec, item, item_path, depth + 1)
                write_len_field(out, 1, encoded)
            else:
                _write_scalar(out, 1, item_spec, item, item_path)
        return bytes(out)
    if spec.kind == "map":
        value_spec = spec.arg
        assert isinstance(value, dict)
        out = bytearray()
        for key in sorted(value):
            item = value[key]
            item_path = f"{path}[{key!r}]"
            entry = bytearray()
            if key:
                write_string_field(entry, 1, key)
            if value_spec.is_message:
                encoded = _encode_message(value_spec, item, item_path, depth + 1)
                if encoded:
                    write_len_field(entry, 2, encoded)
            elif not _is_default_scalar(value_spec, item):
                _write_scalar(entry, 2, value_spec, item, item_path)
            write_len_field(out, 1, bytes(entry))
        return bytes(out)
    raise PayloadError(f"{path}: unsupported message type {spec.kind}")

def _pins_to_specs(pins: list[tuple[str, str | TypeSpec]]) -> list[tuple[str, TypeSpec]]:
    result: list[tuple[str, TypeSpec]] = []
    for name, type_spec in pins:
        spec = parse_type(type_spec) if isinstance(type_spec, str) else type_spec
        if spec.kind in RESOURCE_TYPES:
            raise PayloadError(
                f"resource type '{format_type(spec)}' cannot cross script/protobuf boundaries"
            )
        result.append((name, spec))
    return result


def encode_pins(
    pins: list[tuple[str, str | TypeSpec]],
    values: list[object] | tuple[object, ...],
    direction: str,
) -> bytes:
    specs = _pins_to_specs(pins)
    if len(values) != len(specs):
        if direction == "input":
            raise PayloadError(
                f"node expects {len(specs)} input value(s) but got {len(values)}"
            )
        raise PayloadError(
            f"node produces {len(specs)} output value(s) but got {len(values)}"
        )
    out = bytearray()
    for index, ((name, spec), value) in enumerate(zip(specs, values), 1):
        path = f"{direction} '{name}'"
        canonical = coerce_value(value, spec, path)
        if spec.is_message:
            encoded = _encode_message(spec, canonical, path, 0)
            write_len_field(out, index, encoded)
        elif not _is_default_scalar(spec, canonical):
            _write_scalar(out, index, spec, canonical, path)
    return bytes(out)


def _default_scalar(spec: TypeSpec) -> object:
    return {
        "bool": False,
        "int": 0,
        "float": 0.0,
        "string": "",
        "bytes": b"",
    }[spec.kind]


def _read_scalar(reader: Reader, wire: int, spec: TypeSpec, path: str) -> object:
    kind = spec.kind
    if kind == "bool":
        if wire != WIRE_VARINT:
            raise PayloadError(f"{path}: expected varint wire type for bool, got {wire}")
        return reader.read_varint() != 0
    if kind == "int":
        if wire != WIRE_VARINT:
            raise PayloadError(f"{path}: expected varint wire type for int, got {wire}")
        return zigzag_decode(reader.read_varint())
    if kind == "float":
        if wire != WIRE_FIXED64:
            raise PayloadError(f"{path}: expected fixed64 wire type for float, got {wire}")
        import struct

        value = struct.unpack("<d", struct.pack("<Q", reader.read_fixed64()))[0]
        if not math.isfinite(value):
            raise PayloadError(f"{path}: non-finite float is not canonical")
        return value
    if kind == "string":
        if wire != WIRE_LENGTH_DELIMITED:
            raise PayloadError(
                f"{path}: expected length-delimited wire type for string, got {wire}"
            )
        try:
            return reader.read_len().decode("utf-8")
        except UnicodeDecodeError as exc:
            raise PayloadError(f"{path}: invalid UTF-8 string: {exc}") from exc
    if kind == "bytes":
        if wire != WIRE_LENGTH_DELIMITED:
            raise PayloadError(
                f"{path}: expected length-delimited wire type for bytes, got {wire}"
            )
        return reader.read_len()
    raise PayloadError(f"{path}: unsupported scalar type {kind}")


def _decode_any(data: bytes, path: str, depth: int) -> object:
    if depth > MAX_NESTING_DEPTH:
        raise PayloadError(
            f"{path}: maximum nesting depth exceeded (limit {MAX_NESTING_DEPTH})"
        )
    reader = Reader(data)
    value: object = _MISSING
    while True:
        pair = reader.next_field()
        if pair is None:
            break
        field, wire = pair
        if field == 1:
            if wire != WIRE_VARINT:
                raise PayloadError(f"{path}: expected varint wire type for null_value, got {wire}")
            reader.read_varint()
            value = None
        elif field == 2:
            if wire != WIRE_VARINT:
                raise PayloadError(f"{path}: expected varint wire type for bool_value, got {wire}")
            value = reader.read_varint() != 0
        elif field == 3:
            if wire != WIRE_VARINT:
                raise PayloadError(f"{path}: expected varint wire type for int_value, got {wire}")
            value = zigzag_decode(reader.read_varint())
        elif field == 4:
            if wire != WIRE_FIXED64:
                raise PayloadError(f"{path}: expected fixed64 wire type for float_value, got {wire}")
            import struct

            value = struct.unpack("<d", struct.pack("<Q", reader.read_fixed64()))[0]
            if not math.isfinite(value):
                raise PayloadError(f"{path}: non-finite float is not canonical")
        elif field == 5:
            if wire != WIRE_LENGTH_DELIMITED:
                raise PayloadError(f"{path}: expected length-delimited string_value, got {wire}")
            try:
                value = reader.read_len().decode("utf-8")
            except UnicodeDecodeError as exc:
                raise PayloadError(f"{path}: invalid UTF-8 string: {exc}") from exc
        elif field == 6:
            if wire != WIRE_LENGTH_DELIMITED:
                raise PayloadError(f"{path}: expected length-delimited list_value, got {wire}")
            items = _decode_any_list(reader.read_len(), path, depth + 1)
            if isinstance(value, list):
                value.extend(items)
            else:
                value = items
        elif field == 7:
            if wire != WIRE_LENGTH_DELIMITED:
                raise PayloadError(f"{path}: expected length-delimited map_value, got {wire}")
            entries = _decode_any_map(reader.read_len(), path, depth + 1)
            if isinstance(value, dict):
                value.update(entries)
            else:
                value = entries
        elif field == 8:
            if wire != WIRE_LENGTH_DELIMITED:
                raise PayloadError(f"{path}: expected length-delimited bytes_value, got {wire}")
            value = reader.read_len()
        else:
            reader.skip(wire)
    if value is _MISSING:
        raise PayloadError(f"{path}: empty 'Value' value")
    return value


_MISSING = object()


def _decode_any_list(data: bytes, path: str, depth: int) -> list[object]:
    if depth > MAX_NESTING_DEPTH:
        raise PayloadError(
            f"{path}: maximum nesting depth exceeded (limit {MAX_NESTING_DEPTH})"
        )
    reader = Reader(data)
    items: list[object] = []
    while True:
        pair = reader.next_field()
        if pair is None:
            break
        field, wire = pair
        if field == 1:
            if wire != WIRE_LENGTH_DELIMITED:
                raise PayloadError(
                    f"{path}: expected length-delimited Value list item, got {wire}"
                )
            items.append(_decode_any(reader.read_len(), path, depth))
        else:
            reader.skip(wire)
    return items


def _decode_any_map(data: bytes, path: str, depth: int) -> dict[str, object]:
    if depth > MAX_NESTING_DEPTH:
        raise PayloadError(
            f"{path}: maximum nesting depth exceeded (limit {MAX_NESTING_DEPTH})"
        )
    reader = Reader(data)
    result: dict[str, object] = {}
    while True:
        pair = reader.next_field()
        if pair is None:
            break
        field, wire = pair
        if field == 1:
            if wire != WIRE_LENGTH_DELIMITED:
                raise PayloadError(f"{path}: expected length-delimited map entry, got {wire}")
            entry = Reader(reader.read_len())
            key = ""
            value: object = _MISSING
            while True:
                epair = entry.next_field()
                if epair is None:
                    break
                efield, ewire = epair
                if efield == 1:
                    if ewire != WIRE_LENGTH_DELIMITED:
                        raise PayloadError(f"{path}: expected length-delimited map key, got {ewire}")
                    try:
                        key = entry.read_len().decode("utf-8")
                    except UnicodeDecodeError as exc:
                        raise PayloadError(f"{path}: invalid UTF-8 string: {exc}") from exc
                elif efield == 2:
                    if ewire != WIRE_LENGTH_DELIMITED:
                        raise PayloadError(
                            f"{path}: expected length-delimited Value value, got {ewire}"
                        )
                    value = _decode_any(entry.read_len(), path, depth)
                else:
                    entry.skip(ewire)
            if value is _MISSING:
                raise PayloadError(f"{path}: empty 'Value' value")
            result[key] = value
        else:
            reader.skip(wire)
    return result


def _decode_list(data: bytes, item: TypeSpec, path: str, depth: int) -> list[object]:
    if depth > MAX_NESTING_DEPTH:
        raise PayloadError(
            f"{path}: maximum nesting depth exceeded (limit {MAX_NESTING_DEPTH})"
        )
    reader = Reader(data)
    items: list[object] = []
    while True:
        pair = reader.next_field()
        if pair is None:
            break
        field, wire = pair
        if field != 1:
            reader.skip(wire)
            continue
        item_path = f"{path}[{len(items)}]"
        if item.kind in {"bool", "int"}:
            if wire == WIRE_VARINT:
                raw = reader.read_varint()
                items.append(raw != 0 if item.kind == "bool" else zigzag_decode(raw))
            elif wire == WIRE_LENGTH_DELIMITED:
                packed = Reader(reader.read_len())
                while packed.pos < len(packed.data):
                    raw = packed.read_varint()
                    items.append(raw != 0 if item.kind == "bool" else zigzag_decode(raw))
            else:
                raise PayloadError(
                    f"{item_path}: expected varint or packed wire type, got {wire}"
                )
        elif item.kind == "float":
            if wire == WIRE_FIXED64:
                import struct

                value = struct.unpack("<d", struct.pack("<Q", reader.read_fixed64()))[0]
                if not math.isfinite(value):
                    raise PayloadError(f"{item_path}: non-finite float is not canonical")
                items.append(value)
            elif wire == WIRE_LENGTH_DELIMITED:
                packed_data = reader.read_len()
                if len(packed_data) % 8:
                    raise PayloadError(f"{path}: packed double field has invalid length")
                packed = Reader(packed_data)
                import struct

                while packed.pos < len(packed.data):
                    value = struct.unpack("<d", struct.pack("<Q", packed.read_fixed64()))[0]
                    if not math.isfinite(value):
                        raise PayloadError(f"{item_path}: non-finite float is not canonical")
                    items.append(value)
            else:
                raise PayloadError(
                    f"{item_path}: expected fixed64 or packed wire type, got {wire}"
                )
        elif item.kind in {"string", "bytes"}:
            items.append(_read_scalar(reader, wire, item, item_path))
        elif item.is_message:
            if wire != WIRE_LENGTH_DELIMITED:
                raise PayloadError(
                    f"{item_path}: expected length-delimited wire type for {item.kind}, got {wire}"
                )
            items.append(_decode_message(item, reader.read_len(), item_path, depth + 1))
        else:
            raise PayloadError(f"{path}: unsupported list item type {item.kind}")
    return items


def _decode_map_entry(
    data: bytes, value_spec: TypeSpec, path: str, depth: int
) -> tuple[str, object]:
    reader = Reader(data)
    key = ""
    scalar_value: object = _MISSING
    message_parts = bytearray()
    message_present = False
    while True:
        pair = reader.next_field()
        if pair is None:
            break
        field, wire = pair
        if field == 1:
            if wire != WIRE_LENGTH_DELIMITED:
                raise PayloadError(f"{path}: expected length-delimited map key, got {wire}")
            try:
                key = reader.read_len().decode("utf-8")
            except UnicodeDecodeError as exc:
                raise PayloadError(f"{path}: invalid UTF-8 string: {exc}") from exc
        elif field == 2:
            item_path = f"{path}[{key!r}]"
            if value_spec.is_message:
                if wire != WIRE_LENGTH_DELIMITED:
                    raise PayloadError(
                        f"{item_path}: expected length-delimited wire type for {value_spec.kind}, got {wire}"
                    )
                message_parts.extend(reader.read_len())
                message_present = True
            else:
                scalar_value = _read_scalar(reader, wire, value_spec, item_path)
        else:
            reader.skip(wire)
    item_path = f"{path}[{key!r}]"
    if value_spec.is_message:
        if message_present:
            value = _decode_message(value_spec, bytes(message_parts), item_path, depth + 1)
        elif value_spec.kind in {"Value", "dynamic"}:
            raise PayloadError(f"{item_path}: empty '{format_type(value_spec)}' value")
        elif value_spec.kind == "list":
            value = []
        elif value_spec.kind == "map":
            value = {}
        elif value_spec.kind == "nominal":
            raise PayloadError(f"{item_path}: empty '{format_type(value_spec)}' value")
        else:
            value = {}
    else:
        value = None if scalar_value is _MISSING else scalar_value
        if scalar_value is _MISSING:
            value = _default_scalar(value_spec)
    return key, value


def _decode_map(data: bytes, value_spec: TypeSpec, path: str, depth: int) -> dict[str, object]:
    if depth > MAX_NESTING_DEPTH:
        raise PayloadError(
            f"{path}: maximum nesting depth exceeded (limit {MAX_NESTING_DEPTH})"
        )
    reader = Reader(data)
    result: dict[str, object] = {}
    while True:
        pair = reader.next_field()
        if pair is None:
            break
        field, wire = pair
        if field != 1:
            reader.skip(wire)
            continue
        if wire != WIRE_LENGTH_DELIMITED:
            raise PayloadError(f"{path}: expected length-delimited map entry, got {wire}")
        key, value = _decode_map_entry(reader.read_len(), value_spec, path, depth)
        result[key] = value
    return result


def _decode_message(spec: TypeSpec, data: bytes, path: str, depth: int) -> object:
    if depth > MAX_NESTING_DEPTH:
        raise PayloadError(
            f"{path}: maximum nesting depth exceeded (limit {MAX_NESTING_DEPTH})"
        )
    if spec.kind in {"Value", "dynamic", "nominal"}:
        return _decode_any(data, path, depth)
    if spec.kind == "list":
        return _decode_list(data, spec.arg, path, depth)
    if spec.kind == "map":
        return _decode_map(data, spec.arg, path, depth)
    raise PayloadError(f"{path}: unsupported message type {spec.kind}")


def decode_pins(
    pins: list[tuple[str, str | TypeSpec]],
    data: bytes,
    direction: str,
) -> list[object]:
    specs = _pins_to_specs(pins)
    if len(data) > MAX_FRAME_BYTES:
        raise PayloadError(
            f"cannot decode node {direction} payload: message exceeds {MAX_FRAME_BYTES} bytes"
        )
    reader = Reader(data)
    scalars: list[object] = [_MISSING] * len(specs)
    messages: list[bytearray | None] = [None] * len(specs)
    total = len(specs)
    try:
        while True:
            pair = reader.next_field()
            if pair is None:
                break
            field, wire = pair
            if 1 <= field <= total:
                index = field - 1
                name, spec = specs[index]
                path = f"{direction} '{name}'"
                if spec.is_message:
                    if wire != WIRE_LENGTH_DELIMITED:
                        raise PayloadError(
                            f"{path}: expected length-delimited wire type for {spec.kind}, got {wire}"
                        )
                    chunk = reader.read_len()
                    if messages[index] is None:
                        messages[index] = bytearray(chunk)
                    else:
                        messages[index].extend(chunk)  # type: ignore[union-attr]
                else:
                    scalars[index] = _read_scalar(reader, wire, spec, path)
            else:
                reader.skip(wire)
    except WireError as exc:
        if isinstance(exc, PayloadError):
            raise
        raise PayloadError(f"cannot decode node {direction} payload: {exc}") from exc
    output: list[object] = []
    for index, (name, spec) in enumerate(specs):
        path = f"{direction} '{name}'"
        if spec.is_message:
            buffer = messages[index]
            if buffer is not None:
                output.append(_decode_message(spec, bytes(buffer), path, 0))
            elif spec.kind == "list":
                output.append([])
            elif spec.kind == "map":
                output.append({})
            elif spec.kind in {"Value", "dynamic"}:
                raise PayloadError(
                    f"{path}: missing value for type '{format_type(spec)}'"
                )
            else:
                raise PayloadError(
                    f"{path}: missing value for type '{format_type(spec)}'"
                )
        elif scalars[index] is not _MISSING:
            output.append(scalars[index])
        else:
            output.append(_default_scalar(spec))
    return output


def _decode_pin_contract(data: bytes) -> tuple[str, str, int]:
    reader = Reader(data)
    name = ""
    type_name = ""
    output_group = 0
    while True:
        pair = reader.next_field()
        if pair is None:
            break
        field, wire = pair
        if field in (1, 2):
            if wire != WIRE_LENGTH_DELIMITED:
                raise WireError(f"PinSpec field {field} must be length-delimited")
            raw = reader.read_len()
            try:
                text = raw.decode("utf-8")
            except UnicodeDecodeError as exc:
                raise WireError(f"PinSpec field {field}: invalid UTF-8: {exc}") from exc
            if field == 1:
                name = text
            else:
                type_name = text
        elif field == 3:
            if wire != WIRE_VARINT:
                raise WireError("PinSpec.output_group must be a varint")
            raw = reader.read_varint()
            if raw > 0xFFFFFFFF:
                raise WireError("PinSpec.output_group is outside the uint32 range")
            output_group = raw
        else:
            reader.skip(wire)
    return name, type_name, output_group


def _decode_contract(
    data: bytes,
) -> tuple[
    list[tuple[str, str]],
    list[tuple[str, str]],
    list[int],
    list[str],
    list[str],
]:
    reader = Reader(data)
    inputs: list[tuple[str, str]] = []
    outputs: list[tuple[str, str]] = []
    output_groups: list[int] = []
    exec_in_names: list[str] = []
    exec_out_names: list[str] = []
    while True:
        pair = reader.next_field()
        if pair is None:
            break
        field, wire = pair
        if field in (1, 2):
            if wire != WIRE_LENGTH_DELIMITED:
                raise WireError(f"NodeContract field {field} must be length-delimited")
            pin = _decode_pin_contract(reader.read_len())
            if field == 1:
                inputs.append((pin[0], pin[1]))
            else:
                outputs.append((pin[0], pin[1]))
                output_groups.append(pin[2])
        elif field == 3:
            exec_in_names.append(_read_string(reader, wire, "NodeContract.execIn"))
        elif field == 4:
            exec_out_names.append(_read_string(reader, wire, "NodeContract.execOut"))
        else:
            reader.skip(wire)
    # Keep output_groups aligned even if pins were decoded out of order in a
    # pathological message.
    if len(output_groups) != len(outputs):
        output_groups = [0] * len(outputs)
    return inputs, outputs, output_groups, exec_in_names, exec_out_names


def _read_string(reader: Reader, wire: int, name: str) -> str:
    if wire != WIRE_LENGTH_DELIMITED:
        raise WireError(f"{name} must be length-delimited (got wire type {wire})")
    try:
        return reader.read_len().decode("utf-8")
    except UnicodeDecodeError as exc:
        raise WireError(f"{name}: invalid UTF-8: {exc}") from exc


class WorkerRequest:
    __slots__ = (
        "protocol_version",
        "request_id",
        "node_name",
        "function_name",
        "language",
        "language_version",
        "catalog_root",
        "script_path",
        "files",
        "inputs_pins",
        "output_pins",
        "output_groups",
        "exec_in_names",
        "exec_out_names",
        "input_bytes",
        "timeout_ms",
        "event_component",
    )

    def __init__(self) -> None:
        self.protocol_version = 0
        self.request_id = 0
        self.node_name = ""
        self.function_name = ""
        self.language = ""
        self.language_version = ""
        self.catalog_root = ""
        self.script_path = ""
        self.files: list[str] = []
        self.inputs_pins: list[tuple[str, str]] = []
        self.output_pins: list[tuple[str, str]] = []
        self.output_groups: list[int] = []
        self.exec_in_names: list[str] = []
        self.exec_out_names: list[str] = []
        self.input_bytes = b""
        self.timeout_ms = 0
        self.event_component = False


def decode_worker_request(data: bytes) -> WorkerRequest:
    if len(data) > MAX_FRAME_BYTES:
        raise WireError(f"protobuf message exceeds {MAX_FRAME_BYTES} bytes")
    reader = Reader(data)
    request = WorkerRequest()
    while True:
        pair = reader.next_field()
        if pair is None:
            break
        field, wire = pair
        if field == 1:
            if wire != WIRE_VARINT:
                raise WireError("WorkerRequest.protocol_version must be a varint")
            raw = reader.read_varint()
            if raw > 0xFFFFFFFF:
                raise WireError("WorkerRequest.protocol_version is outside the uint32 range")
            request.protocol_version = raw
        elif field == 2:
            if wire != WIRE_VARINT:
                raise WireError("WorkerRequest.request_id must be a varint")
            request.request_id = reader.read_varint()
        elif field == 3:
            request.node_name = _read_string(reader, wire, "WorkerRequest.node_name")
        elif field == 4:
            request.language = _read_string(reader, wire, "WorkerRequest.language")
        elif field == 5:
            request.language_version = _read_string(
                reader, wire, "WorkerRequest.language_version"
            )
        elif field == 6:
            request.catalog_root = _read_string(reader, wire, "WorkerRequest.catalog_root")
        elif field == 7:
            request.script_path = _read_string(reader, wire, "WorkerRequest.script_path")
        elif field == 8:
            request.files.append(_read_string(reader, wire, "WorkerRequest.files"))
        elif field == 9:
            if wire != WIRE_LENGTH_DELIMITED:
                raise WireError("WorkerRequest.contract must be length-delimited")
            (
                inputs,
                outputs,
                output_groups,
                exec_in_names,
                exec_out_names,
            ) = _decode_contract(reader.read_len())
            request.inputs_pins.extend(inputs)
            request.output_pins.extend(outputs)
            request.output_groups.extend(output_groups)
            request.exec_in_names.extend(exec_in_names)
            request.exec_out_names.extend(exec_out_names)
        elif field == 10:
            if wire != WIRE_LENGTH_DELIMITED:
                raise WireError("WorkerRequest.inputs must be length-delimited")
            request.input_bytes = reader.read_len()
        elif field == 11:
            if wire != WIRE_VARINT:
                raise WireError("WorkerRequest.timeout_ms must be a varint")
            request.timeout_ms = reader.read_varint()
        elif field == 12:
            if wire != WIRE_VARINT:
                raise WireError("WorkerRequest.event_component must be a varint")
            raw = reader.read_varint()
            if raw not in (0, 1):
                raise WireError(
                    f"WorkerRequest.event_component has invalid boolean value {raw}"
                )
            request.event_component = raw == 1
        elif field == 13:
            request.function_name = _read_string(
                reader, wire, "WorkerRequest.function_name"
            )
        else:
            reader.skip(wire)
    return request


def encode_worker_response(
    request_id: int,
    status: int,
    outputs: bytes = b"",
    error_type: str = "",
    error_message: str = "",
    error_stack: str = "",
) -> bytes:
    out = bytearray()
    write_varint_field(out, 1, PROTOCOL_VERSION)
    if request_id:
        write_varint_field(out, 2, request_id)
    if status:
        write_int32_field(out, 3, status)
    if outputs:
        write_len_field(out, 4, outputs)
    if error_type:
        write_string_field(out, 5, error_type)
    if error_message:
        write_string_field(out, 6, error_message)
    if error_stack:
        write_string_field(out, 7, error_stack)
    return bytes(out)


def encode_canonical_value(value: object) -> bytes:
    return _encode_any(value, "value", 0)


def decode_canonical_value(data: bytes) -> object:
    return _decode_any(data, "value", 0)


class QueueBatch:
    __slots__ = ("pin_name", "pin_ordinal", "items", "closed")

    def __init__(
        self,
        pin_name: str = "",
        pin_ordinal: int = 0,
        items: list[bytes] | None = None,
        closed: bool = False,
    ) -> None:
        self.pin_name = pin_name
        self.pin_ordinal = pin_ordinal
        self.items = list(items or [])
        self.closed = closed


def encode_queue_batch(batch: QueueBatch) -> bytes:
    out = bytearray()
    if batch.pin_name:
        write_string_field(out, 1, batch.pin_name)
    if batch.pin_ordinal:
        write_varint_field(out, 2, batch.pin_ordinal)
    for item in batch.items:
        write_len_field(out, 3, item)
    if batch.closed:
        write_bool_field(out, 4, True)
    return bytes(out)


def decode_queue_batch(data: bytes) -> QueueBatch:
    reader = Reader(data)
    batch = QueueBatch()
    while True:
        pair = reader.next_field()
        if pair is None:
            break
        field, wire = pair
        if field == 1:
            batch.pin_name = _read_string(reader, wire, "QueueBatch.pin_name")
        elif field == 2:
            if wire != WIRE_VARINT:
                raise WireError("QueueBatch.pin_ordinal must be a varint")
            raw = reader.read_varint()
            if raw > 0xFFFFFFFF:
                raise WireError("QueueBatch.pin_ordinal is outside the uint32 range")
            batch.pin_ordinal = raw
        elif field == 3:
            if wire != WIRE_LENGTH_DELIMITED:
                raise WireError("QueueBatch.items must be length-delimited")
            batch.items.append(reader.read_len())
        elif field == 4:
            if wire != WIRE_VARINT:
                raise WireError("QueueBatch.closed must be a varint")
            batch.closed = reader.read_varint() != 0
        else:
            reader.skip(wire)
    return batch


class SessionFrame:
    __slots__ = (
        "protocol_version",
        "kind",
        "exec_ordinal",
        "exec_name",
        "queues",
        "payload",
        "status",
        "error_type",
        "error_code",
        "error_message",
        "error_stack",
    )

    def __init__(self, kind: int = 0) -> None:
        # Matches the Rust/core decoder: a missing protocol_version decodes as
        # 0 and is rejected by the handshake rather than assuming current.
        self.protocol_version = 0
        self.kind = kind
        self.exec_ordinal = 0
        self.exec_name = ""
        self.queues: list[QueueBatch] = []
        self.payload = b""
        self.status = 0
        self.error_type = ""
        self.error_code = ""
        self.error_message = ""
        self.error_stack = ""


def encode_session_frame(
    kind: int,
    exec_ordinal: int = 0,
    exec_name: str = "",
    queues: list[QueueBatch] | tuple[QueueBatch, ...] = (),
    payload: bytes = b"",
    status: int = 0,
    error_type: str = "",
    error_code: str = "",
    error_message: str = "",
    error_stack: str = "",
) -> bytes:
    out = bytearray()
    write_varint_field(out, 1, PROTOCOL_VERSION)
    if kind:
        write_varint_field(out, 2, kind)
    if exec_ordinal:
        write_varint_field(out, 3, exec_ordinal)
    if exec_name:
        write_string_field(out, 4, exec_name)
    for batch in queues:
        write_len_field(out, 5, encode_queue_batch(batch))
    if payload:
        write_len_field(out, 6, payload)
    if status:
        write_int32_field(out, 7, status)
    if error_type:
        write_string_field(out, 8, error_type)
    if error_code:
        write_string_field(out, 9, error_code)
    if error_message:
        write_string_field(out, 10, error_message)
    if error_stack:
        write_string_field(out, 11, error_stack)
    return bytes(out)


def decode_session_frame(data: bytes) -> SessionFrame:
    if len(data) > MAX_FRAME_BYTES:
        raise WireError(f"protobuf message exceeds {MAX_FRAME_BYTES} bytes")
    reader = Reader(data)
    frame = SessionFrame()
    while True:
        pair = reader.next_field()
        if pair is None:
            break
        field, wire = pair
        if field == 1:
            if wire != WIRE_VARINT:
                raise WireError("SessionFrame.protocol_version must be a varint")
            raw = reader.read_varint()
            if raw > 0xFFFFFFFF:
                raise WireError(
                    "SessionFrame.protocol_version is outside the uint32 range"
                )
            frame.protocol_version = raw
        elif field == 2:
            if wire != WIRE_VARINT:
                raise WireError("SessionFrame.kind must be a varint")
            raw = reader.read_varint()
            if raw > 0xFFFFFFFF:
                raise WireError("SessionFrame.kind is outside the uint32 range")
            frame.kind = raw
        elif field == 3:
            if wire != WIRE_VARINT:
                raise WireError("SessionFrame.exec_ordinal must be a varint")
            raw = reader.read_varint()
            if raw > 0xFFFFFFFF:
                raise WireError(
                    "SessionFrame.exec_ordinal is outside the uint32 range"
                )
            frame.exec_ordinal = raw
        elif field == 4:
            frame.exec_name = _read_string(reader, wire, "SessionFrame.exec_name")
        elif field == 5:
            if wire != WIRE_LENGTH_DELIMITED:
                raise WireError("SessionFrame.queues must be length-delimited")
            frame.queues.append(decode_queue_batch(reader.read_len()))
        elif field == 6:
            if wire != WIRE_LENGTH_DELIMITED:
                raise WireError("SessionFrame.payload must be length-delimited")
            frame.payload = reader.read_len()
        elif field == 7:
            if wire != WIRE_VARINT:
                raise WireError("SessionFrame.status must be a varint")
            raw = reader.read_varint()
            frame.status = raw - (1 << 64) if raw >= (1 << 63) else raw
        elif field == 8:
            frame.error_type = _read_string(reader, wire, "SessionFrame.error_type")
        elif field == 9:
            frame.error_code = _read_string(reader, wire, "SessionFrame.error_code")
        elif field == 10:
            frame.error_message = _read_string(
                reader, wire, "SessionFrame.error_message"
            )
        elif field == 11:
            frame.error_stack = _read_string(reader, wire, "SessionFrame.error_stack")
        else:
            reader.skip(wire)
    return frame
