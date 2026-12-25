from __future__ import annotations

import io
import json
import tempfile
import unittest
from contextlib import redirect_stderr, redirect_stdout
from pathlib import Path

from saber_foundry.catalog import ExecSpec, NodeSpec, PinSpec
from saber_foundry.cli import main
from saber_foundry.execution import compile_script_node
from saber_foundry.catalog import load_catalog

from tests.graph_builder import BNode, BPin, build_excalidraw

FIXTURE = Path(__file__).resolve().parent / "fixtures" / "project"
REFERENCE = FIXTURE / "reference.excalidraw"


def run_cli(args: list[str]) -> tuple[int, str, str]:
    stdout = io.StringIO()
    stderr = io.StringIO()
    with redirect_stdout(stdout), redirect_stderr(stderr):
        code = main(args)
    return code, stdout.getvalue(), stderr.getvalue()


class PreflightCliTest(unittest.TestCase):
    def setUp(self) -> None:
        self._tmp = tempfile.TemporaryDirectory()
        self.root = Path(self._tmp.name)

    def tearDown(self) -> None:
        self._tmp.cleanup()

    def write_catalog(self, nodes: dict) -> None:
        (self.root / ".saber").write_text(
            json.dumps({"nodes": nodes}), encoding="utf-8"
        )

    def write_graph(self, name: str, nodes: list[BNode], wires: list[tuple[str, str]]) -> Path:
        path = self.root / name
        path.write_text(json.dumps(build_excalidraw(nodes, wires)), encoding="utf-8")
        return path

    def test_check_compiles_all_fixture_nodes_with_json_and_human_output(self) -> None:
        code, stdout, stderr = run_cli(
            ["check", str(REFERENCE), "--json"]
        )
        self.assertEqual(code, 0, stderr)
        self.assertEqual(stderr, "")
        payload = json.loads(stdout)
        self.assertTrue(payload["ok"])
        self.assertEqual(payload["exitCode"], 0)
        self.assertEqual(payload["compiled"], 3)
        self.assertEqual(payload["failed"], 0)
        self.assertEqual(
            [node["nodeName"] for node in payload["nodes"]],
            ["source", "increment", "print"],
        )
        self.assertTrue(
            all(node["status"] == "ok" for node in payload["nodes"])
        )
        self.assertTrue(
            all(node["artifactKind"] == "python-code" for node in payload["nodes"])
        )

        code, stdout, stderr = run_cli(["check", str(REFERENCE)])
        self.assertEqual(code, 0, stderr)
        self.assertIn("Check passed", stdout)
        self.assertIn("3 node(s) compiled", stdout)

    def test_run_preflight_success_still_executes_graph(self) -> None:
        code, stdout, stderr = run_cli(
            ["run", str(REFERENCE), "--preflight"]
        )
        self.assertEqual(code, 0, stderr)
        self.assertEqual(stdout, "42\n")

    def test_run_preflight_failure_prevents_execution_and_side_effects(self) -> None:
        (self.root / "good.py").write_text(
            "def good():\n    print('SIDE EFFECT RAN')\n", encoding="utf-8"
        )
        (self.root / "bad.py").write_text(
            "import badhelper\ndef bad():\n    return badhelper.value()\n",
            encoding="utf-8",
        )
        (self.root / "badhelper.py").write_text(
            "def value(:\n    pass\n", encoding="utf-8"
        )
        self.write_catalog(
            {
                "good": {
                    "language": "python",
                    "languageVersion": "3.14",
                    "script": "good.py",
                    "exec": {"in": 1, "out": 1},
                    "inputs": [],
                    "outputs": [],
                },
                "bad": {
                    "language": "python",
                    "languageVersion": "3.14",
                    "script": "bad.py",
                    "files": ["badhelper.py"],
                    "exec": {"in": 1, "out": 1},
                    "inputs": [],
                    "outputs": [],
                },
            }
        )
        graph = self.write_graph(
            "flow.excalidraw",
            [
                BNode("start", "start", 0, 0, [BPin("s-exec", "diamond", "output")]),
                BNode(
                    "good",
                    "good",
                    300,
                    0,
                    [
                        BPin("g-in", "diamond", "input"),
                        BPin("g-out", "diamond", "output"),
                    ],
                ),
                BNode(
                    "bad",
                    "bad",
                    600,
                    0,
                    [
                        BPin("b-in", "diamond", "input"),
                        BPin("b-out", "diamond", "output"),
                    ],
                ),
            ],
            [("s-exec", "g-in"), ("g-out", "b-in")],
        )
        code, stdout, stderr = run_cli(
            [
                "run",
                str(graph),
                "--root",
                str(self.root),
                "--preflight",
                "--json",
            ]
        )
        self.assertEqual(code, 1, stderr + stdout)
        payload = json.loads(stdout)
        self.assertFalse(payload["ok"])
        self.assertEqual(payload["phase"], "compile")
        self.assertEqual(payload["error"]["nodeName"], "bad")
        self.assertIn("preflight compilation failed", payload["message"])
        self.assertEqual(payload["stdout"], "")
        self.assertIn("badhelper", payload["message"])
        self.assertIn("failed to compile Python helper file", payload["message"])
        self.assertNotIn("SIDE EFFECT RAN", stdout)

        code, stdout, stderr = run_cli(
            ["check", str(graph), "--root", str(self.root), "--json"]
        )
        self.assertEqual(code, 1)
        check_payload = json.loads(stdout)
        self.assertFalse(check_payload["ok"])
        self.assertEqual(check_payload["failed"], 1)
        failed = [n for n in check_payload["nodes"] if n["status"] == "error"]
        self.assertEqual(len(failed), 1)
        self.assertEqual(failed[0]["nodeName"], "bad")
        self.assertIn("failed to compile Python helper file", failed[0]["message"])

    def test_check_compiles_python_helper_files(self) -> None:
        (self.root / "helper.py").write_text(
            "def broken(:\n    pass\n", encoding="utf-8"
        )
        (self.root / "node.py").write_text(
            "import helper\ndef node():\n    return helper.broken()\n",
            encoding="utf-8",
        )
        self.write_catalog(
            {
                "node": {
                    "language": "python",
                    "languageVersion": "3.14",
                    "script": "node.py",
                    "files": ["helper.py"],
                    "exec": {"in": 0, "out": 0},
                    "inputs": [],
                    "outputs": [],
                }
            }
        )
        graph = self.write_graph(
            "flow.excalidraw",
            [
                BNode("start", "start", 0, 0, [BPin("s-exec", "diamond", "output")]),
                BNode("node", "node", 300, 0, []),
            ],
            [],
        )
        code, stdout, stderr = run_cli(
            ["check", str(graph), "--root", str(self.root), "--json"]
        )
        self.assertEqual(code, 1, stderr)
        payload = json.loads(stdout)
        self.assertFalse(payload["ok"])
        self.assertIn("helper", payload["error"]["message"])
        self.assertIn("failed to compile", payload["error"]["message"])

    def test_check_recurses_into_graph_node_subgraphs(self) -> None:
        (self.root / "broken.py").write_text(
            "import brokenhelper\ndef broken():\n    return brokenhelper.run()\n",
            encoding="utf-8",
        )
        (self.root / "brokenhelper.py").write_text(
            "def run(:\n    pass\n", encoding="utf-8"
        )
        self.write_catalog(
            {
                "broken": {
                    "language": "python",
                    "languageVersion": "3.14",
                    "script": "broken.py",
                    "files": ["brokenhelper.py"],
                    "exec": {"in": 1, "out": 1},
                    "inputs": [],
                    "outputs": [],
                },
                "wrapper": {
                    "kind": "graph",
                    "graph": "inner.excalidraw",
                    "exec": {"in": 1, "out": 1},
                    "inputs": [],
                    "outputs": [],
                },
            }
        )
        self.write_graph(
            "inner.excalidraw",
            [
                BNode("start", "start", 0, 0, [BPin("is-exec", "diamond", "output")]),
                BNode(
                    "broken",
                    "broken",
                    300,
                    0,
                    [
                        BPin("i-exec", "diamond", "input"),
                        BPin("i-out", "diamond", "output"),
                    ],
                ),
                BNode(
                    "ret",
                    "return",
                    600,
                    0,
                    [BPin("r-exec", "diamond", "input")],
                ),
            ],
            [("is-exec", "i-exec"), ("i-out", "r-exec")],
        )
        outer = self.write_graph(
            "outer.excalidraw",
            [
                BNode("start", "start", 0, 0, [BPin("os-exec", "diamond", "output")]),
                BNode(
                    "wrapper",
                    "wrapper",
                    300,
                    0,
                    [
                        BPin("ow-in", "diamond", "input"),
                        BPin("ow-out", "diamond", "output"),
                    ],
                ),
            ],
            [("os-exec", "ow-in")],
        )
        code, stdout, stderr = run_cli(
            ["check", str(outer), "--root", str(self.root), "--json"]
        )
        self.assertEqual(code, 1, stderr + stdout)
        payload = json.loads(stdout)
        self.assertFalse(payload["ok"])
        self.assertEqual(payload["failed"], 1)
        self.assertEqual(payload["error"]["nodeName"], "broken")

    def test_check_reports_rust_compile_failure(self) -> None:
        import os

        cache = self.root / "rust-cache"
        previous = os.environ.get("SABER_RUST_CACHE")
        os.environ["SABER_RUST_CACHE"] = str(cache)
        try:
            (self.root / "bad.rs").write_text(
                "pub fn bad() -> i64 { let x: i64 = \"no\"; x }\n",
                encoding="utf-8",
            )
            self.write_catalog(
                {
                    "bad": {
                        "language": "rust",
                        "languageVersion": "1.99",
                        "script": "bad.rs",
                        "exec": {"in": 1, "out": 1},
                        "inputs": [],
                        "outputs": [],
                    }
                }
            )
            graph = self.write_graph(
                "rust_flow.excalidraw",
                [
                    BNode("start", "start", 0, 0, [BPin("s-exec", "diamond", "output")]),
                    BNode(
                        "bad",
                        "bad",
                        300,
                        0,
                        [
                            BPin("b-in", "diamond", "input"),
                            BPin("b-out", "diamond", "output"),
                        ],
                    ),
                ],
                [("s-exec", "b-in")],
            )
            code, stdout, stderr = run_cli(
                ["check", str(graph), "--root", str(self.root), "--json"]
            )
            self.assertEqual(code, 1, stderr)
            payload = json.loads(stdout)
            self.assertFalse(payload["ok"])
            self.assertEqual(payload["failed"], 1)
            self.assertEqual(payload["nodes"][0]["language"], "rust")
            self.assertIn("failed to compile Rust script", payload["error"]["message"])
        finally:
            if previous is None:
                os.environ.pop("SABER_RUST_CACHE", None)
            else:
                os.environ["SABER_RUST_CACHE"] = previous

    def test_check_node_cli_compiles_single_catalog_node_with_helpers(self) -> None:
        (self.root / "ok.py").write_text(
            "def ok() -> int:\n    return 1\n", encoding="utf-8"
        )
        (self.root / "helper.py").write_text(
            "def broken(:\n    pass\n", encoding="utf-8"
        )
        (self.root / "uses.py").write_text(
            "import helper\ndef uses() -> int:\n    return 1\n",
            encoding="utf-8",
        )
        self.write_catalog(
            {
                "ok": {
                    "language": "python",
                    "languageVersion": "3.14",
                    "script": "ok.py",
                    "exec": {"in": 0, "out": 0},
                    "inputs": [],
                    "outputs": [{"name": "result", "type": "int"}],
                },
                "uses": {
                    "language": "python",
                    "languageVersion": "3.14",
                    "script": "uses.py",
                    "files": ["helper.py"],
                    "exec": {"in": 0, "out": 0},
                    "inputs": [],
                    "outputs": [{"name": "result", "type": "int"}],
                },
                "ignoredInvalidSibling": {
                    "language": "ruby",
                    "languageVersion": "3.4",
                    "script": "ok.py",
                    "exec": {"in": 0, "out": 0},
                    "inputs": [],
                    "outputs": [],
                },
            }
        )
        catalog = str(self.root / ".saber")

        code, stdout, stderr = run_cli(
            ["check-node", catalog, "--node", "ok", "--json"]
        )
        self.assertEqual(code, 0, stderr)
        payload = json.loads(stdout)
        self.assertTrue(payload["ok"])
        self.assertEqual(payload["status"], "ok")
        self.assertEqual(payload["artifactKind"], "python-code")
        self.assertTrue(payload["cacheKey"].startswith("py:"))

        code, stdout, stderr = run_cli(
            ["check-node", catalog, "--node", "uses", "--json"]
        )
        self.assertEqual(code, 1, stderr)
        payload = json.loads(stdout)
        self.assertFalse(payload["ok"])
        self.assertEqual(payload["status"], "error")
        self.assertIn("failed to compile Python helper file", payload["message"])

        code, stdout, stderr = run_cli(
            ["check-node", catalog, "--node", "ok"]
        )
        self.assertEqual(code, 0, stderr)
        self.assertIn("Node check passed", stdout)

    def test_compile_script_node_interface_distinguishes_contracts(self) -> None:
        script = self.root / "ops.py"
        script.write_text(
            "def one(x):\n    return x\n\ndef two(x):\n    return x\n",
            encoding="utf-8",
        )
        one = NodeSpec(
            name="one",
            language="python",
            language_version="3.14",
            script=script,
            exec=ExecSpec(1, 1),
            inputs=(PinSpec("x", "int"),),
            outputs=(PinSpec("result", "int"),),
        )
        two = NodeSpec(
            name="two",
            language="python",
            language_version="3.14",
            script=script,
            exec=ExecSpec(1, 1),
            inputs=(PinSpec("x", "string"),),
            outputs=(PinSpec("result", "string"),),
        )
        first = compile_script_node(one)
        second = compile_script_node(two)
        self.assertEqual(first.artifact_kind, "python-code")
        self.assertEqual(second.artifact_kind, "python-code")
        self.assertNotEqual(first.cache_key, second.cache_key)


if __name__ == "__main__":
    unittest.main()
