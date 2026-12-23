from __future__ import annotations

import unittest
from pathlib import Path

from saber_foundry.geometry import Point, Rect
from saber_foundry.scene import (
    ArrowElement,
    SceneError,
    ShapeElement,
    TextElement,
    load_scene,
    parse_scene,
)

REPO_ROOT = Path(__file__).resolve().parent.parent
REFERENCE = REPO_ROOT / "tests" / "fixtures" / "project" / "reference.excalidraw"


class ReferenceSceneTest(unittest.TestCase):
    @classmethod
    def setUpClass(cls) -> None:
        cls.scene = load_scene(REFERENCE)
        cls.shapes = [e for e in cls.scene.elements if isinstance(e, ShapeElement)]
        cls.arrows = [e for e in cls.scene.elements if isinstance(e, ArrowElement)]
        cls.texts = [e for e in cls.scene.elements if isinstance(e, TextElement)]

    def test_element_counts(self) -> None:
        self.assertEqual(len(self.shapes), 13)  # 4 rectangles + 9 pins
        self.assertEqual(len(self.arrows), 8)  # 4 direction arrows + 4 wires
        self.assertEqual(len(self.texts), 8)  # 4 titles + 4 labels

    def test_shape_geometry(self) -> None:
        rect = next(e for e in self.shapes if e.id == "node-increment")
        self.assertEqual(rect.rect, Rect(x=420, y=180, width=240, height=140))

    def test_wire_arrow_has_bindings_and_absolute_endpoints(self) -> None:
        wire = next(e for e in self.arrows if e.id == "wire-source-x")
        self.assertEqual(wire.start, Point(314, 425))
        self.assertEqual(wire.end, Point(426, 275))
        self.assertEqual(wire.start_binding_id, "pin-source-value")
        self.assertEqual(wire.end_binding_id, "pin-increment-x")

    def test_direction_arrow_is_unbound(self) -> None:
        direction = next(e for e in self.arrows if e.id == "dir-increment")
        self.assertEqual(direction.start, Point(515, 245))
        self.assertEqual(direction.end, Point(565, 245))
        self.assertIsNone(direction.start_binding_id)
        self.assertIsNone(direction.end_binding_id)

    def test_title_and_label_text_bindings(self) -> None:
        title = next(e for e in self.texts if e.id == "text-increment")
        label = next(e for e in self.texts if e.id == "label-increment-x")
        self.assertEqual(title.container_id, "node-increment")
        self.assertEqual(title.text, "increment")
        self.assertIsNone(label.container_id)
        self.assertEqual(label.text, "x")


class SceneParsingTest(unittest.TestCase):
    def test_deleted_elements_are_skipped(self) -> None:
        scene = parse_scene(
            {
                "type": "excalidraw",
                "elements": [
                    {
                        "id": "gone",
                        "type": "rectangle",
                        "x": 0,
                        "y": 0,
                        "width": 10,
                        "height": 10,
                        "isDeleted": True,
                    }
                ],
            }
        )
        self.assertEqual(scene.elements, ())

    def test_unknown_element_types_are_ignored(self) -> None:
        scene = parse_scene(
            {
                "type": "excalidraw",
                "elements": [{"id": "img", "type": "image", "x": 0, "y": 0}],
            }
        )
        self.assertEqual(scene.elements, ())

    def test_rejects_wrong_scene_type(self) -> None:
        with self.assertRaisesRegex(SceneError, "scene.type"):
            parse_scene({"type": "not-excalidraw", "elements": []})

    def test_rejects_duplicate_ids(self) -> None:
        shape = {
            "id": "same",
            "type": "rectangle",
            "x": 0,
            "y": 0,
            "width": 10,
            "height": 10,
        }
        with self.assertRaisesRegex(SceneError, "duplicate element id"):
            parse_scene({"type": "excalidraw", "elements": [shape, dict(shape)]})

    def test_rejects_bad_binding_shape(self) -> None:
        arrow = {
            "id": "a",
            "type": "arrow",
            "x": 0,
            "y": 0,
            "points": [[0, 0], [10, 0]],
            "startBinding": {},
        }
        with self.assertRaisesRegex(SceneError, "startBinding.elementId"):
            parse_scene({"type": "excalidraw", "elements": [arrow]})

    def test_rejects_arrow_with_single_point(self) -> None:
        arrow = {
            "id": "a",
            "type": "arrow",
            "x": 0,
            "y": 0,
            "points": [[0, 0]],
        }
        with self.assertRaisesRegex(SceneError, "at least two points"):
            parse_scene({"type": "excalidraw", "elements": [arrow]})


if __name__ == "__main__":
    unittest.main()
