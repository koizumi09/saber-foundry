from __future__ import annotations

import copy
import json
import unittest
from pathlib import Path

from saber_foundry.extract import (
    Direction,
    PinKind,
    PinSide,
    extract_graph,
)
from saber_foundry.geometry import Point
from saber_foundry.scene import parse_scene

REPO_ROOT = Path(__file__).resolve().parent.parent
REFERENCE = REPO_ROOT / "tests" / "fixtures" / "project" / "reference.excalidraw"
RAW_REFERENCE = json.loads(REFERENCE.read_text(encoding="utf-8"))


def load_raw_reference() -> dict:
    return copy.deepcopy(RAW_REFERENCE)


def raw_element(raw: dict, element_id: str) -> dict:
    return next(e for e in raw["elements"] if e["id"] == element_id)


def wire_element(arrow_id: str, source: str, target: str) -> dict:
    return {
        "id": arrow_id,
        "type": "arrow",
        "x": 0,
        "y": 0,
        "angle": 0,
        "points": [[0, 0], [1, 0]],
        "startBinding": {"elementId": source, "focus": 0, "gap": 0},
        "endBinding": {"elementId": target, "focus": 0, "gap": 0},
    }


def text_element(
    element_id: str,
    text: str,
    x: float,
    y: float,
    width: float = 20,
    height: float = 20,
    container_id: str | None = None,
) -> dict:
    return {
        "id": element_id,
        "type": "text",
        "x": x,
        "y": y,
        "width": width,
        "height": height,
        "angle": 0,
        "text": text,
        "containerId": container_id,
    }


def single_node_scene(
    direction: Direction,
    *,
    extra_elements: list[dict] | None = None,
    offset_pin_to_center: bool = False,
) -> dict:
    center_x, center_y = 100.0, 50.0
    vx, vy = direction.vector
    elements: list[dict] = [
        {
            "id": "node-a",
            "type": "rectangle",
            "x": 0,
            "y": 0,
            "width": 200,
            "height": 100,
            "angle": 0,
            "boundElements": [{"type": "text", "id": "title-a"}],
        },
        {
            "id": "title-a",
            "type": "text",
            "x": 70,
            "y": 5,
            "width": 60,
            "height": 20,
            "angle": 0,
            "text": "node",
            "containerId": "node-a",
        },
        {
            "id": "dir-a",
            "type": "arrow",
            "x": center_x - 15 * vx,
            "y": center_y - 15 * vy,
            "angle": 0,
            "points": [[0, 0], [30 * vx, 30 * vy]],
            "startBinding": None,
            "endBinding": None,
        },
    ]

    if offset_pin_to_center:
        input_center = (center_x, center_y)
    else:
        input_center = (center_x - 30 * vx, center_y - 30 * vy)
    output_center = (center_x + 30 * vx, center_y + 30 * vy)
    elements.extend(
        [
            {
                "id": "pin-in",
                "type": "ellipse",
                "x": input_center[0] - 5,
                "y": input_center[1] - 5,
                "width": 10,
                "height": 10,
                "angle": 0,
            },
            {
                "id": "pin-out",
                "type": "ellipse",
                "x": output_center[0] - 5,
                "y": output_center[1] - 5,
                "width": 10,
                "height": 10,
                "angle": 0,
            },
        ]
    )
    if extra_elements:
        elements.extend(extra_elements)
    return {"type": "excalidraw", "elements": elements}


class ReferenceExtractionTest(unittest.TestCase):
    def setUp(self) -> None:
        self.result = extract_graph(parse_scene(load_raw_reference()))

    def test_reference_extracts_cleanly(self) -> None:
        self.assertTrue(self.result.ok)
        self.assertEqual(self.result.diagnostics, ())
        assert self.result.graph is not None
        self.assertEqual(
            [node.title for node in self.result.graph.nodes],
            ["start", "source", "increment", "print"],
        )
        for node in self.result.graph.nodes:
            self.assertEqual(node.direction, Direction.LEFT_TO_RIGHT)

    def test_reference_pins(self) -> None:
        assert self.result.graph is not None
        pins = {
            pin.id: pin
            for node in self.result.graph.nodes
            for pin in node.pins
        }

        self.assertEqual(
            (pins["pin-start-exec-out"].kind, pins["pin-start-exec-out"].side),
            (PinKind.EXEC, PinSide.OUTPUT),
        )
        self.assertEqual(
            (pins["pin-source-value"].kind, pins["pin-source-value"].side),
            (PinKind.DATA, PinSide.OUTPUT),
        )
        self.assertEqual(pins["pin-source-value"].label, "value")
        self.assertEqual(pins["pin-source-value"].label_id, "label-source-value")

        self.assertEqual(
            (pins["pin-increment-x"].kind, pins["pin-increment-x"].side),
            (PinKind.DATA, PinSide.INPUT),
        )
        self.assertEqual(pins["pin-increment-x"].label, "x")
        self.assertEqual(pins["pin-increment-result"].label, "result")
        self.assertEqual(pins["pin-print-value"].label, "value")
        # Single exec pins do not need labels.
        self.assertIsNone(pins["pin-increment-exec-in"].label)
        self.assertIsNone(pins["pin-increment-exec-out"].label)

    def test_reference_wires(self) -> None:
        assert self.result.graph is not None
        wires = {
            (wire.id, wire.source_pin_id, wire.target_pin_id)
            for wire in self.result.graph.wires
        }
        self.assertEqual(
            wires,
            {
                ("wire-start-increment", "pin-start-exec-out", "pin-increment-exec-in"),
                ("wire-source-x", "pin-source-value", "pin-increment-x"),
                ("wire-increment-print-exec", "pin-increment-exec-out", "pin-print-exec-in"),
                ("wire-result-value", "pin-increment-result", "pin-print-value"),
            },
        )


class ExtractionDiagnosticsTest(unittest.TestCase):
    def extract_raw(self, raw: dict):
        return extract_graph(parse_scene(raw))

    def codes(self, raw: dict) -> list[str]:
        return [d.code for d in self.extract_raw(raw).diagnostics]

    def test_missing_title(self) -> None:
        raw = load_raw_reference()
        raw_element(raw, "node-start")["boundElements"] = []
        result = self.extract_raw(raw)
        self.assertFalse(result.ok)
        self.assertEqual(self.codes(raw), ["node-title-missing"])
        self.assertEqual(result.diagnostics[0].element_id, "node-start")

    def test_title_binding_must_be_mutual(self) -> None:
        raw = load_raw_reference()
        raw_element(raw, "text-start")["containerId"] = "node-print"
        self.assertIn("node-title-binding-mismatch", self.codes(raw))

    def test_pin_must_be_inside_node(self) -> None:
        raw = load_raw_reference()
        pin = raw_element(raw, "pin-print-value")
        pin["x"] = 2000
        pin["y"] = 2000
        self.assertIn("pin-outside-node", self.codes(raw))

    def test_pin_on_centerline(self) -> None:
        raw = single_node_scene(Direction.LEFT_TO_RIGHT, offset_pin_to_center=True)
        self.assertEqual(self.codes(raw), ["pin-on-centerline"])

    def test_wire_requires_both_bindings(self) -> None:
        raw = load_raw_reference()
        raw_element(raw, "wire-start-increment")["endBinding"] = None
        result = self.extract_raw(raw)
        self.assertEqual(self.codes(raw), ["dangling-wire"])
        self.assertTrue(result.ok)
        self.assertEqual(result.diagnostics[0].severity, "warning")

    def test_wire_binding_must_target_pin(self) -> None:
        raw = load_raw_reference()
        raw_element(raw, "wire-start-increment")["startBinding"]["elementId"] = "node-start"
        result = self.extract_raw(raw)
        self.assertEqual([d.code for d in result.diagnostics], ["dangling-wire"])
        self.assertTrue(result.ok)
        self.assertEqual(result.diagnostics[0].severity, "warning")
        self.assertIn("rectangle", result.diagnostics[0].message)
        self.assertIn("not a pin", result.diagnostics[0].message)

    def test_unbound_arrow_outside_nodes_is_a_dangling_wire_warning(self) -> None:
        raw = load_raw_reference()
        raw["elements"].append(
            {
                "id": "stray-arrow",
                "type": "arrow",
                "x": 2000,
                "y": 2000,
                "angle": 0,
                "points": [[0, 0], [40, 0]],
                "startBinding": None,
                "endBinding": None,
            }
        )
        result = self.extract_raw(raw)
        self.assertEqual(self.codes(raw), ["dangling-wire"])
        self.assertTrue(result.ok)
        self.assertEqual(result.diagnostics[0].element_id, "stray-arrow")

    def test_pin_must_be_fully_inside_node_rectangle(self) -> None:
        raw = load_raw_reference()
        # Center stays inside node-increment (x: 420..660), but the pin box crosses its left edge.
        raw_element(raw, "pin-increment-x")["x"] = 410
        result = self.extract_raw(raw)
        self.assertFalse(result.ok)
        self.assertEqual(self.codes(raw), ["pin-not-contained"])
        self.assertEqual(result.diagnostics[0].element_id, "pin-increment-x")

    def test_wire_must_go_output_to_input(self) -> None:
        raw = load_raw_reference()
        wire = raw_element(raw, "wire-start-increment")
        wire["startBinding"]["elementId"] = "pin-increment-exec-in"
        wire["endBinding"]["elementId"] = "pin-start-exec-out"
        self.assertEqual(
            self.codes(raw),
            ["wire-source-not-output", "wire-target-not-input"],
        )

    def test_wire_kind_must_match(self) -> None:
        raw = load_raw_reference()
        raw_element(raw, "wire-start-increment")["endBinding"]["elementId"] = "pin-increment-x"
        self.assertEqual(self.codes(raw), ["wire-kind-mismatch"])

    def test_exec_output_accepts_only_one_wire_but_exec_input_accepts_many(self) -> None:
        raw = load_raw_reference()
        wire = raw_element(raw, "wire-start-increment")
        wire["endBinding"]["elementId"] = "pin-print-exec-in"
        result = self.extract_raw(raw)
        self.assertTrue(result.ok, result.diagnostics)
        assert result.graph is not None
        incoming = [
            item
            for item in result.graph.wires
            if item.target_pin_id == "pin-print-exec-in"
        ]
        self.assertEqual(len(incoming), 2)

        raw = load_raw_reference()
        raw["elements"].append(
            wire_element(
                "wire-increment-print",
                "pin-increment-exec-out",
                "pin-print-exec-in",
            )
        )
        result = self.extract_raw(raw)
        self.assertIn("exec-pin-wire-limit", [d.code for d in result.diagnostics])
        limited = [d for d in result.diagnostics if d.code == "exec-pin-wire-limit"]
        self.assertEqual(limited[0].element_id, "pin-increment-exec-out")

    def test_data_output_can_fan_out_but_input_cannot_have_two_sources(self) -> None:
        raw = load_raw_reference()
        raw["elements"].append(
            wire_element(
                "wire-source-print-value",
                "pin-source-value",
                "pin-print-value",
            )
        )
        result = self.extract_raw(raw)
        self.assertEqual([d.code for d in result.diagnostics], ["data-input-multiple-wires"])
        self.assertEqual(result.diagnostics[0].element_id, "pin-print-value")

    def test_comment_text_is_ignored_for_labels(self) -> None:
        raw = load_raw_reference()
        raw["elements"].append(text_element("comment-1", "# note", 450, 260, 60, 20))
        result = self.extract_raw(raw)
        self.assertTrue(result.ok)
        assert result.graph is not None
        pin = next(
            pin
            for node in result.graph.nodes
            for pin in node.pins
            if pin.id == "pin-increment-x"
        )
        self.assertEqual(pin.label, "x")

    def test_comment_area_rectangle_is_ignored_as_a_node(self) -> None:
        raw = load_raw_reference()
        raw["elements"].extend(
            [
                {
                    "id": "area-comment",
                    "type": "rectangle",
                    "x": 420,
                    "y": 220,
                    "width": 180,
                    "height": 120,
                    "angle": 0,
                    "boundElements": [{"type": "text", "id": "area-title"}],
                },
                text_element(
                    "area-title",
                    "# Notes area",
                    430,
                    228,
                    100,
                    20,
                    container_id="area-comment",
                ),
            ]
        )
        result = self.extract_raw(raw)
        self.assertEqual(list(result.diagnostics), [])
        self.assertTrue(result.ok)
        assert result.graph is not None
        self.assertNotIn("area-comment", [node.id for node in result.graph.nodes])

    def test_direction_must_be_cardinal(self) -> None:
        raw = single_node_scene(Direction.LEFT_TO_RIGHT)
        direction = raw_element(raw, "dir-a")
        direction["points"] = [[0, 0], [30, 10]]
        self.assertEqual(self.codes(raw), ["direction-not-cardinal"])

    def test_multiple_direction_arrows(self) -> None:
        extra = {
            "id": "dir-extra",
            "type": "arrow",
            "x": 85,
            "y": 60,
            "angle": 0,
            "points": [[0, 0], [30, 0]],
            "startBinding": None,
            "endBinding": None,
        }
        raw = single_node_scene(Direction.LEFT_TO_RIGHT, extra_elements=[extra])
        self.assertEqual(self.codes(raw), ["node-multiple-direction-arrows"])

    def test_all_four_cardinal_directions(self) -> None:
        for direction in Direction:
            with self.subTest(direction=direction):
                result = self.extract_raw(single_node_scene(direction))
                self.assertTrue(result.ok, result.diagnostics)
                assert result.graph is not None
                node = result.graph.nodes[0]
                self.assertEqual(node.direction, direction)
                pins = {pin.id: pin for pin in node.pins}
                self.assertEqual(pins["pin-in"].side, PinSide.INPUT)
                self.assertEqual(pins["pin-out"].side, PinSide.OUTPUT)

    def test_multiple_exec_pins_get_nearest_numeric_labels(self) -> None:
        raw = single_node_scene(Direction.LEFT_TO_RIGHT)
        # Remove the single data pins, and add two exec-output diamonds on the right.
        raw["elements"] = [
            e for e in raw["elements"] if e["id"] not in ("pin-in", "pin-out")
        ]
        raw["elements"].extend(
            [
                {
                    "id": "pin-exec-out-1",
                    "type": "diamond",
                    "x": 170,
                    "y": 15,
                    "width": 20,
                    "height": 20,
                    "angle": 0,
                },
                {
                    "id": "pin-exec-out-2",
                    "type": "diamond",
                    "x": 170,
                    "y": 65,
                    "width": 20,
                    "height": 20,
                    "angle": 0,
                },
                text_element("label-2", "2", 130, 65, 20, 20),
                text_element("label-1", "1", 130, 15, 20, 20),
            ]
        )
        result = self.extract_raw(raw)
        self.assertTrue(result.ok, result.diagnostics)
        assert result.graph is not None
        pins = {pin.id: pin for pin in result.graph.nodes[0].pins}
        self.assertEqual(pins["pin-exec-out-1"].label, "1")
        self.assertEqual(pins["pin-exec-out-2"].label, "2")

    def test_shared_label_is_rejected(self) -> None:
        raw = single_node_scene(Direction.LEFT_TO_RIGHT)
        # Two data inputs near a single label: both would claim it.
        raw["elements"] = [
            e for e in raw["elements"] if e["id"] not in ("pin-in", "pin-out")
        ]
        raw["elements"].extend(
            [
                {
                    "id": "pin-data-in-1",
                    "type": "ellipse",
                    "x": 15,
                    "y": 20,
                    "width": 10,
                    "height": 10,
                    "angle": 0,
                },
                {
                    "id": "pin-data-in-2",
                    "type": "ellipse",
                    "x": 15,
                    "y": 60,
                    "width": 10,
                    "height": 10,
                    "angle": 0,
                },
                text_element("label-shared", "shared", 45, 40, 40, 20),
            ]
        )
        self.assertEqual(self.codes(raw), ["label-shared"])

    def test_rotated_elements_are_rejected(self) -> None:
        raw = single_node_scene(Direction.LEFT_TO_RIGHT)
        raw_element(raw, "dir-a")["angle"] = 0.2
        self.assertIn("rotated-element", self.codes(raw))


if __name__ == "__main__":
    unittest.main()
