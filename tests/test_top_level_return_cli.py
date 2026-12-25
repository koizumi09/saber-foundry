from __future__ import annotations

import io
import json
import tempfile
import unittest
from contextlib import redirect_stderr, redirect_stdout
from pathlib import Path

from saber_foundry.bind import bind_graph
from saber_foundry.catalog import load_workspace
from saber_foundry.cli import main
from saber_foundry.extract import extract_graph
from saber_foundry.execution import run_stateless_graph
from saber_foundry.scene import load_scene

from tests.graph_builder import BNode, BPin, build_excalidraw


class TopLevelReturnCliTest(unittest.TestCase):
    def setUp(self) -> None:
        self._tmp = tempfile.TemporaryDirectory()
        self.root = Path(self._tmp.name)
        (self.root / "code.py").write_text(
            "def double(x: int) -> int:\n"
            "    return x * 2\n\n"
            "def boom() -> int:\n"
            "    raise ValueError('kaput')\n",
            encoding="utf-8",
        )
        (self.root / ".saber").write_text(
            json.dumps(
                {
                    "nodes": {
                        "double": {
                            "language": "python",
                            "languageVersion": "3.14",
                            "script": "code.py",
                            "exec": {"in": 0, "out": 0},
                            "inputs": [{"name": "x", "type": "int"}],
                            "outputs": [{"name": "result", "type": "int"}],
                        },
                        "boom": {
                            "language": "python",
                            "languageVersion": "3.14",
                            "script": "code.py",
                            "exec": {"in": 1, "out": 0},
                            "inputs": [],
                            "outputs": [{"name": "result", "type": "int"}],
                        },
                    }
                }
            ),
            encoding="utf-8",
        )
        self.return_graph = self.root / "double.excalidraw"
        self.return_graph.write_text(
            json.dumps(
                build_excalidraw(
                    [
                        BNode(
                            "start",
                            "start",
                            0,
                            0,
                            [
                                BPin("start-exec", "diamond", "output"),
                                BPin("start-x", "ellipse", "output", "x: int"),
                            ],
                        ),
                        BNode(
                            "double",
                            "double",
                            300,
                            0,
                            [
                                BPin("double-in", "ellipse", "input", "x"),
                                BPin("double-out", "ellipse", "output", "result"),
                            ],
                        ),
                        BNode(
                            "ret",
                            "return",
                            600,
                            0,
                            [
                                BPin("ret-exec", "diamond", "input"),
                                BPin("ret-result", "ellipse", "input", "result: int"),
                            ],
                        ),
                    ],
                    [
                        ("start-exec", "ret-exec"),
                        ("start-x", "double-in"),
                        ("double-out", "ret-result"),
                    ],
                )
            ),
            encoding="utf-8",
        )
        self.boom_graph = self.root / "boom.excalidraw"
        self.boom_graph.write_text(
            json.dumps(
                build_excalidraw(
                    [
                        BNode(
                            "start",
                            "start",
                            0,
                            0,
                            [BPin("start-exec", "diamond", "output")],
                        ),
                        BNode(
                            "boom",
                            "boom",
                            300,
                            0,
                            [
                                BPin("boom-in", "diamond", "input"),
                                BPin("boom-out", "ellipse", "output", "result"),
                            ],
                        ),
                    ],
                    [("start-exec", "boom-in")],
                )
            ),
            encoding="utf-8",
        )

    def tearDown(self) -> None:
        self._tmp.cleanup()

    def run_cli(self, args: list[str]) -> tuple[int, str, str]:
        stdout = io.StringIO()
        stderr = io.StringIO()
        with redirect_stdout(stdout), redirect_stderr(stderr):
            code = main(args)
        return code, stdout.getvalue(), stderr.getvalue()

    def test_any_top_level_graph_can_return_outputs(self) -> None:
        extraction = extract_graph(load_scene(self.return_graph))
        assert extraction.graph is not None, extraction.diagnostics
        binding = bind_graph(extraction.graph, load_workspace(self.root))
        self.assertTrue(binding.ok, binding.diagnostics)
        assert binding.graph is not None
        result = run_stateless_graph(binding.graph, (21,))
        self.assertEqual(result.output_names, ("result",))
        self.assertEqual(result.outputs, (42,))

    def test_cli_accepts_named_inputs_and_emits_json_outputs(self) -> None:
        code, stdout, stderr = self.run_cli(
            [
                "run",
                str(self.return_graph),
                "--input",
                "x=21",
                "--json",
            ]
        )
        self.assertEqual(code, 0, stderr)
        payload = json.loads(stdout)
        self.assertTrue(payload["ok"])
        self.assertEqual(payload["outputs"], {"result": 42})
        self.assertEqual(payload["stdout"], "")
        self.assertEqual(payload["stderr"], "")

    def test_cli_human_mode_prints_outputs(self) -> None:
        code, stdout, stderr = self.run_cli(
            ["run", str(self.return_graph), "--input", "x=5"]
        )
        self.assertEqual(code, 0, stderr)
        self.assertEqual(json.loads(stdout), {"result": 10})

    def test_cli_rejects_unknown_and_missing_inputs(self) -> None:
        code, stdout, stderr = self.run_cli(
            ["run", str(self.return_graph), "--input", "y=1"]
        )
        self.assertEqual(code, 1)
        self.assertEqual(stdout, "")
        self.assertIn("unknown graph input", stderr)

        code, stdout, stderr = self.run_cli(["run", str(self.return_graph)])
        self.assertEqual(code, 1)
        self.assertEqual(stdout, "")
        self.assertIn("missing graph input", stderr)

    def test_cli_runtime_error_json_has_node_and_traceback(self) -> None:
        code, stdout, stderr = self.run_cli(
            ["run", str(self.boom_graph), "--json"]
        )
        self.assertEqual(code, 2)
        self.assertEqual(stderr, "")
        payload = json.loads(stdout)
        self.assertFalse(payload["ok"])
        self.assertEqual(payload["phase"], "runtime")
        self.assertEqual(payload["error"]["nodeName"], "boom")
        self.assertEqual(payload["error"]["type"], "ValueError")
        self.assertIn("kaput", payload["error"]["traceback"])
        self.assertIn("boom", payload["error"]["traceback"])


if __name__ == "__main__":
    unittest.main()
