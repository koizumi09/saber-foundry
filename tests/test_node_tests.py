from __future__ import annotations

import json
import tempfile
import unittest
from pathlib import Path

from saber_foundry.cli import main

from tests.graph_builder import BNode, BPin, build_excalidraw


class NodeTestsTest(unittest.TestCase):
    def setUp(self) -> None:
        self._tmp = tempfile.TemporaryDirectory()
        self.root = Path(self._tmp.name)
        (self.root / "code.py").write_text(
            "def add(x: int, y: int) -> int:\n"
            "    return x + y\n\n"
            "def fail_on_zero(x: int) -> int:\n"
            "    if x == 0:\n"
            "        raise ZeroDivisionError('zero not allowed')\n"
            "    return 10 // x\n",
            encoding="utf-8",
        )
        (self.root / ".saber").write_text(
            json.dumps(
                {
                    "nodes": {
                        "add": {
                            "language": "python",
                            "languageVersion": "3.14",
                            "script": "code.py",
                            "exec": {"in": 0, "out": 0},
                            "inputs": [
                                {"name": "x", "type": "int"},
                                {"name": "y", "type": "int"},
                            ],
                            "outputs": [{"name": "sum", "type": "int"}],
                        },
                        "fail_on_zero": {
                            "language": "python",
                            "languageVersion": "3.14",
                            "script": "code.py",
                            "exec": {"in": 1, "out": 1},
                            "inputs": [{"name": "x", "type": "int"}],
                            "outputs": [{"name": "result", "type": "int"}],
                            "error": {"name": "error", "type": "string"},
                        },
                        "identity": {
                            "kind": "graph",
                            "graph": "identity.excalidraw",
                            "exec": {"in": 0, "out": 0},
                            "inputs": [{"name": "value", "type": "any"}],
                            "outputs": [{"name": "out", "type": "any"}],
                        },
                    }
                }
            ),
            encoding="utf-8",
        )
        (self.root / "identity.excalidraw").write_text(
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
                                BPin("start-value", "ellipse", "output", "value"),
                            ],
                        ),
                        BNode(
                            "ret",
                            "return",
                            300,
                            0,
                            [
                                BPin("ret-exec", "diamond", "input"),
                                BPin("ret-out", "ellipse", "input", "out"),
                            ],
                        ),
                    ],
                    [("start-exec", "ret-exec"), ("start-value", "ret-out")],
                )
            ),
            encoding="utf-8",
        )
        (self.root / ".tests").write_text(
            json.dumps(
                {
                    "nodes": {
                        "add": [
                            {
                                "name": "adds ints",
                                "inputs": {"x": 2, "y": 3},
                                "outputs": {"sum": 5},
                            },
                            {
                                "name": "rejects bool as int at the canonical boundary",
                                "inputs": {"x": True, "y": 1},
                                "raises": {
                                    "type": "TypeError",
                                    "messageContains": "expects int",
                                },
                            },
                        ],
                        "fail_on_zero": [
                            {
                                "name": "divides",
                                "inputs": {"x": 2},
                                "outputs": {"result": 5},
                            },
                            {
                                "name": "raises on zero",
                                "inputs": {"x": 0},
                                "raises": {
                                    "type": "ZeroDivisionError",
                                    "messageContains": "zero not allowed",
                                },
                            },
                        ],
                        "identity": [
                            {
                                "name": "passes value through",
                                "inputs": {"value": {"a": [1, 2]}},
                                "outputs": {"out": {"a": [1, 2]}},
                            }
                        ],
                    }
                },
                indent=2,
            ),
            encoding="utf-8",
        )

    def tearDown(self) -> None:
        self._tmp.cleanup()

    def test_cli_tests_pass_and_emit_json(self) -> None:
        import io
        from contextlib import redirect_stdout

        stdout = io.StringIO()
        with redirect_stdout(stdout):
            code = main(["test", "--root", str(self.root), "--json"])
        self.assertEqual(code, 0)
        report = json.loads(stdout.getvalue())
        self.assertTrue(report["ok"])
        self.assertEqual({node["node"] for node in report["nodes"]}, {"add", "fail_on_zero", "identity"})
        for node in report["nodes"]:
            self.assertEqual(node["status"], "passed")

    def test_failing_case_produces_failed_exit_and_diff(self) -> None:
        import io
        from contextlib import redirect_stdout

        tests_path = self.root / ".tests"
        data = json.loads(tests_path.read_text(encoding="utf-8"))
        data["nodes"]["add"][0]["outputs"]["sum"] = 99
        tests_path.write_text(json.dumps(data), encoding="utf-8")
        stdout = io.StringIO()
        with redirect_stdout(stdout):
            code = main(["test", "--root", str(self.root), "--node", "add", "--json"])
        self.assertEqual(code, 1)
        report = json.loads(stdout.getvalue())
        self.assertFalse(report["ok"])
        suite = report["nodes"][0]
        self.assertEqual(suite["status"], "failed")
        case = suite["cases"][0]
        self.assertEqual(case["status"], "failed")
        self.assertEqual(case["expected"], {"sum": 99})
        self.assertEqual(case["actual"], {"sum": 5})
        self.assertIn("mismatch", case["message"])

    def test_unknown_pin_is_reported_as_discovery_error(self) -> None:
        import io
        from contextlib import redirect_stdout

        tests_path = self.root / ".tests"
        data = json.loads(tests_path.read_text(encoding="utf-8"))
        data["nodes"]["add"][0]["inputs"]["z"] = 1
        tests_path.write_text(json.dumps(data), encoding="utf-8")
        stdout = io.StringIO()
        with redirect_stdout(stdout):
            code = main(["test", "--root", str(self.root), "--json"])
        self.assertEqual(code, 1)
        report = json.loads(stdout.getvalue())
        self.assertTrue(any("unknown input" in error for error in report["errors"]))

    def test_error_pin_case_requires_error_output(self) -> None:
        import io
        from contextlib import redirect_stdout

        tests_path = self.root / ".tests"
        data = json.loads(tests_path.read_text(encoding="utf-8"))
        data["nodes"]["add"][0]["error"] = {"messageContains": "x"}
        del data["nodes"]["add"][0]["outputs"]
        tests_path.write_text(json.dumps(data), encoding="utf-8")
        stdout = io.StringIO()
        with redirect_stdout(stdout):
            code = main(["test", "--root", str(self.root), "--json"])
        self.assertEqual(code, 1)
        report = json.loads(stdout.getvalue())
        self.assertTrue(any("no error output" in error for error in report["errors"]))


if __name__ == "__main__":
    unittest.main()
