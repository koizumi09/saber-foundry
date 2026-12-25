"""Canonical Saber pin types and generated protobuf payload schemas.

Pin types are a small, portable grammar:

    bool | int | float | string | bytes | any
    list<T>
    map<string, T>

``any`` carries JSON-compatible values (``None``, ``bool``, ``int``, ``float``,
``string``, lists, and string-keyed maps).  Protobuf messages are generated

dynamically from these declarations so that no ``protoc`` invocation or extra
files in the user's project are needed.
"""

from __future__ import annotations

import math
from dataclasses import dataclass
from typing import Any

from google.protobuf import descriptor_pb2, descriptor_pool, message_factory

PRIMITIVE_TYPES = frozenset({"bool", "int", "float", "string", "bytes", "any"})
RESOURCE_TYPES = frozenset({"queue", "callable", "job"})
_INT64_MIN = -(2**63)
_INT64_MAX = 2**63 - 1

_FIELD = descriptor_pb2.FieldDescriptorProto


class TypeParseError(ValueError):
    """Raised when a catalog pin type is not in the canonical grammar."""


class PayloadError(Exception):
    """Raised when a Python value cannot be converted to/from a protobuf payload."""

    def __init__(self, message: str, exception_type: str = "TypeError") -> None:
        super().__init__(message)
        self.exception_type = exception_type


@dataclass(frozen=True, slots=True)
class TypeSpec:
    kind: str
    args: tuple["TypeSpec", ...] = ()

    @property
    def is_message(self) -> bool:
        return self.kind in {"any", "list", "map"}

    @property
    def is_resource(self) -> bool:
        return self.kind in RESOURCE_TYPES

    @property
    def contains_resource(self) -> bool:
        return self.is_resource or any(arg.contains_resource for arg in self.args)


class _TypeParser:
    def __init__(self, text: str) -> None:
        self.text = text
        self.pos = 0

    def parse(self) -> TypeSpec:
        self._skip_ws()
        spec = self._parse_type()
        self._skip_ws()
        if self.pos != len(self.text):
            raise self._error(f"unexpected trailing input at position {self.pos + 1}")
        return spec

    def _error(self, message: str) -> TypeParseError:
        return TypeParseError(f"invalid type {self.text!r}: {message}")

    def _skip_ws(self) -> None:
        while self.pos < len(self.text) and self.text[self.pos].isspace():
            self.pos += 1

    def _peek(self) -> str | None:
        self._skip_ws()
        return self.text[self.pos] if self.pos < len(self.text) else None

    def _expect(self, char: str) -> None:
        self._skip_ws()
        if self.pos >= len(self.text) or self.text[self.pos] != char:
            raise self._error(f"expected {char!r} at position {self.pos + 1}")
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
            raise self._error(f"expected a type name at position {self.pos + 1}")
        return self.text[start : self.pos]

    def _parse_type(self) -> TypeSpec:
        name = self._identifier()
        if name in PRIMITIVE_TYPES or name in RESOURCE_TYPES:
            return TypeSpec(kind=name)
        if name == "list":
            self._expect("<")
            item = self._parse_type()
            self._expect(">")
            if item.contains_resource:
                raise self._error("resource types cannot be nested in list or map")
            return TypeSpec(kind="list", args=(item,))
        if name == "map":
            self._expect("<")
            key = self._parse_type()
            if key.kind != "string":
                raise self._error("map keys must be 'string'")
            self._expect(",")
            value = self._parse_type()
            self._expect(">")
            if value.contains_resource:
                raise self._error("resource types cannot be nested in list or map")
            return TypeSpec(kind="map", args=(value,))
        raise self._error(
            f"unsupported type '{name}'; supported types are bool, int, float, "
            "string, bytes, any, list<T>, map<string, T>, queue, callable, and job"
        )


def parse_type(text: str) -> TypeSpec:
    """Parse a canonical pin type string."""
    if not isinstance(text, str):
        raise TypeParseError(f"invalid type {text!r}: type must be a string")
    return _TypeParser(text).parse()


def format_type(spec: TypeSpec) -> str:
    if spec.kind == "list":
        return f"list<{format_type(spec.args[0])}>"
    if spec.kind == "map":
        return f"map<string, {format_type(spec.args[0])}>"
    return spec.kind


def _field_type(spec: TypeSpec) -> int:
    return {
        "bool": _FIELD.TYPE_BOOL,
        "int": _FIELD.TYPE_SINT64,
        "float": _FIELD.TYPE_DOUBLE,
        "string": _FIELD.TYPE_STRING,
        "bytes": _FIELD.TYPE_BYTES,
    }[spec.kind]


class _FileBuilder:
    """Build one self-contained descriptor file for a node payload schema."""

    def __init__(self, name: str) -> None:
        self.file = descriptor_pb2.FileDescriptorProto(
            name=name,
            package="saber",
            syntax="proto3",
        )
        self._helper_names: dict[TypeSpec, str] = {}
        self._any_types_added = False

    def add_message(
        self,
        name: str,
        fields: list[descriptor_pb2.FieldDescriptorProto],
        *,
        oneofs: list[str] | None = None,
        nested: list[descriptor_pb2.DescriptorProto] | None = None,
    ) -> descriptor_pb2.DescriptorProto:
        message = self.file.message_type.add()
        message.name = name
        for field in fields:
            message.field.add().CopyFrom(field)
        for oneof in oneofs or []:
            message.oneof_decl.add().name = oneof
        for child in nested or []:
            message.nested_type.add().CopyFrom(child)
        return message

    def _scalar_field(
        self, name: str, number: int, spec: TypeSpec, *, repeated: bool
    ) -> descriptor_pb2.FieldDescriptorProto:
        field = descriptor_pb2.FieldDescriptorProto()
        field.name = name
        field.number = number
        field.label = (
            _FIELD.LABEL_REPEATED if repeated else _FIELD.LABEL_OPTIONAL
        )
        field.type = _field_type(spec)
        if repeated and spec.kind in {"bool", "int", "float"}:
            field.options.packed = False
        return field

    def _value_field(
        self,
        name: str,
        number: int,
        spec: TypeSpec,
        *,
        repeated: bool = False,
    ) -> descriptor_pb2.FieldDescriptorProto:
        if spec.kind in {"any", "list", "map"}:
            field = descriptor_pb2.FieldDescriptorProto()
            field.name = name
            field.number = number
            field.label = (
                _FIELD.LABEL_REPEATED if repeated else _FIELD.LABEL_OPTIONAL
            )
            field.type = _FIELD.TYPE_MESSAGE
            field.type_name = f".saber.{self.type_message_name(spec)}"
            return field
        return self._scalar_field(name, number, spec, repeated=repeated)

    def _add_any_types(self) -> None:
        if self._any_types_added:
            return
        self._any_types_added = True
        any_message = self.file.message_type.add()
        any_message.name = "SaberAny"
        any_message.oneof_decl.add().name = "kind"
        fields = [
            ("null_value", 1, _FIELD.TYPE_BOOL, True),
            ("bool_value", 2, _FIELD.TYPE_BOOL, True),
            ("int_value", 3, _FIELD.TYPE_SINT64, True),
            ("float_value", 4, _FIELD.TYPE_DOUBLE, True),
            ("string_value", 5, _FIELD.TYPE_STRING, True),
            ("list_value", 6, _FIELD.TYPE_MESSAGE, True),
            ("map_value", 7, _FIELD.TYPE_MESSAGE, True),
        ]
        for index, (name, number, type_id, _) in enumerate(fields):
            field = any_message.field.add()
            field.name = name
            field.number = number
            field.label = _FIELD.LABEL_OPTIONAL
            field.type = type_id
            field.oneof_index = 0
            if name == "list_value":
                field.type_name = ".saber.SaberAnyList"
            elif name == "map_value":
                field.type_name = ".saber.SaberAnyMap"
            del index

        any_list = self.file.message_type.add()
        any_list.name = "SaberAnyList"
        field = any_list.field.add()
        field.name = "values"
        field.number = 1
        field.label = _FIELD.LABEL_REPEATED
        field.type = _FIELD.TYPE_MESSAGE
        field.type_name = ".saber.SaberAny"

        any_map = self.file.message_type.add()
        any_map.name = "SaberAnyMap"
        field = any_map.field.add()
        field.name = "entries"
        field.number = 1
        field.label = _FIELD.LABEL_REPEATED
        field.type = _FIELD.TYPE_MESSAGE
        field.type_name = ".saber.SaberAnyMapEntry"

        entry = self.file.message_type.add()
        entry.name = "SaberAnyMapEntry"
        key = entry.field.add()
        key.name = "key"
        key.number = 1
        key.label = _FIELD.LABEL_OPTIONAL
        key.type = _FIELD.TYPE_STRING
        value = entry.field.add()
        value.name = "value"
        value.number = 2
        value.label = _FIELD.LABEL_OPTIONAL
        value.type = _FIELD.TYPE_MESSAGE
        value.type_name = ".saber.SaberAny"

    def type_message_name(self, spec: TypeSpec) -> str:
        if spec.kind == "any":
            self._add_any_types()
            return "SaberAny"
        if spec.kind not in {"list", "map"}:
            raise ValueError(f"type {spec.kind!r} is not a message")
        cached = self._helper_names.get(spec)
        if cached is not None:
            return cached
        name = f"SaberType{len(self._helper_names) + 1}"
        self._helper_names[spec] = name
        if spec.kind == "list":
            self.add_message(
                name,
                [self._value_field("values", 1, spec.args[0], repeated=True)],
            )
        else:
            entry_name = f"{name}Entry"
            entry = descriptor_pb2.DescriptorProto(name=entry_name)
            key = entry.field.add()
            key.name = "key"
            key.number = 1
            key.label = _FIELD.LABEL_OPTIONAL
            key.type = _FIELD.TYPE_STRING
            entry.field.add().CopyFrom(
                self._value_field("value", 2, spec.args[0], repeated=False)
            )
            self.add_message(
                name,
                [
                    self._value_field_with_message(
                        "entries", 1, f".saber.{name}.{entry_name}"
                    )
                ],
                nested=[entry],
            )
        return name

    @staticmethod
    def _value_field_with_message(
        name: str, number: int, type_name: str
    ) -> descriptor_pb2.FieldDescriptorProto:
        field = descriptor_pb2.FieldDescriptorProto()
        field.name = name
        field.number = number
        field.label = _FIELD.LABEL_REPEATED
        field.type = _FIELD.TYPE_MESSAGE
        field.type_name = type_name
        return field


@dataclass(frozen=True, slots=True)
class PinSchema:
    name: str
    type: TypeSpec


class NodePayloadSchema:
    """Dynamic protobuf input/output messages for one node contract."""

    def __init__(
        self,
        *,
        input_pins: tuple[PinSchema, ...],
        output_pins: tuple[PinSchema, ...],
    ) -> None:
        for pin in (*input_pins, *output_pins):
            if pin.type.contains_resource:
                raise PayloadError(
                    f"resource type '{format_type(pin.type)}' cannot cross "
                    "script/protobuf boundaries"
                )
        self.input_pins = input_pins
        self.output_pins = output_pins
        builder = _FileBuilder("saber_node_payload.proto")
        # Reserve helper messages before adding the node messages so references
        # can be created in any order.
        for pin in input_pins:
            if pin.type.is_message:
                builder.type_message_name(pin.type)
        for pin in output_pins:
            if pin.type.is_message:
                builder.type_message_name(pin.type)
        builder.add_message(
            "NodeInput",
            [
                builder._value_field(f"pin_{index + 1}", index + 1, pin.type)
                for index, pin in enumerate(input_pins)
            ],
        )
        builder.add_message(
            "NodeOutput",
            [
                builder._value_field(f"pin_{index + 1}", index + 1, pin.type)
                for index, pin in enumerate(output_pins)
            ],
        )
        file_proto = builder.file
        # Helper definitions may have been added after NodeInput/NodeOutput; the
        # descriptor order does not matter for resolution within one file.
        self._pool = descriptor_pool.DescriptorPool()
        self._pool.Add(file_proto)
        self._input_descriptor = self._pool.FindMessageTypeByName(
            "saber.NodeInput"
        )
        self._output_descriptor = self._pool.FindMessageTypeByName(
            "saber.NodeOutput"
        )
        self._input_class = message_factory.GetMessageClass(
            self._input_descriptor
        )
        self._output_class = message_factory.GetMessageClass(
            self._output_descriptor
        )

    def encode_inputs(self, values: tuple[object, ...]) -> bytes:
        if len(values) != len(self.input_pins):
            raise PayloadError(
                f"node expects {len(self.input_pins)} input value(s) but got "
                f"{len(values)}"
            )
        message = self._input_class()
        for index, (pin, value) in enumerate(zip(self.input_pins, values), 1):
            try:
                self._set_singular(
                    message, f"pin_{index}", pin.type, value, f"input '{pin.name}'"
                )
            except PayloadError:
                raise
            except Exception as exc:
                raise PayloadError(
                    f"input '{pin.name}' cannot be encoded as {format_type(pin.type)}: "
                    f"{type(exc).__name__}: {exc}"
                ) from exc
        return message.SerializeToString()

    def decode_outputs(self, data: bytes) -> tuple[object, ...]:
        message = self._output_class()
        try:
            message.ParseFromString(data)
        except Exception as exc:
            raise PayloadError(
                f"cannot decode node output payload: {type(exc).__name__}: {exc}"
            ) from exc
        outputs: list[object] = []
        for index, pin in enumerate(self.output_pins, 1):
            try:
                value = self._get_singular(
                    message, f"pin_{index}", pin.type, f"output '{pin.name}'"
                )
            except PayloadError:
                raise
            except Exception as exc:
                raise PayloadError(
                    f"output '{pin.name}' cannot be decoded as {format_type(pin.type)}: "
                    f"{type(exc).__name__}: {exc}"
                ) from exc
            outputs.append(value)
        return tuple(outputs)

    def decode_inputs(self, data: bytes) -> tuple[object, ...]:
        message = self._input_class()
        try:
            message.ParseFromString(data)
        except Exception as exc:
            raise PayloadError(
                f"cannot decode node input payload: {type(exc).__name__}: {exc}"
            ) from exc
        inputs: list[object] = []
        for index, pin in enumerate(self.input_pins, 1):
            try:
                value = self._get_singular(
                    message, f"pin_{index}", pin.type, f"input '{pin.name}'"
                )
            except PayloadError:
                raise
            except Exception as exc:
                raise PayloadError(
                    f"input '{pin.name}' cannot be decoded as {format_type(pin.type)}: "
                    f"{type(exc).__name__}: {exc}"
                ) from exc
            inputs.append(value)
        return tuple(inputs)

    def encode_outputs(self, values: tuple[object, ...]) -> bytes:
        if len(values) != len(self.output_pins):
            raise PayloadError(
                f"node produces {len(self.output_pins)} output value(s) but got "
                f"{len(values)}"
            )
        message = self._output_class()
        for index, (pin, value) in enumerate(zip(self.output_pins, values), 1):
            try:
                self._set_singular(
                    message, f"pin_{index}", pin.type, value, f"output '{pin.name}'"
                )
            except PayloadError:
                raise
            except Exception as exc:
                raise PayloadError(
                    f"output '{pin.name}' cannot be encoded as {format_type(pin.type)}: "
                    f"{type(exc).__name__}: {exc}"
                ) from exc
        return message.SerializeToString()

    def _set_singular(
        self, message: Any, field_name: str, spec: TypeSpec, value: object, path: str
    ) -> None:
        if spec.kind in {"list", "map", "any"}:
            if spec.kind == "list" and not isinstance(value, (list, tuple)):
                raise PayloadError(
                    f"{path} expects {format_type(spec)}, got {type(value).__name__}"
                )
            if spec.kind == "map" and not isinstance(value, dict):
                raise PayloadError(
                    f"{path} expects {format_type(spec)}, got {type(value).__name__}"
                )
            submessage = getattr(message, field_name)
            self._fill_message(submessage, spec, value, path)
            submessage.SetInParent()
            return
        setattr(message, field_name, self._convert_scalar(spec, value, path))

    def _fill_message(
        self, message: Any, spec: TypeSpec, value: object, path: str
    ) -> None:
        if spec.kind == "any":
            self._fill_any(message, value, path)
            return
        if spec.kind == "list":
            item_spec = spec.args[0]
            for item in value:  # type: ignore[union-attr]
                if item_spec.is_message:
                    child = message.values.add()
                    self._fill_message(child, item_spec, item, path)
                else:
                    message.values.append(
                        self._convert_scalar(item_spec, item, path)
                    )
            return
        if spec.kind == "map":
            value_spec = spec.args[0]
            keys = list(value)  # type: ignore[arg-type]
            for key in keys:
                if not isinstance(key, str):
                    raise PayloadError(
                        f"{path} map keys must be string, got {type(key).__name__}"
                    )
            for key in sorted(keys):
                item = value[key]  # type: ignore[index]
                entry = message.entries.add()
                entry.key = key
                if value_spec.is_message:
                    self._fill_message(entry.value, value_spec, item, path)
                else:
                    setattr(
                        entry,
                        "value",
                        self._convert_scalar(value_spec, item, path),
                    )
            return
        raise PayloadError(f"{path}: unsupported message type {spec.kind}")

    def _fill_any(self, message: Any, value: object, path: str) -> None:
        if value is None:
            message.null_value = True
        elif isinstance(value, bool):
            message.bool_value = value
        elif isinstance(value, int):
            if not _INT64_MIN <= value <= _INT64_MAX:
                raise PayloadError(
                    f"{path}: integer {value} is outside the signed 64-bit range"
                )
            message.int_value = value
        elif isinstance(value, float):
            if not math.isfinite(value):
                raise PayloadError(
                    f"{path}: non-finite float {value!r} is not JSON-compatible"
                )
            message.float_value = value
        elif isinstance(value, str):
            message.string_value = value
        elif isinstance(value, (list, tuple)):
            message.list_value.SetInParent()
            for item in value:
                self._fill_any(message.list_value.values.add(), item, path)
        elif isinstance(value, dict):
            message.map_value.SetInParent()
            for key in value:
                if not isinstance(key, str):
                    raise PayloadError(
                        f"{path}: any-map keys must be strings, got "
                        f"{type(key).__name__}"
                    )
            for key in sorted(value):
                entry = message.map_value.entries.add()
                entry.key = key
                self._fill_any(entry.value, value[key], path)
        else:
            raise PayloadError(
                f"{path}: value of type {type(value).__name__} is not "
                "JSON-compatible for type 'any'"
            )

    @staticmethod
    def _convert_scalar(spec: TypeSpec, value: object, path: str) -> object:
        if spec.kind == "bool":
            if not isinstance(value, bool):
                raise PayloadError(
                    f"{path} expects bool, got {type(value).__name__}"
                )
            return value
        if spec.kind == "int":
            if isinstance(value, bool) or not isinstance(value, int):
                raise PayloadError(
                    f"{path} expects int, got {type(value).__name__}"
                )
            if not _INT64_MIN <= value <= _INT64_MAX:
                raise PayloadError(
                    f"{path}: integer {value} is outside the signed 64-bit range"
                )
            return value
        if spec.kind == "float":
            if isinstance(value, bool) or not isinstance(value, (int, float)):
                raise PayloadError(
                    f"{path} expects float, got {type(value).__name__}"
                )
            return float(value)
        if spec.kind == "string":
            if not isinstance(value, str):
                raise PayloadError(
                    f"{path} expects string, got {type(value).__name__}"
                )
            return value
        if spec.kind == "bytes":
            if isinstance(value, bytearray):
                return bytes(value)
            if not isinstance(value, (bytes, bytearray)):
                raise PayloadError(
                    f"{path} expects bytes, got {type(value).__name__}"
                )
            return bytes(value)
        raise PayloadError(f"{path}: unsupported scalar type {spec.kind}")

    def _get_singular(
        self, message: Any, field_name: str, spec: TypeSpec, path: str
    ) -> object:
        if spec.kind in {"list", "map", "any"}:
            if not message.HasField(field_name):
                if spec.kind == "list":
                    return []
                if spec.kind == "map":
                    return {}
                raise PayloadError(f"{path}: missing value for type 'any'")
            return self._read_message(getattr(message, field_name), spec, path)
        return self._read_scalar(spec, getattr(message, field_name), path)

    def _read_message(
        self, message: Any, spec: TypeSpec, path: str
    ) -> object:
        if spec.kind == "any":
            return self._read_any(message, path)
        if spec.kind == "list":
            item_spec = spec.args[0]
            result = []
            for item in message.values:
                if item_spec.is_message:
                    result.append(self._read_message(item, item_spec, path))
                else:
                    result.append(self._read_scalar(item_spec, item, path))
            return result
        if spec.kind == "map":
            value_spec = spec.args[0]
            result = {}
            for entry in message.entries:
                if value_spec.is_message:
                    result[entry.key] = self._read_message(
                        entry.value, value_spec, path
                    )
                else:
                    result[entry.key] = self._read_scalar(
                        value_spec, entry.value, path
                    )
            return result
        raise PayloadError(f"{path}: unsupported message type {spec.kind}")

    def _read_any(self, message: Any, path: str) -> object:
        kind = message.WhichOneof("kind")
        if kind is None:
            raise PayloadError(f"{path}: empty 'any' value")
        if kind == "null_value":
            return None
        if kind == "bool_value":
            return bool(message.bool_value)
        if kind == "int_value":
            return int(message.int_value)
        if kind == "float_value":
            return float(message.float_value)
        if kind == "string_value":
            return str(message.string_value)
        if kind == "list_value":
            return [
                self._read_any(item, path)
                for item in message.list_value.values
            ]
        if kind == "map_value":
            result = {}
            for entry in message.map_value.entries:
                result[entry.key] = self._read_any(entry.value, path)
            return result
        raise PayloadError(f"{path}: unknown 'any' value kind")

    @staticmethod
    def _read_scalar(spec: TypeSpec, value: object, path: str) -> object:
        if spec.kind == "bool":
            if not isinstance(value, bool):
                raise PayloadError(
                    f"{path}: decoded invalid bool {value!r}"
                )
            return value
        if spec.kind == "int":
            if isinstance(value, bool) or not isinstance(value, int):
                raise PayloadError(
                    f"{path}: decoded invalid int {value!r}"
                )
            return value
        if spec.kind == "float":
            return float(value)
        if spec.kind == "string":
            if not isinstance(value, str):
                raise PayloadError(
                    f"{path}: decoded invalid string {value!r}"
                )
            return value
        if spec.kind == "bytes":
            return bytes(value)
        raise PayloadError(f"{path}: unsupported scalar type {spec.kind}")


def build_node_schema(
    input_pins: tuple[tuple[str, str], ...],
    output_pins: tuple[tuple[str, str], ...],
) -> NodePayloadSchema:
    """Build a payload schema from catalog ``(name, type)`` pin pairs."""
    inputs = tuple(
        PinSchema(name=name, type=parse_type(type_name))
        for name, type_name in input_pins
    )
    outputs = tuple(
        PinSchema(name=name, type=parse_type(type_name))
        for name, type_name in output_pins
    )
    return NodePayloadSchema(input_pins=inputs, output_pins=outputs)


def _build_protocol_classes() -> tuple[type, type]:
    file_proto = descriptor_pb2.FileDescriptorProto(
        name="saber_worker_protocol.proto",
        package="saber.worker",
        syntax="proto3",
    )

    request = file_proto.message_type.add()
    request.name = "WorkerRequest"
    field = request.field.add()
    field.name = "node_name"
    field.number = 1
    field.label = _FIELD.LABEL_OPTIONAL
    field.type = _FIELD.TYPE_STRING
    field = request.field.add()
    field.name = "inputs"
    field.number = 2
    field.label = _FIELD.LABEL_OPTIONAL
    field.type = _FIELD.TYPE_BYTES

    response = file_proto.message_type.add()
    response.name = "WorkerResponse"
    field = response.field.add()
    field.name = "status"
    field.number = 1
    field.label = _FIELD.LABEL_OPTIONAL
    field.type = _FIELD.TYPE_INT32
    field = response.field.add()
    field.name = "outputs"
    field.number = 2
    field.label = _FIELD.LABEL_OPTIONAL
    field.type = _FIELD.TYPE_BYTES
    for name, number in (
        ("error_type", 3),
        ("error_message", 4),
        ("error_stack", 5),
    ):
        field = response.field.add()
        field.name = name
        field.number = number
        field.label = _FIELD.LABEL_OPTIONAL
        field.type = _FIELD.TYPE_STRING

    pool = descriptor_pool.DescriptorPool()
    pool.Add(file_proto)
    return (
        message_factory.GetMessageClass(
            pool.FindMessageTypeByName("saber.worker.WorkerRequest")
        ),
        message_factory.GetMessageClass(
            pool.FindMessageTypeByName("saber.worker.WorkerResponse")
        ),
    )


WorkerRequest, WorkerResponse = _build_protocol_classes()


def encode_worker_request(node_name: str, inputs: bytes) -> bytes:
    request = WorkerRequest()
    request.node_name = node_name
    request.inputs = inputs
    return request.SerializeToString()


def decode_worker_response(data: bytes) -> WorkerResponse:
    response = WorkerResponse()
    response.ParseFromString(data)
    return response
