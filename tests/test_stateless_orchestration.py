from __future__ import annotations

import io
import json
import tempfile
import time
import unittest
from contextlib import redirect_stderr, redirect_stdout
from pathlib import Path

from saber_foundry.bind import (
    BoundGraph,
    BoundNode,
    BoundWire,
    DataPinBinding,
    ExecPinBinding,
    bind_graph,
)
from saber_foundry.catalog import ExecSpec, NodeSpec, PinSpec
from saber_foundry.cli import main
from saber_foundry.execution import StatelessExecutionError, run_stateless_graph
from saber_foundry.extract import Direction, PinKind, extract_graph
from saber_foundry.scene import parse_scene
from saber_foundry.variables import GraphVariable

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


def bind_built(
    nodes: list[BNode],
    wires: list[tuple[str, str]],
    catalog: dict[str, NodeSpec],
    *,
    variables: dict[str, GraphVariable] | None = None,
):
    scene = parse_scene(build_excalidraw(nodes, wires))
    extraction = extract_graph(scene)
    assert extraction.graph is not None, extraction.diagnostics
    binding = bind_graph(
        extraction.graph,
        catalog,
        variables=variables or {},
    )
    assert binding.graph is not None, binding.diagnostics
    return binding.graph


def bnode(
    node_id: str,
    name: str,
    *,
    definition: NodeSpec | None = None,
    exec_in: tuple[tuple[int, bool], ...] = (),
    exec_out: tuple[tuple[int, bool], ...] = (),
    data_in: tuple[tuple[str, str, bool], ...] = (),
    data_out: tuple[tuple[str, str, bool], ...] = (),
    literal_value: str | None = None,
    variable_name: str | None = None,
    is_start: bool = False,
    expose_reference: bool = False,
) -> BoundNode:
    return BoundNode(
        id=node_id,
        name=name,
        is_start=is_start,
        definition=definition,
        direction=Direction.LEFT_TO_RIGHT,
        exec_inputs=tuple(
            ExecPinBinding(f"{node_id}-in-{ordinal}", ordinal=ordinal, is_error=is_error)
            for ordinal, is_error in exec_in
        ),
        exec_outputs=tuple(
            ExecPinBinding(f"{node_id}-out-{ordinal}", ordinal=ordinal, is_error=is_error)
            for ordinal, is_error in exec_out
        ),
        data_inputs=tuple(
            DataPinBinding(
                f"{node_id}-{name}-in",
                name=name,
                ordinal=ordinal,
                type=type_name,
                is_error=is_error,
            )
            for ordinal, (name, type_name, is_error) in enumerate(data_in)
        ),
        data_outputs=tuple(
            DataPinBinding(
                f"{node_id}-{name}-out",
                name=name,
                ordinal=ordinal,
                type=type_name,
                is_error=is_error,
                is_callable_ref=type_name == "callable" and name == "callable_ref",
            )
            for ordinal, (name, type_name, is_error) in enumerate(data_out)
        ),
        literal_value=literal_value,
        variable_name=variable_name,
        expose_reference=expose_reference,
    )


def bwire(
    wire_id: str,
    kind: PinKind,
    source: str,
    source_pin: str,
    source_port: int,
    target: str,
    target_pin: str,
    target_port: int,
) -> BoundWire:
    return BoundWire(
        id=wire_id,
        kind=kind,
        source_node_id=source,
        source_pin_id=source_pin,
        source_port=source_port,
        target_node_id=target,
        target_pin_id=target_pin,
        target_port=target_port,
        data_type="any" if kind is PinKind.DATA else None,
    )


class StatelessLoopAndVariablesTest(unittest.TestCase):
    def test_latest_value_cycle_loops_until_branch_exits(self) -> None:
        with tempfile.TemporaryDirectory() as tmp:
            root = Path(tmp)
            less_spec = python_spec(
                root,
                "less_than_three",
                "def less_than_three(x: int) -> bool:\n    return x < 3\n",
                inputs=(PinSpec("x", "int"),),
                outputs=(PinSpec("result", "bool"),),
            )
            inc_spec = python_spec(
                root,
                "increment",
                "def increment(x: int) -> int:\n    return x + 1\n",
                inputs=(PinSpec("x", "int"),),
                outputs=(PinSpec("result", "int"),),
            )
            start = bnode("start", "start", is_start=True, exec_out=((0, False),))
            var = bnode(
                "var", "var", variable_name="count",
                data_out=(("value", "int", False),),
            )
            cond = bnode(
                "cond",
                "less_than_three",
                definition=less_spec,
                data_in=(("x", "int", False),),
                data_out=(("result", "bool", False),),
            )
            inc = bnode(
                "inc",
                "increment",
                definition=inc_spec,
                data_in=(("x", "int", False),),
                data_out=(("result", "int", False),),
            )
            branch = bnode(
                "branch",
                "branch",
                exec_in=((0, False),),
                exec_out=((0, False), (1, False)),
                data_in=(("condition", "bool", False),),
            )
            set_node = bnode(
                "set",
                "var_set",
                exec_in=((0, False),),
                exec_out=((0, False),),
                data_in=(("value", "int", False),),
                variable_name="count",
            )
            ret = bnode(
                "ret",
                "return",
                exec_in=((0, False),),
                data_in=(("result", "int", False),),
            )
            graph = BoundGraph(
                nodes=(start, var, cond, inc, branch, set_node, ret),
                wires=(
                    bwire("w-sb", PinKind.EXEC, "start", "start-out-0", 0, "branch", "branch-in-0", 0),
                    bwire("w-sb2", PinKind.EXEC, "set", "set-out-0", 0, "branch", "branch-in-0", 0),
                    bwire("w-vc", PinKind.DATA, "var", "var-value-out", 0, "cond", "cond-x-in", 0),
                    bwire("w-cb", PinKind.DATA, "cond", "cond-result-out", 0, "branch", "branch-condition-in", 0),
                    bwire("w-vi", PinKind.DATA, "var", "var-value-out", 0, "inc", "inc-x-in", 0),
                    bwire("w-is", PinKind.DATA, "inc", "inc-result-out", 0, "set", "set-value-in", 0),
                    bwire("w-bt", PinKind.EXEC, "branch", "branch-out-0", 0, "set", "set-in-0", 0),
                    bwire("w-bf", PinKind.EXEC, "branch", "branch-out-1", 1, "ret", "ret-in-0", 0),
                    bwire("w-vr", PinKind.DATA, "var", "var-value-out", 0, "ret", "ret-result-in", 0),
                ),
                variables=(
                    GraphVariable(
                        id="v-count", name="count", type="int", kind="value", initial_value=0
                    ),
                ),
            )
            events = []
            result = run_stateless_graph(graph, (), max_steps=100, trace=events.append)
            self.assertEqual(result.outputs, (3,))
            set_records = [r for r in result.records if r.node_name == "var_set"]
            self.assertEqual([r.inputs for r in set_records], [(1,), (2,), (3,)])
            loop_events = [event for event in events if event.kind == "loop_iteration"]
            self.assertTrue(
                any(event.node_id == "inc" and event.details.get("invocation", 0) >= 2 for event in loop_events)
            )
            self.assertTrue(
                any(event.kind == "edge_fired" for event in events)
            )

    def test_timeout_is_reported_after_blocking_node(self) -> None:
        with tempfile.TemporaryDirectory() as tmp:
            root = Path(tmp)
            spec = python_spec(
                root,
                "slow",
                "import time\n"
                "def slow() -> int:\n"
                "    time.sleep(0.15)\n"
                "    return 1\n",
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
                        [BPin("s-exec", "diamond", "output")],
                    ),
                    BNode(
                        "slow",
                        "slow",
                        300,
                        0,
                        [
                            BPin("sl-exi", "diamond", "input"),
                            BPin("sl-exo", "diamond", "output"),
                            BPin("sl-out", "ellipse", "output", "result"),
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
                [("s-exec", "sl-exi"), ("sl-exo", "r-ex"), ("sl-out", "r-out")],
                {"slow": spec},
            )
            with self.assertRaisesRegex(StatelessExecutionError, "timed out"):
                run_stateless_graph(graph, (), timeout_seconds=0.05)


class StatelessForkQueueSignalTest(unittest.TestCase):
    def test_queue_callable_runner_await_and_fork(self) -> None:
        with tempfile.TemporaryDirectory() as tmp:
            root = Path(tmp)
            double_spec = python_spec(
                root,
                "double",
                "def double(x: int) -> int:\n    return x * 2\n",
                inputs=(PinSpec("x", "int"),),
                outputs=(PinSpec("result", "int"),),
                exec_in=1,
                exec_out=1,
            )
            start = bnode("start", "start", is_start=True, exec_out=((0, False),))
            fork = bnode(
                "fork", "fork", exec_in=((0, False),), exec_out=((0, False), (1, False))
            )
            literal = bnode(
                "literal", "literal", literal_value="21",
                data_out=(("value", "int", False),),
            )
            target = bnode(
                "target",
                "double",
                definition=double_spec,
                exec_in=((0, False),),
                exec_out=((0, False),),
                data_in=(("x", "int", False),),
                data_out=(("result", "int", False), ("callable_ref", "callable", False)),
                expose_reference=True,
            )
            var = bnode(
                "var", "var", variable_name="jobs",
                data_out=(("value", "queue", False),),
            )
            add = bnode(
                "add",
                "queue_add",
                exec_in=((0, False),),
                exec_out=((0, False), (1, True)),
                data_in=(("queue", "queue", False), ("callable", "callable", False)),
                data_out=(("job", "job", False), ("error", "string", True)),
            )
            wait = bnode(
                "wait",
                "queue_wait",
                exec_in=((0, False),),
                exec_out=((0, False),),
                data_in=(("queue", "queue", False),),
                data_out=(
                    ("state", "string", False),
                    ("length", "int", False),
                    ("revision", "int", False),
                ),
            )
            pop = bnode(
                "pop",
                "queue_pop",
                exec_in=((0, False),),
                exec_out=((0, False), (1, True)),
                data_in=(("queue", "queue", False),),
                data_out=(("callable", "callable", False), ("error", "string", True)),
            )
            runner = bnode(
                "runner",
                "callable_runner",
                exec_in=((0, False),),
                exec_out=((0, False),),
                data_in=(("callable", "callable", False),),
            )
            await_node = bnode(
                "await",
                "await",
                exec_in=((0, False),),
                exec_out=((0, False), (1, False)),
                data_in=(("job", "job", False),),
                data_out=(("result", "any", False), ("error", "string", False)),
            )
            join = bnode(
                "join",
                "join",
                exec_in=((0, False),),
                exec_out=((0, False),),
            )
            # Join needs two exec input ports.
            join = BoundNode(
                **{
                    **{
                        field: getattr(join, field)
                        for field in join.__slots__
                    },
                    "exec_inputs": (
                        ExecPinBinding("join-in-0", ordinal=0),
                        ExecPinBinding("join-in-1", ordinal=1),
                    ),
                }
            )
            ret = bnode("return", "return", exec_in=((0, False),))
            graph = BoundGraph(
                nodes=(
                    start, fork, literal, target, var, add, wait, pop, runner,
                    await_node, join, ret,
                ),
                wires=(
                    bwire("w-sf", PinKind.EXEC, "start", "start-out-0", 0, "fork", "fork-in-0", 0),
                    bwire("w-fa", PinKind.EXEC, "fork", "fork-out-0", 0, "add", "add-in-0", 0),
                    bwire("w-fb", PinKind.EXEC, "fork", "fork-out-1", 1, "wait", "wait-in-0", 0),
                    bwire("w-aa", PinKind.EXEC, "add", "add-out-0", 0, "await", "await-in-0", 0),
                    bwire("w-aj", PinKind.DATA, "add", "add-job-out", 0, "await", "await-job-in", 0),
                    bwire("w-aj2", PinKind.EXEC, "await", "await-out-0", 0, "join", "join-in-0", 0),
                    bwire("w-wp", PinKind.EXEC, "wait", "wait-out-0", 0, "pop", "pop-in-0", 0),
                    bwire("w-pr", PinKind.EXEC, "pop", "pop-out-0", 0, "runner", "runner-in-0", 0),
                    bwire("w-pc", PinKind.DATA, "pop", "pop-callable-out", 0, "runner", "runner-callable-in", 0),
                    bwire("w-rj", PinKind.EXEC, "runner", "runner-out-0", 0, "join", "join-in-1", 1),
                    bwire("w-jr", PinKind.EXEC, "join", "join-out-0", 0, "return", "return-in-0", 0),
                    bwire("w-lt", PinKind.DATA, "literal", "literal-value-out", 0, "target", "target-x-in", 0),
                    bwire("w-tc", PinKind.DATA, "target", "target-callable_ref-out", 1, "add", "add-callable-in", 1),
                    bwire("w-vq", PinKind.DATA, "var", "var-value-out", 0, "add", "add-queue-in", 0),
                    bwire("w-vw", PinKind.DATA, "var", "var-value-out", 0, "wait", "wait-queue-in", 0),
                    bwire("w-vp", PinKind.DATA, "var", "var-value-out", 0, "pop", "pop-queue-in", 0),
                ),
                variables=(GraphVariable(id="v-jobs", name="jobs", type="queue", kind="queue", capacity=8),),
            )
            events = []
            result = run_stateless_graph(graph, (), max_steps=500, trace=events.append)
            names = [record.node_name for record in result.records]
            self.assertIn("queue_add", names)
            self.assertIn("queue_wait", names)
            self.assertIn("queue_pop", names)
            self.assertIn("callable_runner", names)
            self.assertIn("double", names)
            self.assertIn("await", names)
            double_records = [r for r in result.records if r.node_name == "double"]
            self.assertEqual(double_records[-1].outputs, (42,))
            await_records = [r for r in result.records if r.node_name == "await"]
            self.assertEqual(await_records[-1].outputs, ([42],))
            kinds = [event.kind for event in events]
            for expected_kind in (
                "queue_changed",
                "queue_waited",
                "fork_started",
                "fork_branch_started",
                "fork_branch_finished",
                "join_arrived",
                "join_completed",
                "fork_finished",
            ):
                self.assertIn(expected_kind, kinds)
            self.assertTrue(
                any(
                    event.kind == "queue_changed"
                    and event.details.get("queueName") == "jobs"
                    for event in events
                )
            )

    def test_signal_emit_dispatches_listener_activation(self) -> None:
        with tempfile.TemporaryDirectory() as tmp:
            root = Path(tmp)
            (root / "observe.py").write_text(
                "def add_one(value: int) -> int:\n    return value + 1\n",
                encoding="utf-8",
            )
            (root / ".saber").write_text(
                json.dumps(
                    {
                        "nodes": {
                            "add_one": {
                                "language": "python",
                                "languageVersion": "3.14",
                                "script": "observe.py",
                                "exec": {"in": 1, "out": 1},
                                "inputs": [{"name": "value", "type": "int"}],
                                "outputs": [{"name": "result", "type": "int"}],
                            }
                        }
                    }
                ),
                encoding="utf-8",
            )
            graph_path = root / "flow.excalidraw"
            graph_path.write_text(
                json.dumps(
                    build_excalidraw(
                        [
                            BNode(
                                "start", "start", 0, 0,
                                [BPin("s-exec", "diamond", "output")],
                            ),
                            BNode(
                                "lit", "literal", 0, 180,
                                [BPin("lit-out", "ellipse", "output", "7")],
                            ),
                            BNode(
                                "emit", "emit", 300, 0,
                                [
                                    BPin("e-exi", "diamond", "input"),
                                    BPin("e-exo", "diamond", "output"),
                                    BPin("e-val", "ellipse", "input", "value"),
                                ],
                                config=json.dumps({"signal": "sig-ping"}),
                            ),
                            BNode(
                                "listen", "listen", 600, 220,
                                [
                                    BPin("l-exo", "diamond", "output"),
                                    BPin("l-val", "ellipse", "output", "value"),
                                ],
                                config=json.dumps({"signal": "sig-ping"}),
                            ),
                            BNode(
                                "add", "add_one", 900, 220,
                                [
                                    BPin("a-exi", "diamond", "input"),
                                    BPin("a-exo", "diamond", "output"),
                                    BPin("a-val", "ellipse", "input", "value"),
                                    BPin("a-out", "ellipse", "output", "result"),
                                ],
                            ),
                        ],
                        [
                            ("s-exec", "e-exi"),
                            ("lit-out", "e-val"),
                            ("l-exo", "a-exi"),
                            ("l-val", "a-val"),
                        ],
                    )
                ),
                encoding="utf-8",
            )
            (root / "flow.signals").write_text(
                json.dumps(
                    {
                        "version": 1,
                        "signals": [
                            {
                                "id": "sig-ping",
                                "name": "ping",
                                "outputs": [{"name": "value", "type": "int"}],
                            }
                        ],
                    }
                ),
                encoding="utf-8",
            )
            stdout = io.StringIO()
            stderr = io.StringIO()
            with redirect_stdout(stdout), redirect_stderr(stderr):
                code = main(["run", str(graph_path), "--json"])
            self.assertEqual(code, 0, stderr.getvalue() + stdout.getvalue())
            payload = json.loads(stdout.getvalue())
            self.assertTrue(payload["ok"])
            records = payload["records"]
            names = [record["nodeName"] for record in records]
            self.assertIn("emit", names)
            self.assertIn("listen", names)
            self.assertIn("add_one", names)
            add_record = next(r for r in records if r["nodeName"] == "add_one")
            self.assertEqual(add_record["inputs"], [7])
            self.assertEqual(add_record["outputs"], [8])



if __name__ == "__main__":
    unittest.main()
