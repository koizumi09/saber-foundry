"""Small programmatic Excalidraw graph builder for tests."""

from __future__ import annotations

from dataclasses import dataclass, field
from typing import Any


@dataclass
class BPin:
    id: str
    shape: str  # "diamond" | "ellipse"
    side: str  # "input" | "output"
    label: str | None = None


@dataclass
class BNode:
    id: str
    title: str
    x: float
    y: float
    pins: list[BPin] = field(default_factory=list)
    width: float = 280
    height: float | None = None
    config: str | None = None


def build_excalidraw(
    nodes: list[BNode],
    wires: list[tuple[str, str]],
) -> dict[str, Any]:
    elements: list[dict[str, Any]] = []
    pins_by_id: dict[str, dict[str, Any]] = {}
    pin_nodes: dict[str, BNode] = {}

    def next_index() -> str:
        return f"a{len(elements)}"

    def add(element: dict[str, Any]) -> dict[str, Any]:
        element.setdefault("angle", 0)
        element["index"] = next_index()
        elements.append(element)
        return element

    for node in nodes:
        inputs = [pin for pin in node.pins if pin.side == "input"]
        outputs = [pin for pin in node.pins if pin.side == "output"]
        rows = max(len(inputs), len(outputs))
        height = node.height or max(140.0, 55 + max(rows - 1, 0) * 36 + 30)
        node.height = height

        bound = [{"type": "text", "id": f"{node.id}-title"}]
        if node.config is not None:
            bound.append({"type": "text", "id": f"{node.id}-config"})
        rect = add(
            {
                "id": node.id,
                "type": "rectangle",
                "x": node.x,
                "y": node.y,
                "width": node.width,
                "height": height,
                "boundElements": bound,
            }
        )
        add(
            {
                "id": f"{node.id}-title",
                "type": "text",
                "x": node.x,
                "y": node.y + 6,
                "width": node.width,
                "height": 25,
                "text": node.title,
                "containerId": node.id,
            }
        )
        if node.config is not None:
            add(
                {
                    "id": f"{node.id}-config",
                    "type": "text",
                    "x": node.x + 8,
                    "y": node.y + height - 28,
                    "width": max(40, node.width - 16),
                    "height": 18,
                    "text": f"@saber-config:{node.config}",
                    "containerId": node.id,
                }
            )
        add(
            {
                "id": f"{node.id}-dir",
                "type": "arrow",
                "x": node.x + node.width / 2 - 20,
                "y": node.y + height - 16,
                "points": [[0, 0], [40, 0]],
                "startBinding": None,
                "endBinding": None,
            }
        )

        exec_inputs = [pin for pin in inputs if pin.shape == "diamond"]
        exec_outputs = [pin for pin in outputs if pin.shape == "diamond"]
        all_list = inputs + outputs
        for index in range(rows):
            row_y = node.y + 60 + index * 36
            for side_pins, center_x in (
                (inputs, node.x + 16),
                (outputs, node.x + node.width - 16),
            ):
                if index >= len(side_pins):
                    continue
                pin = side_pins[index]
                pin_el = add(
                    {
                        "id": pin.id,
                        "type": pin.shape,
                        "x": center_x - 10,
                        "y": row_y - 10,
                        "width": 20,
                        "height": 20,
                        "boundElements": None,
                    }
                )
                pins_by_id[pin.id] = pin_el
                pin_nodes[pin.id] = node

                label_text = pin.label
                if pin.shape == "diamond":
                    if pin.side == "input" and len(exec_inputs) > 1:
                        label_text = str(exec_inputs.index(pin))
                    elif pin.side == "output" and len(exec_outputs) > 1:
                        label_text = str(exec_outputs.index(pin))
                    else:
                        label_text = None
                if not label_text:
                    continue
                label_width = max(12, len(label_text) * 9)
                if pin.side == "input":
                    label_x = center_x + 10 + 8
                else:
                    label_x = center_x - 10 - 8 - label_width
                add(
                    {
                        "id": f"{pin.id}-label",
                        "type": "text",
                        "x": label_x,
                        "y": row_y - 10,
                        "width": label_width,
                        "height": 20,
                        "text": label_text,
                        "containerId": None,
                    }
                )
        # Keep all_list referenced to avoid lint noise; not used directly.
        _ = all_list
        _ = rect

    for wire_index, (source_pin, target_pin) in enumerate(wires):
        source_el = pins_by_id[source_pin]
        target_el = pins_by_id[target_pin]
        source_node = pin_nodes[source_pin]
        target_node = pin_nodes[target_pin]
        start = (
            source_node.x + (16 if source_el["x"] < source_node.x + source_node.width / 2 else source_node.width - 16),
            source_el["y"] + 10,
        )
        end = (
            target_node.x + (16 if target_el["x"] < target_node.x + target_node.width / 2 else target_node.width - 16),
            target_el["y"] + 10,
        )
        min_x = min(start[0], end[0])
        min_y = min(start[1], end[1])
        wire_id = f"wire-{wire_index}-{source_pin}-{target_pin}"
        add(
            {
                "id": wire_id,
                "type": "arrow",
                "x": min_x,
                "y": min_y,
                "points": [
                    [start[0] - min_x, start[1] - min_y],
                    [end[0] - min_x, end[1] - min_y],
                ],
                "startBinding": {
                    "elementId": source_pin,
                    "focus": 0,
                    "gap": 0,
                },
                "endBinding": {
                    "elementId": target_pin,
                    "focus": 0,
                    "gap": 0,
                },
            }
        )
        for pin_id in (source_pin, target_pin):
            pin_el = pins_by_id[pin_id]
            if pin_el["boundElements"] is None:
                pin_el["boundElements"] = []
            pin_el["boundElements"].append({"type": "arrow", "id": wire_id})

    return {"type": "excalidraw", "version": 2, "elements": elements}
