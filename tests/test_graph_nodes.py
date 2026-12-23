from __future__ import annotations

import io
import json
import tempfile
import unittest
from contextlib import redirect_stderr, redirect_stdout
from pathlib import Path

from saber_foundry.bind import bind_graph
from saber_foundry.catalog import (
    CatalogError,
    NodeKind,
    PinSpec,
    load_catalog,
)
from saber_foundry.cli import main
from saber_foundry.extract import extract_graph
from saber_foundry.resolver import resolve_graph_dependencies
from saber_foundry.scene import parse_scene

from tests.graph_builder import BNode, BPin, build_excalidraw

REPO_ROOT = Path(__file__).resolve().parent.parent


def write_catalog(root: Path, nodes: dict) -> None:
    (root / ".saber").write_text(json.dumps({"nodes": nodes}), encoding="utf-8")


def script_node(
    script: str = "code.py",
    *,
    exec_in: int = 0,
    exec_out: int = 0,
    inputs: list[dict] | None = None,
    outputs: list[dict] | None = None,
    error: dict | None = None,
) -> dict:
    data = {
        "language": "python",
        "languageVersion": "3.14",
        "script": script,
        "exec": {"in": exec_in, "out": exec_out},
        "inputs": inputs or [],
        "outputs": outputs or [],
    }
    if error is not None:
        data["error"] = error
    return data


def graph_node(
    graph: str,
    *,
    exec_in: int = 1,
    exec_out: int = 1,
    inputs: list[dict] | None = None,
    outputs: list[dict] | None = None,
    error: dict | None = None,
) -> dict:
    data = {
        "kind": "graph",
        "graph": graph,
        "exec": {"in": exec_in, "out": exec_out},
        "inputs": inputs or [],
        "outputs": outputs or [],
    }
    if error is not None:
        data["error"] = error
    return data


def spatial_from(built: dict):
    extraction = extract_graph(parse_scene(built))
    assert extraction.ok and extraction.graph is not None, extraction.diagnostics
    return extraction.graph


def write_graph(path: Path, built: dict) -> None:
    path.write_text(json.dumps(built), encoding="utf-8")


def identity_inner_graph() -> dict:
    return build_excalidraw(
        [
            BNode(
                "start",
                "start",
                0,
                0,
                [
                    BPin("start-exec", "diamond", "output"),
                    BPin("start-x", "ellipse", "output", "x"),
                ],
            ),
            BNode(
                "ret",
                "return",
                360,
                0,
                [
                    BPin("ret-exec", "diamond", "input"),
                    BPin("ret-result", "ellipse", "input", "result"),
                ],
            ),
        ],
        [
            ("start-exec", "ret-exec"),
            ("start-x", "ret-result"),
        ],
    )


class GraphCatalogTest(unittest.TestCase):
    def setUp(self) -> None:
        self._tmp = tempfile.TemporaryDirectory()
        self.root = Path(self._tmp.name)
        (self.root / "inner.excalidraw").write_text("{}", encoding="utf-8")

    def tearDown(self) -> None:
        self._tmp.cleanup()

    def write_nodes(self, nodes: dict) -> Path:
        write_catalog(self.root, nodes)
        return self.root / ".saber"

    def test_control_graph_node_metadata_loads(self) -> None:
        path = self.write_nodes(
            {
                "compute": graph_node(
                    "inner.excalidraw",
                    exec_in=1,
                    exec_out=1,
                    inputs=[{"name": "x", "type": "int"}],
                    outputs=[{"name": "result", "type": "int"}],
                    error={"name": "error", "type": "string"},
                )
            }
        )
        catalog = load_catalog(path)
        spec = catalog.nodes["compute"]
        self.assertEqual(spec.kind, NodeKind.GRAPH)
        self.assertTrue(spec.is_graph)
        self.assertEqual(spec.graph, (self.root / "inner.excalidraw").resolve())
        self.assertIsNone(spec.script)
        self.assertIsNone(spec.language)
        self.assertEqual(spec.error, PinSpec("error", "string"))

    def test_pure_graph_node_metadata_loads(self) -> None:
        path = self.write_nodes(
            {
                "double": graph_node(
                    "inner.excalidraw",
                    exec_in=0,
                    exec_out=0,
                    inputs=[{"name": "x", "type": "int"}],
                    outputs=[{"name": "y", "type": "int"}],
                )
            }
        )
        spec = load_catalog(path).nodes["double"]
        self.assertEqual(spec.kind, NodeKind.GRAPH)
        self.assertEqual(spec.exec.inputs, 0)
        self.assertEqual(spec.exec.outputs, 0)

    def test_control_graph_may_have_zero_inputs_and_outputs(self) -> None:
        path = self.write_nodes({"noop": graph_node("inner.excalidraw")})
        spec = load_catalog(path).nodes["noop"]
        self.assertEqual(spec.kind, NodeKind.GRAPH)
        self.assertEqual(spec.exec.inputs, 1)
        self.assertEqual(spec.exec.outputs, 1)
        self.assertEqual(spec.inputs, ())
        self.assertEqual(spec.outputs, ())

    def test_graph_exec_must_be_pure_or_control(self) -> None:
        path = self.write_nodes(
            {
                "bad": graph_node(
                    "inner.excalidraw",
                    exec_in=1,
                    exec_out=0,
                    outputs=[{"name": "y", "type": "int"}],
                )
            }
        )
        with self.assertRaisesRegex(CatalogError, "0/0 \\(pure\\) or 1/1 \\(control\\)"):
            load_catalog(path)

    def test_pure_graph_requires_output(self) -> None:
        path = self.write_nodes(
            {"bad": graph_node("inner.excalidraw", exec_in=0, exec_out=0)}
        )
        with self.assertRaisesRegex(CatalogError, "pure graph nodes require at least one output"):
            load_catalog(path)

    def test_pure_graph_cannot_declare_error_pins(self) -> None:
        path = self.write_nodes(
            {
                "bad": graph_node(
                    "inner.excalidraw",
                    exec_in=0,
                    exec_out=0,
                    outputs=[{"name": "y", "type": "int"}],
                    error={"name": "error", "type": "string"},
                )
            }
        )
        with self.assertRaisesRegex(CatalogError, "requires at least one normal exec pin"):
            load_catalog(path)

    def test_graph_path_must_be_relative_excalidraw_and_exist(self) -> None:
        for value, regex in (
            (str((self.root / "inner.excalidraw").resolve()), "must be a relative path"),
            ("missing.excalidraw", "graph file not found"),
            ("inner.txt", "must point to an .excalidraw file"),
        ):
            with self.subTest(value=value):
                if value == "inner.txt":
                    (self.root / "inner.txt").write_text("{}", encoding="utf-8")
                path = self.write_nodes({"bad": graph_node(value)})
                with self.assertRaisesRegex(CatalogError, regex):
                    load_catalog(path)

    def test_return_is_reserved(self) -> None:
        (self.root / "code.py").write_text("def return_node():\n    pass\n", encoding="utf-8")
        path = self.write_nodes({"return": script_node()})
        with self.assertRaisesRegex(CatalogError, "reserved for a built-in node"):
            load_catalog(path)


class ResolverTest(unittest.TestCase):
    def setUp(self) -> None:
        self._tmp = tempfile.TemporaryDirectory()
        self.root = Path(self._tmp.name)

    def tearDown(self) -> None:
        self._tmp.cleanup()

    def test_only_referenced_nodes_are_resolved(self) -> None:
        (self.root / "good.py").write_text("def good():\n    pass\n", encoding="utf-8")
        (self.root / "bad.py").write_text("def bad(:\n", encoding="utf-8")
        write_catalog(
            self.root,
            {
                "good": script_node("good.py", exec_in=1, exec_out=1),
                "bad": script_node("bad.py", exec_in=1, exec_out=1),
            },
        )
        # An unrelated malformed catalog is skipped by the index.
        broken_dir = self.root / "broken"
        broken_dir.mkdir()
        (broken_dir / ".saber").write_text("{not json", encoding="utf-8")

        outer = build_excalidraw([BNode("n1", "good", 0, 0)], [])
        resolved = resolve_graph_dependencies(spatial_from(outer), self.root)
        self.assertEqual(set(resolved.nodes), {"good"})
        self.assertEqual(resolved.subgraphs, {})

        bad_outer = build_excalidraw([BNode("n1", "bad", 0, 0)], [])
        with self.assertRaisesRegex(CatalogError, "Python syntax error"):
            resolve_graph_dependencies(spatial_from(bad_outer), self.root)

    def test_graph_node_resolves_inner_graph_contract(self) -> None:
        write_graph(self.root / "inner.excalidraw", identity_inner_graph())
        write_catalog(
            self.root,
            {
                "identity": graph_node(
                    "inner.excalidraw",
                    exec_in=0,
                    exec_out=0,
                    inputs=[{"name": "x", "type": "int"}],
                    outputs=[{"name": "result", "type": "int"}],
                )
            },
        )
        outer = build_excalidraw([BNode("n1", "identity", 0, 0)], [])
        resolved = resolve_graph_dependencies(spatial_from(outer), self.root)
        self.assertEqual(set(resolved.nodes), {"identity"})
        self.assertEqual(set(resolved.subgraphs), {"identity"})

        subgraph = resolved.subgraphs["identity"]
        start = next(node for node in subgraph.nodes if node.is_start)
        self.assertEqual(len(start.data_outputs), 1)
        self.assertEqual(start.data_outputs[0].name, "x")
        self.assertEqual(start.data_outputs[0].type, "int")
        returns = [node for node in subgraph.nodes if node.is_return]
        self.assertEqual(len(returns), 1)
        self.assertEqual(len(returns[0].data_inputs), 1)
        self.assertEqual(returns[0].data_inputs[0].name, "result")

    def test_graph_node_inner_signature_is_validated(self) -> None:
        write_graph(self.root / "inner.excalidraw", identity_inner_graph())
        write_catalog(
            self.root,
            {
                "identity": graph_node(
                    "inner.excalidraw",
                    exec_in=0,
                    exec_out=0,
                    inputs=[{"name": "wrong_name", "type": "int"}],
                    outputs=[{"name": "result", "type": "int"}],
                )
            },
        )
        outer = build_excalidraw([BNode("n1", "identity", 0, 0)], [])
        with self.assertRaisesRegex(CatalogError, "data-label-mismatch"):
            resolve_graph_dependencies(spatial_from(outer), self.root)

    def test_graph_node_accepts_typed_start_labels_but_checks_types(self) -> None:
        typed = build_excalidraw(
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
                    "ret",
                    "return",
                    360,
                    0,
                    [
                        BPin("ret-exec", "diamond", "input"),
                        BPin("ret-result", "ellipse", "input", "result"),
                    ],
                ),
            ],
            [("start-exec", "ret-exec"), ("start-x", "ret-result")],
        )
        write_graph(self.root / "typed.excalidraw", typed)
        write_catalog(
            self.root,
            {
                "identity": graph_node(
                    "typed.excalidraw",
                    exec_in=0,
                    exec_out=0,
                    inputs=[{"name": "x", "type": "int"}],
                    outputs=[{"name": "result", "type": "int"}],
                )
            },
        )
        outer = build_excalidraw([BNode("n1", "identity", 0, 0)], [])
        resolved = resolve_graph_dependencies(spatial_from(outer), self.root)
        self.assertIn("identity", resolved.subgraphs)

        write_catalog(
            self.root,
            {
                "identity": graph_node(
                    "typed.excalidraw",
                    exec_in=0,
                    exec_out=0,
                    inputs=[{"name": "x", "type": "string"}],
                    outputs=[{"name": "result", "type": "int"}],
                )
            },
        )
        with self.assertRaisesRegex(CatalogError, "start-input-type-mismatch"):
            resolve_graph_dependencies(spatial_from(outer), self.root)

    def test_graph_node_accepts_typed_return_labels_but_checks_types(self) -> None:
        typed = build_excalidraw(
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
                    "ret",
                    "return",
                    360,
                    0,
                    [
                        BPin("ret-exec", "diamond", "input"),
                        BPin("ret-result", "ellipse", "input", "result: int"),
                    ],
                ),
            ],
            [("start-exec", "ret-exec"), ("start-x", "ret-result")],
        )
        write_graph(self.root / "typed-return.excalidraw", typed)
        write_catalog(
            self.root,
            {
                "identity": graph_node(
                    "typed-return.excalidraw",
                    exec_in=0,
                    exec_out=0,
                    inputs=[{"name": "x", "type": "int"}],
                    outputs=[{"name": "result", "type": "int"}],
                )
            },
        )
        outer = build_excalidraw([BNode("n1", "identity", 0, 0)], [])
        resolved = resolve_graph_dependencies(spatial_from(outer), self.root)
        self.assertIn("identity", resolved.subgraphs)

        write_catalog(
            self.root,
            {
                "identity": graph_node(
                    "typed-return.excalidraw",
                    exec_in=0,
                    exec_out=0,
                    inputs=[{"name": "x", "type": "int"}],
                    outputs=[{"name": "result", "type": "string"}],
                )
            },
        )
        with self.assertRaisesRegex(CatalogError, "return-output-type-mismatch"):
            resolve_graph_dependencies(spatial_from(outer), self.root)

    def test_graph_node_requires_return(self) -> None:
        start_only = build_excalidraw(
            [BNode("start", "start", 0, 0, [BPin("start-exec", "diamond", "output")])],
            [],
        )
        write_graph(self.root / "start_only.excalidraw", start_only)
        write_catalog(
            self.root,
            {"noop": graph_node("start_only.excalidraw", exec_in=1, exec_out=1)},
        )
        outer = build_excalidraw([BNode("n1", "noop", 0, 0)], [])
        with self.assertRaisesRegex(CatalogError, "return-missing"):
            resolve_graph_dependencies(spatial_from(outer), self.root)

    def test_graph_node_cycle_is_rejected(self) -> None:
        a = build_excalidraw([BNode("a-b", "node_b", 0, 0)], [])
        b = build_excalidraw([BNode("b-a", "node_a", 0, 0)], [])
        write_graph(self.root / "a.excalidraw", a)
        write_graph(self.root / "b.excalidraw", b)
        write_catalog(
            self.root,
            {
                "node_a": graph_node("a.excalidraw"),
                "node_b": graph_node("b.excalidraw"),
            },
        )
        outer = build_excalidraw([BNode("n1", "node_a", 0, 0)], [])
        with self.assertRaisesRegex(
            CatalogError, "graph-node-cycle: graph node cycle detected: node_a -> node_b -> node_a"
        ):
            resolve_graph_dependencies(spatial_from(outer), self.root)

    def test_graph_node_requires_resolved_subgraph_when_binding_directly(self) -> None:
        write_graph(self.root / "inner.excalidraw", identity_inner_graph())
        write_catalog(
            self.root,
            {
                "identity": graph_node(
                    "inner.excalidraw",
                    exec_in=0,
                    exec_out=0,
                    inputs=[{"name": "x", "type": "int"}],
                    outputs=[{"name": "result", "type": "int"}],
                )
            },
        )
        spec = load_catalog(self.root / ".saber").nodes["identity"]
        outer = build_excalidraw(
            [
                BNode(
                    "start",
                    "start",
                    0,
                    0,
                    [BPin("start-exec", "diamond", "output")],
                ),
                BNode(
                    "identity-node",
                    "identity",
                    360,
                    0,
                    [
                        BPin("id-x", "ellipse", "input", "x"),
                        BPin("id-result", "ellipse", "output", "result"),
                    ],
                ),
            ],
            [],
        )
        result = bind_graph(spatial_from(outer), {"identity": spec})
        self.assertEqual([diag.code for diag in result.diagnostics], ["graph-node-unresolved"])


class GraphNodeCliTest(unittest.TestCase):
    def setUp(self) -> None:
        self._tmp = tempfile.TemporaryDirectory()
        self.root = Path(self._tmp.name)
        (self.root / "code.py").write_text(
            "def source() -> int:\n"
            "    return 41\n\n"
            "def increment(x: int) -> int:\n"
            "    return x + 1\n\n"
            "def print(value: int) -> None:\n"
            "    import builtins\n"
            "    builtins.print(value)\n\n"
            "def is_positive(x: int) -> bool:\n"
            "    return x > 0\n\n"
            "def is_negative(x: int) -> bool:\n"
            "    return x < 0\n",
            encoding="utf-8",
        )
        write_graph(self.root / "inner_increment.excalidraw", self.inner_increment())
        write_graph(self.root / "inner_choose.excalidraw", self.inner_choose())
        write_catalog(
            self.root,
            {
                "source": script_node(
                    "code.py",
                    exec_in=0,
                    exec_out=0,
                    outputs=[{"name": "value", "type": "int"}],
                ),
                "increment": script_node(
                    "code.py",
                    exec_in=1,
                    exec_out=1,
                    inputs=[{"name": "x", "type": "int"}],
                    outputs=[{"name": "result", "type": "int"}],
                ),
                "print": script_node(
                    "code.py",
                    exec_in=1,
                    exec_out=1,
                    inputs=[{"name": "value", "type": "int"}],
                ),
                "is_positive": script_node(
                    "code.py",
                    exec_in=0,
                    exec_out=0,
                    inputs=[{"name": "x", "type": "int"}],
                    outputs=[{"name": "result", "type": "bool"}],
                ),
                "is_negative": script_node(
                    "code.py",
                    exec_in=0,
                    exec_out=0,
                    inputs=[{"name": "x", "type": "int"}],
                    outputs=[{"name": "result", "type": "bool"}],
                ),
                "pure_increment": graph_node(
                    "inner_increment.excalidraw",
                    exec_in=0,
                    exec_out=0,
                    inputs=[{"name": "x", "type": "int"}],
                    outputs=[{"name": "result", "type": "int"}],
                ),
                "exec_increment": graph_node(
                    "inner_increment.excalidraw",
                    exec_in=1,
                    exec_out=1,
                    inputs=[{"name": "x", "type": "int"}],
                    outputs=[{"name": "result", "type": "int"}],
                ),
                "choose": graph_node(
                    "inner_choose.excalidraw",
                    exec_in=0,
                    exec_out=0,
                    inputs=[{"name": "condition", "type": "bool"}],
                    outputs=[{"name": "result", "type": "int"}],
                ),
            },
        )

    def tearDown(self) -> None:
        self._tmp.cleanup()

    def inner_increment(self) -> dict:
        return build_excalidraw(
            [
                BNode(
                    "start",
                    "start",
                    0,
                    0,
                    [
                        BPin("start-exec", "diamond", "output"),
                        BPin("start-x", "ellipse", "output", "x"),
                    ],
                ),
                BNode(
                    "inc",
                    "increment",
                    360,
                    0,
                    [
                        BPin("inc-exec-in", "diamond", "input"),
                        BPin("inc-x", "ellipse", "input", "x"),
                        BPin("inc-exec-out", "diamond", "output"),
                        BPin("inc-result", "ellipse", "output", "result"),
                    ],
                ),
                BNode(
                    "ret",
                    "return",
                    720,
                    0,
                    [
                        BPin("ret-exec", "diamond", "input"),
                        BPin("ret-result", "ellipse", "input", "result"),
                    ],
                ),
            ],
            [
                ("start-exec", "inc-exec-in"),
                ("inc-exec-out", "ret-exec"),
                ("start-x", "inc-x"),
                ("inc-result", "ret-result"),
            ],
        )

    def inner_choose(self) -> dict:
        return build_excalidraw(
            [
                BNode(
                    "start",
                    "start",
                    0,
                    0,
                    [
                        BPin("start-exec", "diamond", "output"),
                        BPin("start-condition", "ellipse", "output", "condition"),
                    ],
                ),
                BNode(
                    "source",
                    "source",
                    360,
                    0,
                    [BPin("source-value", "ellipse", "output", "value")],
                ),
                BNode(
                    "branch",
                    "branch",
                    720,
                    0,
                    [
                        BPin("branch-exec-in", "diamond", "input"),
                        BPin("branch-condition", "ellipse", "input", "condition"),
                        BPin("branch-true", "diamond", "output"),
                        BPin("branch-false", "diamond", "output"),
                    ],
                ),
                BNode(
                    "increment",
                    "increment",
                    1080,
                    0,
                    [
                        BPin("inc-exec-in", "diamond", "input"),
                        BPin("inc-x", "ellipse", "input", "x"),
                        BPin("inc-exec-out", "diamond", "output"),
                        BPin("inc-result", "ellipse", "output", "result"),
                    ],
                ),
                BNode(
                    "return_true",
                    "return",
                    1440,
                    0,
                    [
                        BPin("ret-true-exec", "diamond", "input"),
                        BPin("ret-true-result", "ellipse", "input", "result"),
                    ],
                ),
                BNode(
                    "return_false",
                    "return",
                    1440,
                    240,
                    [
                        BPin("ret-false-exec", "diamond", "input"),
                        BPin("ret-false-result", "ellipse", "input", "result"),
                    ],
                ),
            ],
            [
                ("start-exec", "branch-exec-in"),
                ("start-condition", "branch-condition"),
                ("branch-true", "inc-exec-in"),
                ("branch-false", "ret-false-exec"),
                ("inc-exec-out", "ret-true-exec"),
                ("source-value", "inc-x"),
                ("inc-result", "ret-true-result"),
                ("source-value", "ret-false-result"),
            ],
        )

    def run_cli(self, graph_path: Path) -> tuple[int, str, str]:
        stdout = io.StringIO()
        stderr = io.StringIO()
        with redirect_stdout(stdout), redirect_stderr(stderr):
            code = main(
                ["run", str(graph_path), "--root", str(self.root)]
            )
        return code, stdout.getvalue(), stderr.getvalue()

    def test_pure_graph_node_runs_through_cli(self) -> None:
        outer = build_excalidraw(
            [
                BNode(
                    "start",
                    "start",
                    0,
                    0,
                    [BPin("start-exec", "diamond", "output")],
                ),
                BNode(
                    "source",
                    "source",
                    360,
                    0,
                    [BPin("source-value", "ellipse", "output", "value")],
                ),
                BNode(
                    "calc",
                    "pure_increment",
                    720,
                    0,
                    [
                        BPin("calc-x", "ellipse", "input", "x"),
                        BPin("calc-result", "ellipse", "output", "result"),
                    ],
                ),
                BNode(
                    "print",
                    "print",
                    1080,
                    0,
                    [
                        BPin("print-exec-in", "diamond", "input"),
                        BPin("print-exec-out", "diamond", "output"),
                        BPin("print-value", "ellipse", "input", "value"),
                    ],
                ),
            ],
            [
                ("start-exec", "print-exec-in"),
                ("source-value", "calc-x"),
                ("calc-result", "print-value"),
            ],
        )
        outer_path = self.root / "outer_pure.excalidraw"
        write_graph(outer_path, outer)
        code, stdout, stderr = self.run_cli(outer_path)
        self.assertEqual(code, 0, stderr)
        self.assertEqual(stdout, "42\n")
        self.assertEqual(stderr, "")

    def test_exec_graph_node_runs_through_cli(self) -> None:
        outer = build_excalidraw(
            [
                BNode(
                    "start",
                    "start",
                    0,
                    0,
                    [BPin("start-exec", "diamond", "output")],
                ),
                BNode(
                    "source",
                    "source",
                    360,
                    0,
                    [BPin("source-value", "ellipse", "output", "value")],
                ),
                BNode(
                    "calc",
                    "exec_increment",
                    720,
                    0,
                    [
                        BPin("calc-exec-in", "diamond", "input"),
                        BPin("calc-x", "ellipse", "input", "x"),
                        BPin("calc-exec-out", "diamond", "output"),
                        BPin("calc-result", "ellipse", "output", "result"),
                    ],
                ),
                BNode(
                    "print",
                    "print",
                    1080,
                    0,
                    [
                        BPin("print-exec-in", "diamond", "input"),
                        BPin("print-exec-out", "diamond", "output"),
                        BPin("print-value", "ellipse", "input", "value"),
                    ],
                ),
            ],
            [
                ("start-exec", "calc-exec-in"),
                ("source-value", "calc-x"),
                ("calc-exec-out", "print-exec-in"),
                ("calc-result", "print-value"),
            ],
        )
        outer_path = self.root / "outer_exec.excalidraw"
        write_graph(outer_path, outer)
        code, stdout, stderr = self.run_cli(outer_path)
        self.assertEqual(code, 0, stderr)
        self.assertEqual(stdout, "42\n")
        self.assertEqual(stderr, "")


    def test_pure_graph_node_multiple_returns_with_branch(self) -> None:
        for predicate, expected in (("is_positive", "42\n"), ("is_negative", "41\n")):
            with self.subTest(predicate=predicate):
                outer = build_excalidraw(
                    [
                        BNode(
                            "start",
                            "start",
                            0,
                            0,
                            [BPin("start-exec", "diamond", "output")],
                        ),
                        BNode(
                            "source",
                            "source",
                            360,
                            0,
                            [BPin("source-value", "ellipse", "output", "value")],
                        ),
                        BNode(
                            "pred",
                            predicate,
                            720,
                            0,
                            [
                                BPin("pred-x", "ellipse", "input", "x"),
                                BPin("pred-result", "ellipse", "output", "result"),
                            ],
                        ),
                        BNode(
                            "choose",
                            "choose",
                            1080,
                            0,
                            [
                                BPin("choose-condition", "ellipse", "input", "condition"),
                                BPin("choose-result", "ellipse", "output", "result"),
                            ],
                        ),
                        BNode(
                            "print",
                            "print",
                            1440,
                            0,
                            [
                                BPin("print-exec-in", "diamond", "input"),
                                BPin("print-exec-out", "diamond", "output"),
                                BPin("print-value", "ellipse", "input", "value"),
                            ],
                        ),
                    ],
                    [
                        ("start-exec", "print-exec-in"),
                        ("source-value", "pred-x"),
                        ("pred-result", "choose-condition"),
                        ("choose-result", "print-value"),
                    ],
                )
                outer_path = self.root / f"outer_{predicate}.excalidraw"
                write_graph(outer_path, outer)
                code, stdout, stderr = self.run_cli(outer_path)
                self.assertEqual(code, 0, stderr)
                self.assertEqual(stdout, expected)
                self.assertEqual(stderr, "")


if __name__ == "__main__":
    unittest.main()
