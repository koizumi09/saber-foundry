"""Spatial extraction: Excalidraw scene -> typed graph with diagnostics."""

from __future__ import annotations

from dataclasses import dataclass, field
from enum import StrEnum

from .diagnostics import Diagnostic
from .geometry import Point, Rect
from .scene import ArrowElement, Scene, SceneElement, ShapeElement, TextElement

_AXIS_TOLERANCE = 1.0
_EPSILON = 1e-9
CONFIG_TEXT_PREFIX = "@saber-config:"


class PinKind(StrEnum):
    EXEC = "exec"
    DATA = "data"


class PinSide(StrEnum):
    INPUT = "input"
    OUTPUT = "output"


class Direction(StrEnum):
    LEFT_TO_RIGHT = "left-to-right"
    RIGHT_TO_LEFT = "right-to-left"
    TOP_TO_BOTTOM = "top-to-bottom"
    BOTTOM_TO_TOP = "bottom-to-top"

    @property
    def vector(self) -> tuple[float, float]:
        return _DIRECTION_VECTORS[self]


_DIRECTION_VECTORS: dict[Direction, tuple[float, float]] = {
    Direction.LEFT_TO_RIGHT: (1.0, 0.0),
    Direction.RIGHT_TO_LEFT: (-1.0, 0.0),
    Direction.TOP_TO_BOTTOM: (0.0, 1.0),
    Direction.BOTTOM_TO_TOP: (0.0, -1.0),
}


@dataclass(frozen=True, slots=True)
class GraphPin:
    id: str
    node_id: str
    kind: PinKind
    side: PinSide
    center: Point
    label: str | None = None
    label_id: str | None = None


@dataclass(frozen=True, slots=True)
class GraphNode:
    id: str
    title: str
    rect: Rect
    direction: Direction
    direction_arrow_id: str
    pins: tuple[GraphPin, ...]
    config: str | None = None


@dataclass(frozen=True, slots=True)
class GraphWire:
    id: str
    source_pin_id: str
    target_pin_id: str


@dataclass(frozen=True, slots=True)
class SpatialGraph:
    nodes: tuple[GraphNode, ...]
    wires: tuple[GraphWire, ...]


@dataclass(frozen=True, slots=True)
class GraphExtraction:
    graph: SpatialGraph | None
    diagnostics: tuple[Diagnostic, ...]

    @property
    def ok(self) -> bool:
        return self.graph is not None


@dataclass
class _NodeDraft:
    id: str
    title: str | None
    rect: Rect
    config: str | None = None
    direction: Direction | None = None
    direction_arrow_id: str | None = None
    pins: list[_PinDraft] = field(default_factory=list)


@dataclass
class _PinDraft:
    id: str
    node_id: str
    kind: PinKind
    side: PinSide
    center: Point
    label: str | None = None
    label_id: str | None = None


def _diag(
    diagnostics: list[Diagnostic], code: str, message: str, element_id: str | None = None
) -> None:
    diagnostics.append(Diagnostic(code=code, message=message, element_id=element_id))


def _warn(
    diagnostics: list[Diagnostic], code: str, message: str, element_id: str | None = None
) -> None:
    diagnostics.append(
        Diagnostic(
            code=code,
            message=message,
            element_id=element_id,
            severity="warning",
        )
    )


def _is_rotated(angle: float) -> bool:
    return abs(angle) > _EPSILON


def _classify_direction(start: Point, end: Point) -> Direction | None:
    dx = end.x - start.x
    dy = end.y - start.y
    if abs(dy) <= _AXIS_TOLERANCE and abs(dx) > _AXIS_TOLERANCE:
        return Direction.LEFT_TO_RIGHT if dx > 0 else Direction.RIGHT_TO_LEFT
    if abs(dx) <= _AXIS_TOLERANCE and abs(dy) > _AXIS_TOLERANCE:
        return Direction.TOP_TO_BOTTOM if dy > 0 else Direction.BOTTOM_TO_TOP
    return None


def _resolve_node_title(
    rect: ShapeElement,
    by_id: dict[str, SceneElement],
    diagnostics: list[Diagnostic],
) -> tuple[str | None, str | None]:
    text_ids: list[str] = []
    config_ids: list[str] = []
    for bound in rect.bound_elements:
        if bound.type != "text":
            continue
        element = by_id.get(bound.id)
        if isinstance(element, TextElement) and element.text.strip().startswith(CONFIG_TEXT_PREFIX):
            if bound.id not in config_ids:
                config_ids.append(bound.id)
        elif bound.id not in text_ids:
            text_ids.append(bound.id)

    config: str | None = None
    if len(config_ids) > 1:
        _diag(
            diagnostics,
            "node-config-multiple",
            f"node rectangle '{rect.id}' has multiple Saber config text elements: {', '.join(config_ids)}",
            rect.id,
        )
    elif config_ids:
        config_element = by_id.get(config_ids[0])
        if isinstance(config_element, TextElement):
            if config_element.container_id != rect.id:
                _diag(
                    diagnostics,
                    "node-config-binding-mismatch",
                    f"config text '{config_ids[0]}' belongs to node '{rect.id}' but its containerId is {config_element.container_id!r}",
                    config_ids[0],
                )
            elif _is_rotated(config_element.angle):
                _diag(
                    diagnostics,
                    "rotated-element",
                    f"config text '{config_ids[0]}' is rotated; rotation is not supported",
                    config_ids[0],
                )
            else:
                config = config_element.text.strip()[len(CONFIG_TEXT_PREFIX):].strip()

    if not text_ids:
        _diag(
            diagnostics,
            "node-title-missing",
            f"node rectangle '{rect.id}' has no bound title text",
            rect.id,
        )
        return None, config
    if len(text_ids) > 1:
        _diag(
            diagnostics,
            "node-title-multiple",
            f"node rectangle '{rect.id}' has multiple bound title text elements: {', '.join(text_ids)}",
            rect.id,
        )
        return None, config

    title_id = text_ids[0]
    title_element = by_id.get(title_id)
    if not isinstance(title_element, TextElement):
        _diag(
            diagnostics,
            "node-title-unresolved",
            f"node rectangle '{rect.id}' is bound to missing text element '{title_id}'",
            rect.id,
        )
        return None, config
    if title_element.container_id != rect.id:
        _diag(
            diagnostics,
            "node-title-binding-mismatch",
            f"title text '{title_id}' belongs to node '{rect.id}' but its containerId is {title_element.container_id!r}",
            title_id,
        )
        return None, config
    if _is_rotated(title_element.angle):
        _diag(
            diagnostics,
            "rotated-element",
            f"title text '{title_id}' is rotated; rotation is not supported",
            title_id,
        )
        return None, config

    title = title_element.text.strip()
    if not title:
        _diag(
            diagnostics,
            "node-title-empty",
            f"title text '{title_id}' is empty",
            title_id,
        )
        return None, config
    return title, config

def _non_pin_description(element_id: str, by_id: dict[str, SceneElement]) -> str:
    element = by_id.get(element_id)
    if element is None:
        return f"missing element '{element_id}'"
    if isinstance(element, ShapeElement):
        return f"element '{element_id}' is a {element.type}, not a pin"
    if isinstance(element, ArrowElement):
        return f"element '{element_id}' is an arrow, not a pin"
    return f"element '{element_id}' is text, not a pin"


def _is_comment_area(shape: ShapeElement, by_id: dict[str, SceneElement]) -> bool:
    """Rectangles titled with a leading '#' are visual comment areas, not nodes."""
    for bound in shape.bound_elements:
        if bound.type != "text":
            continue
        element = by_id.get(bound.id)
        if (
            isinstance(element, TextElement)
            and element.container_id == shape.id
            and element.text.strip().startswith("#")
        ):
            return True
    return False


def extract_graph(scene: Scene) -> GraphExtraction:
    """Extract nodes, pins, labels and wires from a parsed Excalidraw scene."""
    by_id: dict[str, SceneElement] = {element.id: element for element in scene.elements}
    shapes = [element for element in scene.elements if isinstance(element, ShapeElement)]
    arrows = [element for element in scene.elements if isinstance(element, ArrowElement)]
    texts = [element for element in scene.elements if isinstance(element, TextElement)]

    diagnostics: list[Diagnostic] = []

    # 1. Node rectangles and their bound titles.
    nodes: dict[str, _NodeDraft] = {}
    for shape in shapes:
        if shape.type != "rectangle":
            continue
        if _is_comment_area(shape, by_id):
            continue
        if _is_rotated(shape.angle):
            _diag(
                diagnostics,
                "rotated-element",
                f"rectangle '{shape.id}' is rotated; rotation is not supported",
                shape.id,
            )
            continue
        title, config = _resolve_node_title(shape, by_id, diagnostics)
        nodes[shape.id] = _NodeDraft(
            id=shape.id,
            title=title,
            config=config,
            rect=shape.rect,
        )

    # 2. Direction arrows (unbound arrows fully inside exactly one node).
    direction_candidates: dict[str, list[ArrowElement]] = {node_id: [] for node_id in nodes}
    wire_arrows: list[ArrowElement] = []
    for arrow in arrows:
        if _is_rotated(arrow.angle):
            _diag(
                diagnostics,
                "rotated-element",
                f"arrow '{arrow.id}' is rotated; rotation is not supported",
                arrow.id,
            )
            continue
        if arrow.start_binding_id is not None or arrow.end_binding_id is not None:
            wire_arrows.append(arrow)
            continue
        owner_ids = [
            node_id
            for node_id, node in nodes.items()
            if node.rect.contains(arrow.start) and node.rect.contains(arrow.end)
        ]
        if not owner_ids:
            _warn(
                diagnostics,
                "dangling-wire",
                f"unbound arrow '{arrow.id}' is not inside any node and was ignored",
                arrow.id,
            )
        elif len(owner_ids) > 1:
            _diag(
                diagnostics,
                "arrow-ambiguous-owner",
                f"unbound arrow '{arrow.id}' is inside multiple nodes: {', '.join(owner_ids)}",
                arrow.id,
            )
        else:
            direction_candidates[owner_ids[0]].append(arrow)

    for node in nodes.values():
        candidates = direction_candidates[node.id]
        if not candidates:
            _diag(
                diagnostics,
                "node-missing-direction",
                f"node '{node.id}' has no direction arrow",
                node.id,
            )
            continue
        if len(candidates) > 1:
            _diag(
                diagnostics,
                "node-multiple-direction-arrows",
                f"node '{node.id}' has multiple direction arrows: {', '.join(a.id for a in candidates)}",
                node.id,
            )
        for arrow in candidates:
            direction = _classify_direction(arrow.start, arrow.end)
            if direction is None:
                _diag(
                    diagnostics,
                    "direction-not-cardinal",
                    f"direction arrow '{arrow.id}' must be horizontal or vertical with non-zero length",
                    arrow.id,
                )
                continue
            if node.direction is None:
                node.direction = direction
                node.direction_arrow_id = arrow.id

    # 3. Pins: ownership by center containment; kind by shape; side by direction.
    pin_drafts: dict[str, _PinDraft] = {}
    for shape in shapes:
        if shape.type not in ("diamond", "ellipse"):
            continue
        if _is_rotated(shape.angle):
            _diag(
                diagnostics,
                "rotated-element",
                f"pin shape '{shape.id}' is rotated; rotation is not supported",
                shape.id,
            )
            continue

        center = shape.rect.center
        owner_ids = [
            node_id for node_id, node in nodes.items() if node.rect.contains(center)
        ]
        if not owner_ids:
            _diag(
                diagnostics,
                "pin-outside-node",
                f"pin '{shape.id}' center is not inside any node rectangle",
                shape.id,
            )
            continue
        if len(owner_ids) > 1:
            _diag(
                diagnostics,
                "pin-ambiguous-owner",
                f"pin '{shape.id}' center is inside multiple nodes: {', '.join(owner_ids)}",
                shape.id,
            )
            continue

        node = nodes[owner_ids[0]]
        if not node.rect.contains_rect(shape.rect):
            _diag(
                diagnostics,
                "pin-not-contained",
                f"pin shape '{shape.id}' extends outside node rectangle '{node.id}'",
                shape.id,
            )
        kind = PinKind.EXEC if shape.type == "diamond" else PinKind.DATA
        if node.direction is None:
            # A direction diagnostic was already emitted for this node.
            continue

        vx, vy = node.direction.vector
        center_node = node.rect.center
        projection = (center.x - center_node.x) * vx + (center.y - center_node.y) * vy
        if abs(projection) <= _EPSILON:
            _diag(
                diagnostics,
                "pin-on-centerline",
                f"pin '{shape.id}' lies on the centerline of node '{node.id}' and has no input/output side",
                shape.id,
            )
            continue
        side = PinSide.INPUT if projection < 0 else PinSide.OUTPUT
        pin = _PinDraft(
            id=shape.id,
            node_id=node.id,
            kind=kind,
            side=side,
            center=center,
        )
        pin_drafts[pin.id] = pin
        node.pins.append(pin)

    # 4. Labels: unbound, non-comment text inside exactly one node.
    labels_by_node: dict[str, list[TextElement]] = {node_id: [] for node_id in nodes}
    for text in texts:
        if text.container_id is not None:
            continue
        if _is_rotated(text.angle):
            _diag(
                diagnostics,
                "rotated-element",
                f"text element '{text.id}' is rotated; rotation is not supported",
                text.id,
            )
            continue
        stripped = text.text.strip()
        if not stripped or stripped.startswith("#"):
            continue
        owner_ids = [
            node_id for node_id, node in nodes.items() if node.rect.contains(text.rect.center)
        ]
        if not owner_ids:
            continue
        if len(owner_ids) > 1:
            _diag(
                diagnostics,
                "label-ambiguous-owner",
                f"label '{text.id}' is inside multiple nodes: {', '.join(owner_ids)}",
                text.id,
            )
            continue
        labels_by_node[owner_ids[0]].append(text)

    # Attach the nearest label to each labelable pin.
    label_assignments: dict[str, list[_PinDraft]] = {}
    for node in nodes.values():
        exec_in_count = sum(
            1 for pin in node.pins if pin.kind is PinKind.EXEC and pin.side is PinSide.INPUT
        )
        exec_out_count = sum(
            1 for pin in node.pins if pin.kind is PinKind.EXEC and pin.side is PinSide.OUTPUT
        )
        labelable: list[_PinDraft] = []
        for pin in node.pins:
            if pin.kind is PinKind.DATA:
                labelable.append(pin)
            elif pin.side is PinSide.INPUT and exec_in_count > 1:
                labelable.append(pin)
            elif pin.side is PinSide.OUTPUT and exec_out_count > 1:
                labelable.append(pin)

        labels = labels_by_node[node.id]
        if not labels:
            continue
        for pin in labelable:
            ranked = sorted(
                ((label.rect.distance_to(pin.center), label) for label in labels),
                key=lambda item: item[0],
            )
            best_distance, best_label = ranked[0]
            if len(ranked) > 1 and abs(ranked[1][0] - best_distance) <= _EPSILON:
                _diag(
                    diagnostics,
                    "label-ambiguous-nearest",
                    f"pin '{pin.id}' has multiple equally near labels: '{best_label.id}' and '{ranked[1][1].id}'",
                    pin.id,
                )
                continue
            pin.label = best_label.text.strip()
            pin.label_id = best_label.id
            label_assignments.setdefault(best_label.id, []).append(pin)

    for label_id, assigned_pins in label_assignments.items():
        if len(assigned_pins) > 1:
            _diag(
                diagnostics,
                "label-shared",
                f"label '{label_id}' is the nearest label for multiple pins: {', '.join(p.id for p in assigned_pins)}",
                label_id,
            )

    # 5. Wires: bindings are authoritative; endpoints must be pins.
    wires: list[GraphWire] = []
    wire_counts: dict[str, int] = {}

    for arrow in wire_arrows:
        if arrow.start_binding_id is None or arrow.end_binding_id is None:
            _warn(
                diagnostics,
                "dangling-wire",
                f"wire arrow '{arrow.id}' is dangling (missing startBinding or endBinding) and was ignored",
                arrow.id,
            )
            continue

        source = pin_drafts.get(arrow.start_binding_id)
        target = pin_drafts.get(arrow.end_binding_id)
        if source is None or target is None:
            reasons: list[str] = []
            if source is None:
                reasons.append(
                    f"startBinding {_non_pin_description(arrow.start_binding_id, by_id)}"
                )
            if target is None:
                reasons.append(
                    f"endBinding {_non_pin_description(arrow.end_binding_id, by_id)}"
                )
            _warn(
                diagnostics,
                "dangling-wire",
                f"wire arrow '{arrow.id}' is dangling and was ignored: {'; '.join(reasons)}",
                arrow.id,
            )
            continue

        structurally_valid = True
        if source.side is not PinSide.OUTPUT:
            _diag(
                diagnostics,
                "wire-source-not-output",
                f"wire arrow '{arrow.id}' starts at input pin '{source.id}'",
                arrow.id,
            )
            structurally_valid = False
        if target.side is not PinSide.INPUT:
            _diag(
                diagnostics,
                "wire-target-not-input",
                f"wire arrow '{arrow.id}' ends at output pin '{target.id}'",
                arrow.id,
            )
            structurally_valid = False
        if source.kind is not target.kind:
            _diag(
                diagnostics,
                "wire-kind-mismatch",
                f"wire arrow '{arrow.id}' connects {source.kind.value} pin '{source.id}' to {target.kind.value} pin '{target.id}'",
                arrow.id,
            )
            structurally_valid = False
        if not structurally_valid:
            continue

        if source.kind is PinKind.EXEC:
            if wire_counts.get(source.id, 0) >= 1:
                _diag(
                    diagnostics,
                    "exec-pin-wire-limit",
                    f"exec pin '{source.id}' is already connected to another wire",
                    source.id,
                )
            wire_counts[source.id] = wire_counts.get(source.id, 0) + 1

        if target.kind is PinKind.EXEC:
            if wire_counts.get(target.id, 0) >= 1:
                _diag(
                    diagnostics,
                    "exec-pin-wire-limit",
                    f"exec pin '{target.id}' is already connected to another wire",
                    target.id,
                )
            wire_counts[target.id] = wire_counts.get(target.id, 0) + 1
        else:
            if wire_counts.get(target.id, 0) >= 1:
                _diag(
                    diagnostics,
                    "data-input-multiple-wires",
                    f"data input pin '{target.id}' already has an incoming wire",
                    target.id,
                )
            wire_counts[target.id] = wire_counts.get(target.id, 0) + 1

        wires.append(
            GraphWire(
                id=arrow.id,
                source_pin_id=source.id,
                target_pin_id=target.id,
            )
        )

    if any(diagnostic.severity == "error" for diagnostic in diagnostics):
        return GraphExtraction(graph=None, diagnostics=tuple(diagnostics))

    graph_nodes: list[GraphNode] = []
    for node in nodes.values():
        if node.title is None or node.direction is None or node.direction_arrow_id is None:
            raise AssertionError(f"node '{node.id}' passed diagnostics without title/direction")
        graph_pins = tuple(
            GraphPin(
                id=pin.id,
                node_id=pin.node_id,
                kind=pin.kind,
                side=pin.side,
                center=pin.center,
                label=pin.label,
                label_id=pin.label_id,
            )
            for pin in node.pins
        )
        graph_nodes.append(
            GraphNode(
                id=node.id,
                title=node.title,
                rect=node.rect,
                direction=node.direction,
                direction_arrow_id=node.direction_arrow_id,
                pins=graph_pins,
                config=node.config,
            )
        )

    return GraphExtraction(
        graph=SpatialGraph(nodes=tuple(graph_nodes), wires=tuple(wires)),
        diagnostics=tuple(diagnostics),
    )
