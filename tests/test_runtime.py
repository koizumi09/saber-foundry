from __future__ import annotations

import io
import tempfile
import unittest
from contextlib import redirect_stdout
from dataclasses import replace
from pathlib import Path

from saber_foundry.bind import (
    BoundGraph,
    BoundNode,
    BoundWire,
    DataPinBinding,
    ExecPinBinding,
    bind_graph,
)
from saber_foundry.catalog import ExecSpec, NodeKind, NodeSpec, PinSpec, load_workspace
from saber_foundry.extract import (
    Direction,
    PinKind,
    extract_graph,
)
from saber_foundry.runtime import ExecutionError, run_graph
from saber_foundry.scene import load_scene

REPO_ROOT = Path(__file__).resolve().parent.parent
EXAMPLES = REPO_ROOT / "tests" / "fixtures" / "project"
REFERENCE = EXAMPLES / "reference.excalidraw"


def reference_bound_graph() -> BoundGraph:
    extraction = extract_graph(load_scene(REFERENCE))
    assert extraction.graph is not None, extraction.diagnostics
    binding = bind_graph(extraction.graph, load_workspace(EXAMPLES))
    assert binding.graph is not None, binding.diagnostics
    return binding.graph


def spec(
    name: str,
    *,
    inputs: tuple[PinSpec, ...] = (),
    outputs: tuple[PinSpec, ...] = (),
    exec_in: int = 0,
    exec_out: int = 0,
) -> NodeSpec:
    return NodeSpec(
        name=name,
        language="python",
        language_version="3.14",
        script=Path(f"{name}.py"),
        exec=ExecSpec(inputs=exec_in, outputs=exec_out),
        inputs=inputs,
        outputs=outputs,
    )


def bound_node(
    node_id: str,
    name: str,
    *,
    is_start: bool = False,
    definition: NodeSpec | None = None,
    exec_in: tuple[ExecPinBinding, ...] = (),
    exec_out: tuple[ExecPinBinding, ...] = (),
    data_in: tuple[DataPinBinding, ...] = (),
    data_out: tuple[DataPinBinding, ...] = (),
    subgraph: BoundGraph | None = None,
) -> BoundNode:
    return BoundNode(
        id=node_id,
        name=name,
        is_start=is_start,
        definition=definition,
        direction=Direction.LEFT_TO_RIGHT,
        exec_inputs=exec_in,
        exec_outputs=exec_out,
        data_inputs=data_in,
        data_outputs=data_out,
        subgraph=subgraph,
    )


def bound_wire(
    wire_id: str,
    kind: PinKind,
    source_node_id: str,
    source_pin_id: str,
    source_port: int,
    target_node_id: str,
    target_pin_id: str,
    target_port: int,
    *,
    data_type: str | None = None,
) -> BoundWire:
    return BoundWire(
        id=wire_id,
        kind=kind,
        source_node_id=source_node_id,
        source_pin_id=source_pin_id,
        source_port=source_port,
        target_node_id=target_node_id,
        target_pin_id=target_pin_id,
        target_port=target_port,
        data_type=data_type,
    )


class ReferenceExecutionTest(unittest.TestCase):
    @classmethod
    def setUpClass(cls) -> None:
        cls.graph = reference_bound_graph()

    def test_reference_graph_runs_and_prints_42(self) -> None:
        buffer = io.StringIO()
        with redirect_stdout(buffer):
            result = run_graph(self.graph)

        self.assertEqual(buffer.getvalue(), "42\n")
        self.assertEqual(
            [(record.node_name, record.node_id) for record in result.records],
            [
                ("source", "node-source"),
                ("increment", "node-increment"),
                ("print", "node-print"),
            ],
        )
        self.assertEqual(
            [record.inputs for record in result.records],
            [(), (41,), (42,)],
        )
        self.assertEqual(
            [record.outputs for record in result.records],
            [(41,), (42,), ()],
        )

    def test_unconnected_data_input_fails(self) -> None:
        graph = replace(
            self.graph,
            wires=tuple(wire for wire in self.graph.wires if wire.id != "wire-source-x"),
        )
        with self.assertRaisesRegex(ExecutionError, "is not connected"):
            run_graph(graph)

    def test_exec_node_output_before_trigger_fails(self) -> None:
        wires: list[BoundWire] = []
        for wire in self.graph.wires:
            if wire.id == "wire-increment-print-exec":
                continue
            if wire.id == "wire-start-increment":
                wire = replace(
                    wire,
                    target_node_id="node-print",
                    target_pin_id="pin-print-exec-in",
                    target_port=0,
                )
            wires.append(wire)
        graph = replace(self.graph, wires=tuple(wires))
        with self.assertRaisesRegex(ExecutionError, "before the node was triggered"):
            run_graph(graph)

    def test_pure_data_cycle_fails(self) -> None:
        start = bound_node(
            "start",
            "start",
            is_start=True,
            exec_out=(ExecPinBinding("start-out", 0),),
        )
        a = bound_node(
            "a",
            "a",
            definition=spec(
                "a",
                inputs=(PinSpec("i", "int"),),
                outputs=(PinSpec("o", "int"),),
            ),
            data_in=(DataPinBinding("a-in", "i", 0, "int"),),
            data_out=(DataPinBinding("a-out", "o", 0, "int"),),
        )
        b = bound_node(
            "b",
            "b",
            definition=spec(
                "b",
                inputs=(PinSpec("i", "int"),),
                outputs=(PinSpec("o", "int"),),
            ),
            data_in=(DataPinBinding("b-in", "i", 0, "int"),),
            data_out=(DataPinBinding("b-out", "o", 0, "int"),),
        )
        sink = bound_node(
            "sink",
            "sink",
            definition=spec("sink", inputs=(PinSpec("value", "int"),), exec_in=1),
            exec_in=(ExecPinBinding("sink-in", 0),),
            data_in=(DataPinBinding("sink-value", "value", 0, "int"),),
        )
        wires = (
            bound_wire("w-start", PinKind.EXEC, "start", "start-out", 0, "sink", "sink-in", 0),
            bound_wire("w-a-sink", PinKind.DATA, "a", "a-out", 0, "sink", "sink-value", 0, data_type="int"),
            bound_wire("w-b-a", PinKind.DATA, "b", "b-out", 0, "a", "a-in", 0, data_type="int"),
            bound_wire("w-a-b", PinKind.DATA, "a", "a-out", 0, "b", "b-in", 0, data_type="int"),
        )
        graph = BoundGraph(nodes=(start, a, b, sink), wires=wires)
        with self.assertRaisesRegex(ExecutionError, "pure data cycle detected") as context:
            run_graph(graph)
        self.assertIn("a", str(context.exception))
        self.assertIn("b", str(context.exception))

    def test_top_level_start_input_request_without_value_fails_clearly(self) -> None:
        start = bound_node(
            "start",
            "start",
            is_start=True,
            exec_out=(ExecPinBinding("start-exec", 0),),
            data_out=(DataPinBinding("start-x", "x", 0, "int"),),
        )
        sink = bound_node(
            "sink",
            "sink",
            definition=spec("sink", inputs=(PinSpec("value", "int"),), exec_in=1),
            exec_in=(ExecPinBinding("sink-in", 0),),
            data_in=(DataPinBinding("sink-value", "value", 0, "int"),),
        )
        graph = BoundGraph(
            nodes=(start, sink),
            wires=(
                bound_wire(
                    "w-start", PinKind.EXEC, "start", "start-exec", 0,
                    "sink", "sink-in", 0,
                ),
                bound_wire(
                    "w-data", PinKind.DATA, "start", "start-x", 0,
                    "sink", "sink-value", 0, data_type="int",
                ),
            ),
        )
        with self.assertRaisesRegex(ExecutionError, "no value was supplied"):
            run_graph(graph)

    def test_multiple_exec_outputs_are_not_supported_yet(self) -> None:
        start = bound_node(
            "start",
            "start",
            is_start=True,
            exec_out=(ExecPinBinding("start-out", 0),),
        )
        branch = bound_node(
            "branch",
            "branch",
            definition=spec("branch", exec_in=1, exec_out=2),
            exec_in=(ExecPinBinding("branch-in", 0),),
            exec_out=(
                ExecPinBinding("branch-out-1", 0),
                ExecPinBinding("branch-out-2", 1),
            ),
        )
        wires = (
            bound_wire(
                "w-start", PinKind.EXEC, "start", "start-out", 0, "branch", "branch-in", 0
            ),
        )
        graph = BoundGraph(nodes=(start, branch), wires=wires)
        with self.assertRaisesRegex(ExecutionError, "multiple exec outputs are not supported"):
            run_graph(graph)


class LiteralExecutionTest(unittest.TestCase):
    def test_literal_outputs_its_text_when_pulled(self) -> None:
        with tempfile.TemporaryDirectory() as tmp:
            script = Path(tmp) / "show.py"
            script.write_text(
                "def show(value):\n    print(value)\n", encoding="utf-8"
            )
            start = bound_node(
                "start",
                "start",
                is_start=True,
                exec_out=(ExecPinBinding("start-out", 0),),
            )
            literal = replace(
                bound_node(
                    "lit",
                    "literal",
                    data_out=(DataPinBinding("lit-out", "value", 0, "string"),),
                ),
                literal_value="Hello world",
            )
            sink = bound_node(
                "sink",
                "show",
                definition=NodeSpec(
                    name="show",
                    language="python",
                    language_version="3.14",
                    script=script,
                    exec=ExecSpec(inputs=1, outputs=0),
                    inputs=(PinSpec("value", "string"),),
                    outputs=(),
                ),
                exec_in=(ExecPinBinding("sink-in", 0),),
                data_in=(DataPinBinding("sink-value", "value", 0, "string"),),
            )
            graph = BoundGraph(
                nodes=(start, literal, sink),
                wires=(
                    bound_wire(
                        "w-start", PinKind.EXEC, "start", "start-out", 0,
                        "sink", "sink-in", 0,
                    ),
                    bound_wire(
                        "w-lit", PinKind.DATA, "lit", "lit-out", 0,
                        "sink", "sink-value", 0, data_type="string",
                    ),
                ),
            )
            buffer = io.StringIO()
            with redirect_stdout(buffer):
                result = run_graph(graph)
        self.assertEqual(buffer.getvalue(), "Hello world\n")
        literal_record = next(record for record in result.records if record.node_id == "lit")
        self.assertEqual(literal_record.outputs, ("Hello world",))

    def test_literal_evaluates_python_literal_values(self) -> None:
        with tempfile.TemporaryDirectory() as tmp:
            script = Path(tmp) / "show.py"
            script.write_text(
                "def show(value):\n    print(value)\n", encoding="utf-8"
            )
            start = bound_node(
                "start",
                "start",
                is_start=True,
                exec_out=(ExecPinBinding("start-out", 0),),
            )
            literal = replace(
                bound_node(
                    "lit",
                    "literal",
                    data_out=(DataPinBinding("lit-out", "value", 0, "int"),),
                ),
                literal_value="15",
            )
            sink = bound_node(
                "sink",
                "show",
                definition=NodeSpec(
                    name="show",
                    language="python",
                    language_version="3.14",
                    script=script,
                    exec=ExecSpec(inputs=1, outputs=0),
                    inputs=(PinSpec("value", "int"),),
                    outputs=(),
                ),
                exec_in=(ExecPinBinding("sink-in", 0),),
                data_in=(DataPinBinding("sink-value", "value", 0, "int"),),
            )
            graph = BoundGraph(
                nodes=(start, literal, sink),
                wires=(
                    bound_wire(
                        "w-start", PinKind.EXEC, "start", "start-out", 0,
                        "sink", "sink-in", 0,
                    ),
                    bound_wire(
                        "w-lit", PinKind.DATA, "lit", "lit-out", 0,
                        "sink", "sink-value", 0, data_type="int",
                    ),
                ),
            )
            buffer = io.StringIO()
            with redirect_stdout(buffer):
                result = run_graph(graph)
        self.assertEqual(buffer.getvalue(), "15\n")
        literal_record = next(record for record in result.records if record.node_id == "lit")
        self.assertEqual(literal_record.outputs, (15,))


class BranchExecutionTest(unittest.TestCase):
    def setUp(self) -> None:
        self._tmp = tempfile.TemporaryDirectory()
        self.root = Path(self._tmp.name)
        self.script = self.root / "logic.py"
        self.script.write_text(
            "def condition_true() -> bool:\n"
            "    return True\n\n"
            "def condition_false() -> bool:\n"
            "    return False\n\n"
            "def condition_int() -> int:\n"
            "    return 1\n\n"
            "def on_true() -> None:\n"
            "    pass\n\n"
            "def on_false() -> None:\n"
            "    pass\n",
            encoding="utf-8",
        )

    def tearDown(self) -> None:
        self._tmp.cleanup()

    def build_graph(self, condition: str, condition_type: str = "bool") -> BoundGraph:
        start = bound_node(
            "start",
            "start",
            is_start=True,
            exec_out=(ExecPinBinding("start-out", 0),),
        )
        condition_node = bound_node(
            "condition-node",
            "condition",
            definition=NodeSpec(
                name=condition,
                language="python",
                language_version="3.14",
                script=self.script,
                exec=ExecSpec(inputs=0, outputs=0),
                inputs=(),
                outputs=(PinSpec("value", condition_type),),
            ),
            data_out=(DataPinBinding("condition-out", "value", 0, condition_type),),
        )
        branch = bound_node(
            "branch-node",
            "branch",
            definition=None,
            exec_in=(ExecPinBinding("branch-in", 0),),
            exec_out=(
                ExecPinBinding("branch-true", 0),
                ExecPinBinding("branch-false", 1),
            ),
            data_in=(DataPinBinding("branch-condition", "condition", 0, "bool"),),
        )
        on_true = bound_node(
            "on-true",
            "on_true",
            definition=NodeSpec(
                name="on_true",
                language="python",
                language_version="3.14",
                script=self.script,
                exec=ExecSpec(inputs=1, outputs=0),
                inputs=(),
                outputs=(),
            ),
            exec_in=(ExecPinBinding("true-in", 0),),
        )
        on_false = bound_node(
            "on-false",
            "on_false",
            definition=NodeSpec(
                name="on_false",
                language="python",
                language_version="3.14",
                script=self.script,
                exec=ExecSpec(inputs=1, outputs=0),
                inputs=(),
                outputs=(),
            ),
            exec_in=(ExecPinBinding("false-in", 0),),
        )
        wires = (
            bound_wire(
                "w-start",
                PinKind.EXEC,
                "start",
                "start-out",
                0,
                "branch-node",
                "branch-in",
                0,
            ),
            bound_wire(
                "w-condition",
                PinKind.DATA,
                "condition-node",
                "condition-out",
                0,
                "branch-node",
                "branch-condition",
                0,
                data_type="bool",
            ),
            bound_wire(
                "w-true",
                PinKind.EXEC,
                "branch-node",
                "branch-true",
                0,
                "on-true",
                "true-in",
                0,
            ),
            bound_wire(
                "w-false",
                PinKind.EXEC,
                "branch-node",
                "branch-false",
                1,
                "on-false",
                "false-in",
                0,
            ),
        )
        return BoundGraph(nodes=(start, condition_node, branch, on_true, on_false), wires=wires)

    def test_true_condition_runs_true_branch_only(self) -> None:
        result = run_graph(self.build_graph("condition_true"))
        self.assertEqual(
            [record.node_name for record in result.records],
            ["condition", "branch", "on_true"],
        )
        self.assertEqual(result.records[1].inputs, (True,))
        self.assertEqual(result.records[1].outputs, ())

    def test_false_condition_runs_false_branch_only(self) -> None:
        result = run_graph(self.build_graph("condition_false"))
        self.assertEqual(
            [record.node_name for record in result.records],
            ["condition", "branch", "on_false"],
        )
        self.assertEqual(result.records[1].inputs, (False,))
        self.assertEqual(result.records[1].outputs, ())

    def test_branch_condition_must_be_a_bool(self) -> None:
        graph = self.build_graph("condition_int", condition_type="int")
        with self.assertRaisesRegex(ExecutionError, "condition must be bool"):
            run_graph(graph)


class ErrorPinExecutionTest(unittest.TestCase):
    def setUp(self) -> None:
        self._tmp = tempfile.TemporaryDirectory()
        self.root = Path(self._tmp.name)
        self.script = self.root / "faulty.py"
        self.script.write_text(
            "def fail() -> int:\n"
            "    raise ValueError('boom')\n\n"
            "def succeed() -> int:\n"
            "    return 7\n\n"
            "def on_continue() -> None:\n"
            "    pass\n\n"
            "def on_error(message: str) -> None:\n"
            "    pass\n",
            encoding="utf-8",
        )

    def tearDown(self) -> None:
        self._tmp.cleanup()

    def build_graph(self, function_name: str, *, handler_reads_error: bool = True) -> BoundGraph:
        start = bound_node(
            "start",
            "start",
            is_start=True,
            exec_out=(ExecPinBinding("start-out", 0),),
        )
        foo = bound_node(
            "foo",
            "foo",
            definition=NodeSpec(
                name=function_name,
                language="python",
                language_version="3.14",
                script=self.script,
                exec=ExecSpec(inputs=1, outputs=1),
                inputs=(),
                outputs=(PinSpec("result", "int"),),
                error=PinSpec("error", "string"),
            ),
            exec_in=(ExecPinBinding("foo-in", 0),),
            exec_out=(
                ExecPinBinding("foo-ok", 0),
                ExecPinBinding("foo-err", 1, is_error=True),
            ),
            data_out=(
                DataPinBinding("foo-result", "result", 0, "int"),
                DataPinBinding("foo-error", "error", 1, "string", is_error=True),
            ),
        )
        on_continue = bound_node(
            "continue",
            "on_continue",
            definition=NodeSpec(
                name="on_continue",
                language="python",
                language_version="3.14",
                script=self.script,
                exec=ExecSpec(inputs=1, outputs=0),
                inputs=(),
                outputs=(),
            ),
            exec_in=(ExecPinBinding("continue-in", 0),),
        )
        on_error = bound_node(
            "handler",
            "on_error",
            definition=NodeSpec(
                name="on_error",
                language="python",
                language_version="3.14",
                script=self.script,
                exec=ExecSpec(inputs=1, outputs=0),
                inputs=(PinSpec("message", "string"),),
                outputs=(),
            ),
            exec_in=(ExecPinBinding("handler-in", 0),),
            data_in=(DataPinBinding("handler-message", "message", 0, "string"),),
        )
        wires = (
            bound_wire(
                "w-start", PinKind.EXEC, "start", "start-out", 0, "foo", "foo-in", 0
            ),
            bound_wire(
                "w-ok", PinKind.EXEC, "foo", "foo-ok", 0, "continue", "continue-in", 0
            ),
            bound_wire(
                "w-err", PinKind.EXEC, "foo", "foo-err", 1, "handler", "handler-in", 0
            ),
            bound_wire(
                "w-error-data",
                PinKind.DATA,
                "foo",
                "foo-error" if handler_reads_error else "foo-result",
                1 if handler_reads_error else 0,
                "handler",
                "handler-message",
                0,
                data_type="string" if handler_reads_error else "int",
            ),
        )
        return BoundGraph(
            nodes=(start, foo, on_continue, on_error),
            wires=wires,
        )

    def test_failed_node_routes_error_exec_and_error_data(self) -> None:
        result = run_graph(self.build_graph("fail"))
        self.assertEqual(
            [record.node_name for record in result.records],
            ["foo", "on_error"],
        )
        failed, handler = result.records
        self.assertEqual(failed.error, "ValueError: boom")
        self.assertEqual(failed.outputs, ())
        self.assertEqual(handler.inputs, ("ValueError: boom",))
        self.assertIsNone(handler.error)

    def test_successful_node_follows_normal_exec_path(self) -> None:
        result = run_graph(self.build_graph("succeed"))
        self.assertEqual(
            [record.node_name for record in result.records],
            ["foo", "on_continue"],
        )
        foo, continuation = result.records
        self.assertEqual(foo.outputs, (7,))
        self.assertIsNone(foo.error)
        self.assertEqual(continuation.inputs, ())

    def test_normal_output_is_unavailable_after_failure(self) -> None:
        graph = self.build_graph("fail", handler_reads_error=False)
        with self.assertRaisesRegex(
            ExecutionError, "is unavailable because the node failed"
        ):
            run_graph(graph)

    def test_graph_node_inner_failure_routes_outer_error_pins(self) -> None:
        inner_start = bound_node(
            "inner-start",
            "start",
            is_start=True,
            exec_out=(ExecPinBinding("inner-start-out", 0),),
        )
        inner_fail = bound_node(
            "inner-fail",
            "fail",
            definition=NodeSpec(
                name="fail",
                language="python",
                language_version="3.14",
                script=self.script,
                exec=ExecSpec(inputs=1, outputs=0),
                inputs=(),
                outputs=(),
            ),
            exec_in=(ExecPinBinding("inner-fail-in", 0),),
        )
        inner = BoundGraph(
            nodes=(inner_start, inner_fail),
            wires=(
                bound_wire(
                    "inner-w",
                    PinKind.EXEC,
                    "inner-start",
                    "inner-start-out",
                    0,
                    "inner-fail",
                    "inner-fail-in",
                    0,
                ),
            ),
        )
        graph_node = bound_node(
            "graph-call",
            "boom_graph",
            definition=NodeSpec(
                name="boom_graph",
                language=None,
                language_version=None,
                script=None,
                exec=ExecSpec(inputs=1, outputs=1),
                inputs=(),
                outputs=(),
                error=PinSpec("error", "string"),
                kind=NodeKind.GRAPH,
                graph=Path("boom.excalidraw"),
            ),
            exec_in=(ExecPinBinding("g-in", 0),),
            exec_out=(
                ExecPinBinding("g-ok", 0),
                ExecPinBinding("g-err", 1, is_error=True),
            ),
            data_out=(
                DataPinBinding("g-error", "error", 0, "string", is_error=True),
            ),
            subgraph=inner,
        )
        start = bound_node(
            "start",
            "start",
            is_start=True,
            exec_out=(ExecPinBinding("start-out", 0),),
        )
        handler = bound_node(
            "handler",
            "on_error",
            definition=NodeSpec(
                name="on_error",
                language="python",
                language_version="3.14",
                script=self.script,
                exec=ExecSpec(inputs=1, outputs=0),
                inputs=(PinSpec("message", "string"),),
                outputs=(),
            ),
            exec_in=(ExecPinBinding("handler-in", 0),),
            data_in=(DataPinBinding("handler-message", "message", 0, "string"),),
        )
        outer = BoundGraph(
            nodes=(start, graph_node, handler),
            wires=(
                bound_wire(
                    "w-start", PinKind.EXEC, "start", "start-out", 0, "graph-call", "g-in", 0
                ),
                bound_wire(
                    "w-err", PinKind.EXEC, "graph-call", "g-err", 1, "handler", "handler-in", 0
                ),
                bound_wire(
                    "w-error-data",
                    PinKind.DATA,
                    "graph-call",
                    "g-error",
                    0,
                    "handler",
                    "handler-message",
                    0,
                    data_type="string",
                ),
            ),
        )
        result = run_graph(outer)
        self.assertEqual(
            [record.node_name for record in result.records],
            ["boom_graph", "on_error"],
        )
        failed, handler_record = result.records
        self.assertIn("ValueError: boom", failed.error or "")
        self.assertIn("inner-fail", failed.error or "")
        self.assertIn("ValueError: boom", handler_record.inputs[0])


if __name__ == "__main__":
    unittest.main()
