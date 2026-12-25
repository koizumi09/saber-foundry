from __future__ import annotations

import json
import tempfile
import unittest
from pathlib import Path

from saber_foundry.catalog import CatalogError, load_catalog
from saber_foundry.variables import load_graph_variables


class ResourceCatalogTest(unittest.TestCase):
    def test_catalog_rejects_resource_handle_on_script_but_allows_graph(self) -> None:
        with tempfile.TemporaryDirectory() as tmp:
            root = Path(tmp)
            script = root / "lib.py"
            script.write_text("def handle(q):\n    return q\n", encoding="utf-8")
            (root / "inner.excalidraw").write_text("{}", encoding="utf-8")
            catalog = root / ".saber"
            catalog.write_text(
                json.dumps(
                    {
                        "nodes": {
                            "handle": {
                                "language": "python",
                                "languageVersion": "3.14",
                                "script": "lib.py",
                                "exec": {"in": 1, "out": 1},
                                "inputs": [{"name": "q", "type": "queue"}],
                                "outputs": [],
                            }
                        }
                    }
                ),
                encoding="utf-8",
            )
            with self.assertRaisesRegex(CatalogError, "resource type"):
                load_catalog(catalog)
            catalog.write_text(
                json.dumps(
                    {
                        "nodes": {
                            "wrapper": {
                                "kind": "graph",
                                "graph": "inner.excalidraw",
                                "exec": {"in": 1, "out": 1},
                                "inputs": [{"name": "q", "type": "queue"}],
                                "outputs": [{"name": "job", "type": "job"}],
                            }
                        }
                    }
                ),
                encoding="utf-8",
            )
            loaded = load_catalog(catalog)
            self.assertEqual(loaded.nodes["wrapper"].inputs[0].type, "queue")
            self.assertEqual(loaded.nodes["wrapper"].outputs[0].type, "job")


class VariablesSidecarTest(unittest.TestCase):
    def test_missing_vars_means_no_variables(self) -> None:
        from saber_foundry.variables import load_graph_variables
        with tempfile.TemporaryDirectory() as tmp:
            graph = Path(tmp) / "flow.excalidraw"
            graph.write_text("{}", encoding="utf-8")
            variables, diagnostics = load_graph_variables(graph)
            self.assertEqual(variables, {})
            self.assertEqual(diagnostics, [])

    def test_loads_queue_capacity_and_default(self) -> None:
        from saber_foundry.variables import load_graph_variables
        with tempfile.TemporaryDirectory() as tmp:
            graph = Path(tmp) / "flow.excalidraw"
            graph.write_text("{}", encoding="utf-8")
            (Path(tmp) / "flow.vars").write_text(
                '{"version":1,"variables":['
                '{"id":"v1","name":"jobs","type":"queue","initializer":{"kind":"queue","capacity":8}},'
                '{"id":"v2","name":"other","type":"queue"}'
                ']}',
                encoding="utf-8",
            )
            variables, diagnostics = load_graph_variables(graph)
            self.assertEqual(diagnostics, [])
            self.assertEqual(variables["jobs"].capacity, 8)
            self.assertEqual(variables["other"].capacity, 64)


if __name__ == "__main__":
    unittest.main()
