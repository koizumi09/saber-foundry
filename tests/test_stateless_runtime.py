from __future__ import annotations

import tempfile
import unittest
from pathlib import Path

from saber_foundry.bind import bind_graph
from saber_foundry.catalog import ExecSpec, NodeSpec, PinSpec
from saber_foundry.execution import (
    StatelessExecutionError,
    run_stateless_graph,
)
from saber_foundry.extract import extract_graph
from saber_foundry.scene import parse_scene

from tests.graph_builder import BNode, BPin, build_excalidraw


def python_spec(
    root: Path,
    name: str,
    source: str,
    *,
    inputs: tuple[PinSpec, ...] = (),
    outputs: tuple[PinSpec, ...] = (),
    exec_in: int = 0,
    exec_out: int = 0,
) -> NodeSpec:
    script = root / f"{name}.py"
    script.write_text(source, encoding="utf-8")
    return NodeSpec(
        name=name,
        language="python",
        language_version="3.14",
        script=script,
        exec=ExecSpec(exec_in, exec_out),
        inputs=inputs,
        outputs=outputs,
    )


def bind_built(nodes: list[BNode], wires: list[tuple[str, str]], catalog: dict[str, NodeSpec]):
    scene = parse_scene(build_excalidraw(nodes, wires))
    extraction = extract_graph(scene)
    assert extraction.graph is not None, extraction.diagnostics
    binding = bind_graph(extraction.graph, catalog)
    assert binding.graph is not None, binding.diagnostics
    return binding.graph


class StatelessInterpreterTest(unittest.TestCase):
    def setUp(self) -> None:
        self._tmp = tempfile.TemporaryDirectory()
        self.root = Path(self._tmp.name)

    def tearDown(self) -> None:
        self._tmp.cleanup()

    def test_start_node_return_executes_script_node_at_boundary(self) -> None:
        spec = python_spec(
            self.root,
            "increment",
            "def increment(x: int) -> int:\n"
            "    return x + 1\n",
            inputs=(PinSpec("x", "int"),),
            outputs=(PinSpec("result", "int"),),
            exec_in=1,
            exec_out=1,
        )
        graph = bind_built(
            [
                BNode(
                    "start",
                    "start",
                    0,
                    0,
                    [
                        BPin("s-exec", "diamond", "output"),
                        BPin("s-x", "ellipse", "output", "x: int"),
                    ],
                ),
                BNode(
                    "inc",
                    "increment",
                    300,
                    0,
                    [
                        BPin("i-exi", "diamond", "input"),
                        BPin("i-x", "ellipse", "input", "x"),
                        BPin("i-exo", "diamond", "output"),
                        BPin("i-out", "ellipse", "output", "result"),
                    ],
                ),
                BNode(
                    "ret",
                    "return",
                    600,
                    0,
                    [
                        BPin("r-ex", "diamond", "input"),
                        BPin("r-out", "ellipse", "input", "result: int"),
                    ],
                ),
            ],
            [
                ("s-exec", "i-exi"),
                ("i-exo", "r-ex"),
                ("s-x", "i-x"),
                ("i-out", "r-out"),
            ],
            {"increment": spec},
        )
        result = run_stateless_graph(graph, (41,))
        self.assertEqual(result.output_names, ("result",))
        self.assertEqual(result.outputs, (42,))
        self.assertEqual(
            [(record.node_name, record.inputs, record.outputs) for record in result.records],
            [("increment", (41,), (42,))],
        )

    def test_start_to_return_identity(self) -> None:
        graph = bind_built(
            [
                BNode(
                    "start",
                    "start",
                    0,
                    0,
                    [
                        BPin("s-exec", "diamond", "output"),
                        BPin("s-value", "ellipse", "output", "value: any"),
                    ],
                ),
                BNode(
                    "ret",
                    "return",
                    300,
                    0,
                    [
                        BPin("r-exec", "diamond", "input"),
                        BPin("r-out", "ellipse", "input", "out"),
                    ],
                ),
            ],
            [("s-exec", "r-exec"), ("s-value", "r-out")],
            {},
        )
        result = run_stateless_graph(graph, ({"a": [1, 2]},))
        self.assertEqual(result.outputs, ({"a": [1, 2]},))
        self.assertEqual(result.records, ())

    def test_pure_data_node_is_evaluated_on_demand(self) -> None:
        spec = python_spec(
            self.root,
            "double",
            "def double(x: int) -> int:\n"
            "    return x * 2\n",
            inputs=(PinSpec("x", "int"),),
            outputs=(PinSpec("result", "int"),),
            exec_in=0,
            exec_out=0,
        )
        graph = bind_built(
            [
                BNode(
                    "start",
                    "start",
                    0,
                    0,
                    [
                        BPin("s-exec", "diamond", "output"),
                        BPin("s-x", "ellipse", "output", "x: int"),
                    ],
                ),
                BNode(
                    "double",
                    "double",
                    300,
                    0,
                    [
                        BPin("d-x", "ellipse", "input", "x"),
                        BPin("d-out", "ellipse", "output", "result"),
                    ],
                ),
                BNode(
                    "ret",
                    "return",
                    600,
                    0,
                    [
                        BPin("r-ex", "diamond", "input"),
                        BPin("r-out", "ellipse", "input", "result: int"),
                    ],
                ),
            ],
            [
                ("s-exec", "r-ex"),
                ("s-x", "d-x"),
                ("d-out", "r-out"),
            ],
            {"double": spec},
        )
        result = run_stateless_graph(graph, (21,))
        self.assertEqual(result.outputs, (42,))
        self.assertEqual(
            [(record.node_name, record.inputs, record.outputs) for record in result.records],
            [("double", (21,), (42,))],
        )

    def test_node_failure_is_reported_with_node_context(self) -> None:
        spec = python_spec(
            self.root,
            "fail",
            "def fail(x: int) -> int:\n"
            "    raise ValueError('boom')\n",
            inputs=(PinSpec("x", "int"),),
            outputs=(PinSpec("result", "int"),),
            exec_in=1,
            exec_out=1,
        )
        graph = bind_built(
            [
                BNode(
                    "start",
                    "start",
                    0,
                    0,
                    [
                        BPin("s-exec", "diamond", "output"),
                        BPin("s-x", "ellipse", "output", "x: int"),
                    ],
                ),
                BNode(
                    "fail",
                    "fail",
                    300,
                    0,
                    [
                        BPin("f-exi", "diamond", "input"),
                        BPin("f-x", "ellipse", "input", "x"),
                        BPin("f-exo", "diamond", "output"),
                        BPin("f-out", "ellipse", "output", "result"),
                    ],
                ),
                BNode(
                    "ret",
                    "return",
                    600,
                    0,
                    [
                        BPin("r-ex", "diamond", "input"),
                        BPin("r-out", "ellipse", "input", "result: int"),
                    ],
                ),
            ],
            [
                ("s-exec", "f-exi"),
                ("f-exo", "r-ex"),
                ("s-x", "f-x"),
                ("f-out", "r-out"),
            ],
            {"fail": spec},
        )
        with self.assertRaises(StatelessExecutionError) as caught:
            run_stateless_graph(graph, (1,))
        self.assertEqual(caught.exception.node_id, "fail")
        self.assertEqual(caught.exception.node_name, "fail")
        self.assertEqual(caught.exception.original_type, "ValueError")
        self.assertIn("boom", str(caught.exception))

    def test_max_steps_guard(self) -> None:
        spec = python_spec(
            self.root,
            "increment",
            "def increment(x: int) -> int:\n    return x + 1\n",
            inputs=(PinSpec("x", "int"),),
            outputs=(PinSpec("result", "int"),),
            exec_in=1,
            exec_out=1,
        )
        graph = bind_built(
            [
                BNode(
                    "start",
                    "start",
                    0,
                    0,
                    [BPin("s-exec", "diamond", "output"), BPin("s-x", "ellipse", "output", "x: int")],
                ),
                BNode(
                    "inc",
                    "increment",
                    300,
                    0,
                    [
                        BPin("i-exi", "diamond", "input"),
                        BPin("i-x", "ellipse", "input", "x"),
                        BPin("i-exo", "diamond", "output"),
                        BPin("i-out", "ellipse", "output", "result"),
                    ],
                ),
                BNode(
                    "ret",
                    "return",
                    600,
                    0,
                    [BPin("r-ex", "diamond", "input"), BPin("r-out", "ellipse", "input", "result: int")],
                ),
            ],
            [("s-exec", "i-exi"), ("i-exo", "r-ex"), ("s-x", "i-x"), ("i-out", "r-out")],
            {"increment": spec},
        )
        with self.assertRaisesRegex(StatelessExecutionError, "step limit exceeded"):
            run_stateless_graph(graph, (1,), max_steps=0)


if __name__ == "__main__":
    unittest.main()
