from __future__ import annotations

import copy
import json
import unittest
from dataclasses import replace
from pathlib import Path

from saber_foundry.bind import bind_graph
from saber_foundry.catalog import load_workspace
from saber_foundry.extract import extract_graph
from saber_foundry.scene import parse_scene

REPO_ROOT = Path(__file__).resolve().parent.parent
EXAMPLES = REPO_ROOT / "tests" / "fixtures" / "project"
REFERENCE = EXAMPLES / "reference.excalidraw"
BRANCH = EXAMPLES / "branch.excalidraw"


def reference_spatial():
    extraction = extract_graph(parse_scene(json.loads(REFERENCE.read_text(encoding="utf-8"))))
    assert extraction.ok and extraction.graph is not None, extraction.diagnostics
    return extraction.graph


class ValidationWarningTest(unittest.TestCase):
    @classmethod
    def setUpClass(cls) -> None:
        cls.catalog = load_workspace(EXAMPLES)
        cls.spatial = reference_spatial()

    def bind(self, spatial):
        return bind_graph(spatial, self.catalog)

    def test_reference_and_branch_have_no_warnings(self) -> None:
        for path in (REFERENCE, BRANCH):
            with self.subTest(path=path.name):
                extraction = extract_graph(
                    parse_scene(json.loads(path.read_text(encoding="utf-8")))
                )
                self.assertTrue(extraction.ok, extraction.diagnostics)
                self.assertEqual(extraction.diagnostics, ())
                binding = bind_graph(extraction.graph, self.catalog)
                self.assertTrue(binding.ok, binding.diagnostics)
                self.assertEqual(binding.diagnostics, ())

    def test_orphaned_nodes_and_disconnected_wires_warn_but_compile(self) -> None:
        spatial = replace(
            self.spatial,
            wires=tuple(w for w in self.spatial.wires if w.id != "wire-start-increment"),
        )
        result = self.bind(spatial)
        self.assertTrue(result.ok, result.diagnostics)
        self.assertEqual(
            [diagnostic.code for diagnostic in result.diagnostics],
            [
                "orphaned-node",
                "orphaned-node",
                "orphaned-node",
                "disconnected-wire",
                "disconnected-wire",
                "disconnected-wire",
            ],
        )
        self.assertTrue(
            all(diagnostic.severity == "warning" for diagnostic in result.diagnostics)
        )
        self.assertEqual(
            [diagnostic.element_id for diagnostic in result.diagnostics[:3]],
            ["node-source", "node-increment", "node-print"],
        )

    def test_unconnected_input_warns_but_compiles(self) -> None:
        spatial = replace(
            self.spatial,
            wires=tuple(w for w in self.spatial.wires if w.id != "wire-source-x"),
        )
        result = self.bind(spatial)
        self.assertTrue(result.ok, result.diagnostics)
        self.assertEqual(
            [diagnostic.code for diagnostic in result.diagnostics],
            ["orphaned-node", "unconnected-input"],
        )
        self.assertEqual(result.diagnostics[0].element_id, "node-source")
        self.assertEqual(result.diagnostics[1].element_id, "pin-increment-x")
        self.assertEqual(result.diagnostics[1].severity, "warning")

    def test_styling_does_not_change_the_bound_graph(self) -> None:
        raw = json.loads(REFERENCE.read_text(encoding="utf-8"))
        base_extraction = extract_graph(parse_scene(copy.deepcopy(raw)))
        base_binding = bind_graph(base_extraction.graph, self.catalog)
        self.assertTrue(base_binding.ok)

        for element in raw["elements"]:
            element_type = element["type"]
            if element_type in ("rectangle", "diamond", "ellipse", "arrow"):
                element["strokeColor"] = "#ff00aa"
                element["backgroundColor"] = "#00ffaa"
                element["fillStyle"] = "hachure"
                element["strokeWidth"] = 7
                element["strokeStyle"] = "dashed"
                element["roughness"] = 2
                element["opacity"] = 37
                if element.get("roundness") is not None:
                    element["roundness"] = {
                        "type": 3 if element_type == "rectangle" else 2
                    }
            if element_type in ("diamond", "ellipse"):
                center_x = element["x"] + element["width"] / 2
                center_y = element["y"] + element["height"] / 2
                element["width"] = 24
                element["height"] = 24
                element["x"] = center_x - 12
                element["y"] = center_y - 12
            if element_type == "text":
                element["fontSize"] = 11 if element.get("containerId") else 26
                element["fontFamily"] = 2
                element["strokeColor"] = "#0000ff"

        styled_extraction = extract_graph(parse_scene(raw))
        self.assertTrue(styled_extraction.ok, styled_extraction.diagnostics)
        self.assertEqual(styled_extraction.diagnostics, ())
        styled_binding = bind_graph(styled_extraction.graph, self.catalog)
        self.assertTrue(styled_binding.ok, styled_binding.diagnostics)
        self.assertEqual(styled_binding.graph, base_binding.graph)


if __name__ == "__main__":
    unittest.main()
