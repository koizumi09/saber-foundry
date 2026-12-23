"""Typed parsing of Excalidraw JSON scenes."""

from __future__ import annotations

import json
import math
from dataclasses import dataclass
from pathlib import Path
from typing import Any

from .geometry import Point, Rect

_SUPPORTED_SHAPES = frozenset({"rectangle", "diamond", "ellipse"})


class SceneError(Exception):
    """Raised when a file or element does not have valid Excalidraw structure."""


@dataclass(frozen=True, slots=True)
class BoundElement:
    type: str
    id: str


@dataclass(frozen=True, slots=True)
class ShapeElement:
    id: str
    type: str
    rect: Rect
    angle: float
    bound_elements: tuple[BoundElement, ...]


@dataclass(frozen=True, slots=True)
class ArrowElement:
    id: str
    start: Point
    end: Point
    start_binding_id: str | None
    end_binding_id: str | None
    angle: float


@dataclass(frozen=True, slots=True)
class TextElement:
    id: str
    rect: Rect
    text: str
    container_id: str | None
    angle: float


SceneElement = ShapeElement | ArrowElement | TextElement


@dataclass(frozen=True, slots=True)
class Scene:
    elements: tuple[SceneElement, ...]


def _number(
    raw: dict[str, Any],
    key: str,
    context: str,
    *,
    default: float | None = None,
    positive: bool = False,
    nonnegative: bool = False,
) -> float:
    if key not in raw:
        if default is not None:
            return default
        raise SceneError(f"{context}.{key} is required")
    value = raw[key]
    if isinstance(value, bool) or not isinstance(value, (int, float)):
        raise SceneError(f"{context}.{key} must be a number")
    number = float(value)
    if not math.isfinite(number):
        raise SceneError(f"{context}.{key} must be finite")
    if positive and number <= 0:
        raise SceneError(f"{context}.{key} must be positive")
    if nonnegative and number < 0:
        raise SceneError(f"{context}.{key} must be non-negative")
    return number


def _string(raw: dict[str, Any], key: str, context: str) -> str:
    value = raw.get(key)
    if not isinstance(value, str) or not value:
        raise SceneError(f"{context}.{key} must be a non-empty string")
    return value


def _optional_string(raw: dict[str, Any], key: str, context: str) -> str | None:
    if key not in raw or raw[key] is None:
        return None
    value = raw[key]
    if not isinstance(value, str) or not value:
        raise SceneError(f"{context}.{key} must be a non-empty string or null")
    return value


def _parse_bound_elements(raw: dict[str, Any], context: str) -> tuple[BoundElement, ...]:
    value = raw.get("boundElements")
    if value is None:
        return ()
    if not isinstance(value, list):
        raise SceneError(f"{context}.boundElements must be an array or null")
    result: list[BoundElement] = []
    for index, item in enumerate(value):
        item_context = f"{context}.boundElements[{index}]"
        if not isinstance(item, dict):
            raise SceneError(f"{item_context} must be an object")
        element_type = item.get("type")
        element_id = item.get("id")
        if not isinstance(element_type, str) or not element_type:
            raise SceneError(f"{item_context}.type must be a non-empty string")
        if not isinstance(element_id, str) or not element_id:
            raise SceneError(f"{item_context}.id must be a non-empty string")
        result.append(BoundElement(type=element_type, id=element_id))
    return tuple(result)


def _parse_binding(raw: dict[str, Any], key: str, context: str) -> str | None:
    value = raw.get(key)
    if value is None:
        return None
    if not isinstance(value, dict):
        raise SceneError(f"{context}.{key} must be an object or null")
    element_id = value.get("elementId")
    if not isinstance(element_id, str) or not element_id:
        raise SceneError(f"{context}.{key}.elementId must be a non-empty string")
    return element_id


def _parse_shape(raw: dict[str, Any], element_id: str, element_type: str, context: str) -> ShapeElement:
    rect = Rect(
        x=_number(raw, "x", context),
        y=_number(raw, "y", context),
        width=_number(raw, "width", context, positive=True),
        height=_number(raw, "height", context, positive=True),
    )
    return ShapeElement(
        id=element_id,
        type=element_type,
        rect=rect,
        angle=_number(raw, "angle", context, default=0.0),
        bound_elements=_parse_bound_elements(raw, context),
    )


def _parse_arrow(raw: dict[str, Any], element_id: str, context: str) -> ArrowElement:
    x = _number(raw, "x", context)
    y = _number(raw, "y", context)
    raw_points = raw.get("points")
    if not isinstance(raw_points, list) or len(raw_points) < 2:
        raise SceneError(f"{context}.points must be an array with at least two points")
    points: list[tuple[float, float]] = []
    for index, raw_point in enumerate(raw_points):
        point_context = f"{context}.points[{index}]"
        if not isinstance(raw_point, (list, tuple)) or len(raw_point) != 2:
            raise SceneError(f"{point_context} must be a pair of numbers")
        px, py = raw_point
        if (
            isinstance(px, bool)
            or isinstance(py, bool)
            or not isinstance(px, (int, float))
            or not isinstance(py, (int, float))
            or not math.isfinite(float(px))
            or not math.isfinite(float(py))
        ):
            raise SceneError(f"{point_context} must be a pair of finite numbers")
        points.append((float(px), float(py)))
    return ArrowElement(
        id=element_id,
        start=Point(x + points[0][0], y + points[0][1]),
        end=Point(x + points[-1][0], y + points[-1][1]),
        start_binding_id=_parse_binding(raw, "startBinding", context),
        end_binding_id=_parse_binding(raw, "endBinding", context),
        angle=_number(raw, "angle", context, default=0.0),
    )


def _parse_text(raw: dict[str, Any], element_id: str, context: str) -> TextElement:
    text = raw.get("text")
    if not isinstance(text, str):
        raise SceneError(f"{context}.text must be a string")
    return TextElement(
        id=element_id,
        rect=Rect(
            x=_number(raw, "x", context),
            y=_number(raw, "y", context),
            width=_number(raw, "width", context, nonnegative=True),
            height=_number(raw, "height", context, nonnegative=True),
        ),
        text=text,
        container_id=_optional_string(raw, "containerId", context),
        angle=_number(raw, "angle", context, default=0.0),
    )


def parse_scene(data: Any) -> Scene:
    """Parse an Excalidraw JSON object into a typed scene."""
    if not isinstance(data, dict):
        raise SceneError("scene must be a JSON object")
    if data.get("type") != "excalidraw":
        raise SceneError("scene.type must be 'excalidraw'")
    raw_elements = data.get("elements")
    if not isinstance(raw_elements, list):
        raise SceneError("scene.elements must be an array")

    elements: list[SceneElement] = []
    seen_ids: set[str] = set()

    for index, raw in enumerate(raw_elements):
        context = f"elements[{index}]"
        if not isinstance(raw, dict):
            raise SceneError(f"{context} must be an object")

        element_id = raw.get("id")
        if not isinstance(element_id, str) or not element_id:
            raise SceneError(f"{context}.id must be a non-empty string")
        element_type = raw.get("type")
        if not isinstance(element_type, str) or not element_type:
            raise SceneError(f"{context}.type must be a non-empty string")
        context = f"element '{element_id}'"

        is_deleted = raw.get("isDeleted", False)
        if not isinstance(is_deleted, bool):
            raise SceneError(f"{context}.isDeleted must be a boolean")
        if is_deleted:
            continue

        if element_id in seen_ids:
            raise SceneError(f"duplicate element id '{element_id}'")
        seen_ids.add(element_id)

        if element_type in _SUPPORTED_SHAPES:
            elements.append(_parse_shape(raw, element_id, element_type, context))
        elif element_type == "arrow":
            elements.append(_parse_arrow(raw, element_id, context))
        elif element_type == "text":
            elements.append(_parse_text(raw, element_id, context))
        # Other Excalidraw elements are outside the current Saber subset.

    return Scene(elements=tuple(elements))


def load_scene(path: Path) -> Scene:
    """Read and parse an ``.excalidraw`` JSON file."""
    path = Path(path)
    try:
        raw = path.read_text(encoding="utf-8")
    except OSError as exc:
        raise SceneError(f"{path}: cannot read scene: {exc.strerror or exc}") from exc
    try:
        data = json.loads(raw)
    except json.JSONDecodeError as exc:
        raise SceneError(
            f"{path}: invalid JSON at line {exc.lineno}, column {exc.colno}: {exc.msg}"
        ) from exc
    try:
        return parse_scene(data)
    except SceneError as exc:
        raise SceneError(f"{path}: {exc}") from exc
