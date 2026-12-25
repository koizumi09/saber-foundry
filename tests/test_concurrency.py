from __future__ import annotations

import io
import json
import tempfile
import unittest
from contextlib import redirect_stderr, redirect_stdout
from pathlib import Path

from saber_foundry.cli import main

from tests.graph_builder import BNode, BPin, build_excalidraw


class ForkJoinBindingAndCliTest(unittest.TestCase):
    def test_cli_runs_graph_with_fork_and_join_builtins(self) -> None:
        with tempfile.TemporaryDirectory() as tmp:
            root = Path(tmp)
            (root / "left.py").write_text(
                "def left():\n    print('left')\n", encoding="utf-8"
            )
            (root / "right.py").write_text(
                "def right():\n    print('right')\n", encoding="utf-8"
            )
            (root / ".saber").write_text(
                json.dumps(
                    {
                        "nodes": {
                            "left": {
                                "language": "python",
                                "languageVersion": "3.14",
                                "script": "left.py",
                                "exec": {"in": 1, "out": 1},
                                "inputs": [],
                                "outputs": [],
                            },
                            "right": {
                                "language": "python",
                                "languageVersion": "3.14",
                                "script": "right.py",
                                "exec": {"in": 1, "out": 1},
                                "inputs": [],
                                "outputs": [],
                            },
                        }
                    }
                ),
                encoding="utf-8",
            )
            graph = build_excalidraw(
                [
                    BNode(
                        "start",
                        "start",
                        0,
                        0,
                        [BPin("s-exec", "diamond", "output")],
                    ),
                    BNode(
                        "fork",
                        "fork",
                        280,
                        0,
                        [
                            BPin("f-in", "diamond", "input"),
                            BPin("f-out-0", "diamond", "output"),
                            BPin("f-out-1", "diamond", "output"),
                        ],
                    ),
                    BNode(
                        "left",
                        "left",
                        560,
                        -80,
                        [
                            BPin("l-in", "diamond", "input"),
                            BPin("l-out", "diamond", "output"),
                        ],
                    ),
                    BNode(
                        "right",
                        "right",
                        560,
                        120,
                        [
                            BPin("r-in", "diamond", "input"),
                            BPin("r-out", "diamond", "output"),
                        ],
                    ),
                    BNode(
                        "join",
                        "join",
                        840,
                        0,
                        [
                            BPin("j-in-0", "diamond", "input"),
                            BPin("j-in-1", "diamond", "input"),
                            BPin("j-out", "diamond", "output"),
                        ],
                    ),
                    BNode(
                        "return",
                        "return",
                        1120,
                        0,
                        [BPin("ret-in", "diamond", "input")],
                    ),
                ],
                [
                    ("s-exec", "f-in"),
                    ("f-out-0", "l-in"),
                    ("f-out-1", "r-in"),
                    ("l-out", "j-in-0"),
                    ("r-out", "j-in-1"),
                    ("j-out", "ret-in"),
                ],
            )
            graph_path = root / "flow.excalidraw"
            graph_path.write_text(json.dumps(graph), encoding="utf-8")
            stdout = io.StringIO()
            stderr = io.StringIO()
            with redirect_stdout(stdout), redirect_stderr(stderr):
                code = main(["run", str(graph_path), "--json"])
            output = stdout.getvalue()
            self.assertEqual(code, 0, stderr.getvalue() + output)
            payload = json.loads(output)
            self.assertTrue(payload["ok"], payload)
            self.assertIn("left", payload["stdout"])
            self.assertIn("right", payload["stdout"])
            self.assertEqual(payload["outputs"], {})
            names = [record["nodeName"] for record in payload["records"]]
            self.assertIn("fork", names)
            self.assertIn("left", names)
            self.assertIn("right", names)
            self.assertIn("join", names)


if __name__ == "__main__":
    unittest.main()


if __name__ == "__main__":
    unittest.main()
