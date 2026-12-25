"""Single source of truth for canonical Saber values and coercion.

Canonical values are language-independent data values that can cross node
boundaries or be stored as defaults/variable initializers:

    bool, int (signed 64-bit), finite float, string, bytes,
    list<T>, map<string, T>

``any`` carries a JSON-compatible tree (``None``, bool, int64, finite float,
string, list, string-keyed map).  Resource types (``queue``, ``callable``,
``job``) are opaque runtime handles and are never canonical data.

``source="python"`` accepts native Python runtime values; ``source="json"``
accepts decoded JSON values and supports the documented JSON encoding for
``bytes`` (UTF-8 string or array of 0..255 integers).
"""

from __future__ import annotations

import copy
import math
from typing import TYPE_CHECKING, Any

if TYPE_CHECKING:
    from .types import TypeSpec

INT64_MIN = -(2**63)
INT64_MAX = 2**63 - 1


class CanonicalError(ValueError):
    """Raised when a value does not satisfy a canonical Saber type."""

    def __init__(self, message: str, exception_type: str = "TypeError") -> None:
        super().__init__(message)
        self.exception_type = exception_type


def _parse(spec_or_text: "TypeSpec | str") -> "TypeSpec":
    from .types import parse_type

    if isinstance(spec_or_text, str):
        return parse_type(spec_or_text)
    return spec_or_text


def _type_name(spec: "TypeSpec") -> str:
    from .types import format_type

    return format_type(spec)


def _check_resource(spec: "TypeSpec", path: str) -> None:
    if spec.is_resource or spec.contains_resource:
        raise CanonicalError(
            f"{path}: resource type '{_type_name(spec)}' is not a canonical data value"
        )


def _coerce(
    value: object,
    spec: "TypeSpec",
    *,
    source: str,
    path: str,
) -> object:
    if spec.kind == "bool":
        if not isinstance(value, bool):
            raise CanonicalError(
                f"{path} expects bool, got {type(value).__name__}"
            )
        return value
    if spec.kind == "int":
        if isinstance(value, bool) or not isinstance(value, int):
            raise CanonicalError(
                f"{path} expects int, got {type(value).__name__}"
            )
        if not INT64_MIN <= value <= INT64_MAX:
            raise CanonicalError(
                f"{path}: integer {value} is outside the signed 64-bit range"
            )
        return value
    if spec.kind == "float":
        if isinstance(value, bool) or not isinstance(value, (int, float)):
            raise CanonicalError(
                f"{path} expects float, got {type(value).__name__}"
            )
        result = float(value)
        if not math.isfinite(result):
            raise CanonicalError(
                f"{path}: non-finite float {value!r} is not canonical"
            )
        return result
    if spec.kind == "string":
        if not isinstance(value, str):
            raise CanonicalError(
                f"{path} expects string, got {type(value).__name__}"
            )
        return value
    if spec.kind == "bytes":
        if isinstance(value, (bytes, bytearray)):
            return bytes(value)
        if source == "json" and isinstance(value, str):
            return value.encode("utf-8")
        if source == "json" and isinstance(value, (list, tuple)):
            if not all(
                isinstance(item, int)
                and not isinstance(item, bool)
                and 0 <= item <= 255
                for item in value
            ):
                raise CanonicalError(
                    f"{path} expects bytes as a UTF-8 string or a list of "
                    "integers 0..255"
                )
            return bytes(value)
        raise CanonicalError(
            f"{path} expects bytes, got {type(value).__name__}"
        )
    if spec.kind == "list":
        if not isinstance(value, (list, tuple)):
            raise CanonicalError(
                f"{path} expects {_type_name(spec)}, got {type(value).__name__}"
            )
        item_spec = spec.args[0]
        return [
            _coerce(
                item,
                item_spec,
                source=source,
                path=f"{path}[{index}]",
            )
            for index, item in enumerate(value)
        ]
    if spec.kind == "map":
        if not isinstance(value, dict):
            raise CanonicalError(
                f"{path} expects {_type_name(spec)}, got {type(value).__name__}"
            )
        value_spec = spec.args[0]
        result: dict[str, object] = {}
        for key, item in value.items():
            if not isinstance(key, str):
                raise CanonicalError(
                    f"{path} map keys must be string, got {type(key).__name__}"
                )
            result[key] = _coerce(
                item,
                value_spec,
                source=source,
                path=f"{path}[{key!r}]",
            )
        return result
    if spec.kind == "any":
        return _coerce_any(value, source=source, path=path)
    if spec.is_resource or spec.contains_resource:
        _check_resource(spec, path)
    raise CanonicalError(f"{path}: unsupported canonical type {spec.kind!r}")


def _coerce_any(value: object, *, source: str, path: str) -> object:
    if value is None:
        return None
    if isinstance(value, bool):
        return value
    if isinstance(value, int):
        if not INT64_MIN <= value <= INT64_MAX:
            raise CanonicalError(
                f"{path}: integer {value} is outside the signed 64-bit range"
            )
        return value
    if isinstance(value, float):
        if not math.isfinite(value):
            raise CanonicalError(
                f"{path}: non-finite float {value!r} is not JSON-compatible"
            )
        return value
    if isinstance(value, str):
        return value
    if isinstance(value, (list, tuple)):
        return [
            _coerce_any(item, source=source, path=path)
            for item in value
        ]
    if isinstance(value, dict):
        for key in value:
            if not isinstance(key, str):
                raise CanonicalError(
                    f"{path}: any-map keys must be strings, got "
                    f"{type(key).__name__}"
                )
        return {
            key: _coerce_any(item, source=source, path=path)
            for key, item in value.items()
        }
    raise CanonicalError(
        f"{path}: value of type {type(value).__name__} is not "
        "JSON-compatible for type 'any'"
    )


def coerce_canonical_value(
    value: object,
    spec_or_text: "TypeSpec | str",
    *,
    source: str = "python",
    path: str = "value",
) -> object:
    """Validate and return a fresh canonical value.

    Accepts a parsed ``TypeSpec`` or a canonical type string.
    """
    if source not in {"python", "json"}:
        raise ValueError(f"unknown canonical value source {source!r}")
    spec = _parse(spec_or_text)
    _check_resource(spec, path)
    return _coerce(value, spec, source=source, path=path)


def copy_canonical_value(value: object) -> object:
    """Return a fresh snapshot of an already-canonical value."""
    return copy.deepcopy(value)
