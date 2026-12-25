from __future__ import annotations

import tempfile
import unittest
from pathlib import Path

from saber_foundry.bind import (
    BoundGraph,
    BoundNode,
    BoundWire,
    DataPinBinding,
    ExecPinBinding,
)
from saber_foundry.catalog import ExecSpec, NodeSpec, PinSpec
from saber_foundry.extract import Direction, PinKind
from saber_foundry.runtime import run_graph
from saber_foundry.variables import GraphVariable


def node(
    node_id: str,
    name: str,
    *,
    definition: NodeSpec | None = None,
    exec_in: tuple[int, ...] = (),
    exec_out: tuple[int, ...] = (),
    data_in: tuple[tuple[str, str], ...] = (),
    data_out: tuple[tuple[str, str], ...] = (),
    literal_value: str | None = None,
    variable_name: str | None = None,
    expose_reference: bool = False,
    callable_frozen: bool = True,
) -> BoundNode:
    return BoundNode(
        id=node_id,
        name=name,
        is_start=node_id == "start",
        definition=definition,
        direction=Direction.LEFT_TO_RIGHT,
        exec_inputs=tuple(ExecPinBinding(f"{node_id}-in-{i}", i) for i in exec_in),
        exec_outputs=tuple(ExecPinBinding(f"{node_id}-out-{i}", i) for i in exec_out),
        data_inputs=tuple(
            DataPinBinding(f"{node_id}-{name}-in", name, i, typ)
            for i, (name, typ) in enumerate(data_in)
        ),
        data_outputs=tuple(
            DataPinBinding(f"{node_id}-{name}-out", name, i, typ)
            for i, (name, typ) in enumerate(data_out)
        ),
        literal_value=literal_value,
        variable_name=variable_name,
        expose_reference=expose_reference,
        callable_frozen=callable_frozen,
    )


def wire(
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


class EventQueueRuntimeTest(unittest.TestCase):
    def test_forked_producer_and_event_loop_run_queued_callable(self) -> None:
        with tempfile.TemporaryDirectory() as tmp:
            script = Path(tmp) / "nodes.py"
            script.write_text("def double(x):\n    return x * 2\n", encoding="utf-8")
            spec = NodeSpec(
                name="double",
                language="python",
                language_version="3.14",
                script=script,
                exec=ExecSpec(1, 1),
                inputs=(PinSpec("x", "int"),),
                outputs=(PinSpec("result", "int"),),
            )
            start = node("start", "start", exec_out=(0,))
            fork = node("fork", "fork", exec_in=(0,), exec_out=(0, 1))
            join = node("join", "join", exec_in=(0, 1), exec_out=(0,))
            ret = node("return", "return", exec_in=(0,))
            literal = node("literal", "literal", data_out=(("value", "int"),), literal_value="21")
            target = node(
                "target",
                "double",
                definition=spec,
                exec_in=(0,),
                exec_out=(0,),
                data_in=(("x", "int"),),
                data_out=(("result", "int"),),
                expose_reference=True,
                callable_frozen=True,
            )
            var = node("var", "var", data_out=(("value", "queue"),), variable_name="jobs")
            add = node(
                "add",
                "queue_add",
                exec_in=(0,),
                exec_out=(0, 1),
                data_in=(("queue", "queue"), ("callable", "callable")),
                data_out=(("job", "job"),),
            )
            await_node = node(
                "await",
                "await",
                exec_in=(0,),
                exec_out=(0, 1),
                data_in=(("job", "job"),),
                data_out=(("result", "any"), ("error", "string")),
            )
            close = node(
                "close",
                "queue_close",
                exec_in=(0,),
                exec_out=(0,),
                data_in=(("queue", "queue"),),
            )
            wait = node(
                "wait",
                "queue_wait",
                exec_in=(0,),
                exec_out=(0,),
                data_in=(("queue", "queue"),),
            )
            activation = node(
                "activation",
                "activation",
                exec_in=(0,),
                exec_out=(0, 1, 2),
                data_in=(("queue", "queue"),),
            )
            pop = node(
                "pop",
                "queue_pop",
                exec_in=(0,),
                exec_out=(0, 1),
                data_in=(("queue", "queue"),),
                data_out=(("callable", "callable"),),
            )
            runner = node(
                "runner",
                "callable_runner",
                exec_in=(0,),
                exec_out=(0,),
                data_in=(("callable", "callable"),),
            )
            nodes = (
                start, fork, join, ret, literal, target, var, add, await_node,
                close, wait, activation, pop, runner,
            )
            wires = [
                wire("w-sf", PinKind.EXEC, "start", "start-out-0", 0, "fork", "fork-in-0", 0),
                wire("w-fa", PinKind.EXEC, "fork", "fork-out-0", 0, "add", "add-in-0", 0),
                wire("w-an", PinKind.EXEC, "add", "add-out-0", 0, "await", "await-in-0", 0),
                wire("w-aj", PinKind.DATA, "add", "add-job-out", 0, "await", "await-job-in", 0),
                wire("w-nc", PinKind.EXEC, "await", "await-out-0", 0, "close", "close-in-0", 0),
                wire("w-cj", PinKind.EXEC, "close", "close-out-0", 0, "join", "join-in-0", 0),
                wire("w-fw", PinKind.EXEC, "fork", "fork-out-1", 1, "wait", "wait-in-0", 0),
                wire("w-wa", PinKind.EXEC, "wait", "wait-out-0", 0, "activation", "activation-in-0", 0),
                wire("w-ar", PinKind.EXEC, "activation", "activation-out-0", 0, "pop", "pop-in-0", 0),
                wire("w-aw", PinKind.EXEC, "activation", "activation-out-1", 1, "wait", "wait-in-0", 0),
                wire("w-ae", PinKind.EXEC, "activation", "activation-out-2", 2, "join", "join-in-1", 1),
                wire("w-pr", PinKind.EXEC, "pop", "pop-out-0", 0, "runner", "runner-in-0", 0),
                wire("w-pc", PinKind.DATA, "pop", "pop-callable-out", 0, "runner", "runner-callable-in", 0),
                wire("w-ra", PinKind.EXEC, "runner", "runner-out-0", 0, "activation", "activation-in-0", 0),
                wire("w-vadd", PinKind.DATA, "var", "var-value-out", 0, "add", "add-queue-in", 0),
                wire("w-vwait", PinKind.DATA, "var", "var-value-out", 0, "wait", "wait-queue-in", 0),
                wire("w-vact", PinKind.DATA, "var", "var-value-out", 0, "activation", "activation-queue-in", 0),
                wire("w-vpop", PinKind.DATA, "var", "var-value-out", 0, "pop", "pop-queue-in", 0),
                wire("w-vclose", PinKind.DATA, "var", "var-value-out", 0, "close", "close-queue-in", 0),
                wire("w-lt", PinKind.DATA, "literal", "literal-value-out", 0, "target", "target-x-in", 0),
                wire("w-tadd", PinKind.DATA, "target", "target-callable_ref-out", 1, "add", "add-callable-in", 1),
                wire("w-join-ret", PinKind.EXEC, "join", "join-out-0", 0, "return", "return-in-0", 0),
            ]
            # Exposed callable reference is appended after normal output pins.
            fixed_nodes = []
            for item in nodes:
                if item.id == "target":
                    item = BoundNode(
                        **{
                            **{f: getattr(item, f) for f in item.__slots__},
                            "data_outputs": (
                                item.data_outputs[0],
                                DataPinBinding(
                                    item.data_outputs[0].pin_id.replace("result", "callable_ref"),
                                    "callable_ref",
                                    1,
                                    "callable",
                                    is_callable_ref=True,
                                ),
                            ),
                        }
                    )
                fixed_nodes.append(item)
            graph = BoundGraph(
                nodes=tuple(fixed_nodes),
                wires=tuple(wires),
                variables=(GraphVariable(id="v-jobs", name="jobs", type="queue", capacity=64),),
            )
            result = run_graph(graph)
            names = [record.node_name for record in result.records]
            self.assertIn("queue_add", names)
            self.assertIn("queue_pop", names)
            self.assertIn("callable_runner", names)
            self.assertIn("double", names)
            self.assertIn("await", names)
            double_records = [r for r in result.records if r.node_name == "double"]
            self.assertEqual(double_records[-1].outputs, (42,))


if __name__ == "__main__":
    unittest.main()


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
