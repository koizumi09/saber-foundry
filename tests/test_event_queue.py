from __future__ import annotations

import os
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
from saber_foundry.runtime import ExecutionError, _Runtime, run_graph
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
    def _queued_callable_graph(self, tmp: str) -> BoundGraph:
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
        return graph

    def _assert_queued_callable_result(self, result) -> None:
        names = [record.node_name for record in result.records]
        self.assertIn("queue_add", names)
        self.assertIn("queue_pop", names)
        self.assertIn("callable_runner", names)
        self.assertIn("double", names)
        self.assertIn("await", names)
        double_records = [r for r in result.records if r.node_name == "double"]
        self.assertEqual(double_records[-1].outputs, (42,))

    def test_forked_producer_and_event_loop_run_queued_callable(self) -> None:
        with tempfile.TemporaryDirectory() as tmp:
            result = run_graph(self._queued_callable_graph(tmp))
            self._assert_queued_callable_result(result)

    def test_queued_callable_cooperative_single_worker(self) -> None:
        with tempfile.TemporaryDirectory() as tmp:
            graph = self._queued_callable_graph(tmp)
            previous = os.environ.get("SABER_THREADS")
            os.environ["SABER_THREADS"] = "1"
            try:
                result = run_graph(graph)
            finally:
                if previous is None:
                    os.environ.pop("SABER_THREADS", None)
                else:
                    os.environ["SABER_THREADS"] = previous
            self._assert_queued_callable_result(result)


class CooperativeSuspensionTest(unittest.TestCase):
    def _inline_waiters_graph(self, *, include_definition: bool = False) -> BoundGraph:
        wait0 = node(
            "wait0",
            "queue_wait",
            exec_in=(0,),
            exec_out=(0,),
            data_in=(("queue", "queue"),),
        )
        wait1 = node(
            "wait1",
            "queue_wait",
            exec_in=(0,),
            exec_out=(0,),
            data_in=(("queue", "queue"),),
        )
        close = node(
            "close",
            "queue_close",
            exec_in=(0,),
            exec_out=(0,),
            data_in=(("queue", "queue"),),
        )
        start = node("start", "start", exec_out=(0,))
        fork = node("fork", "fork", exec_in=(0,), exec_out=(0, 1, 2))
        join = node("join", "join", exec_in=(0, 1, 2), exec_out=(0,))
        var = node("var", "var", data_out=(("value", "queue"),), variable_name="jobs")
        nodes = (start, fork, wait0, wait1, close, join, var)
        if include_definition:
            script = Path(tempfile.mkdtemp()) / "extra.py"
            script.write_text("def extra():\n    pass\n", encoding="utf-8")
            extra_def = NodeSpec(
                name="extra",
                language="python",
                language_version="3.14",
                script=script,
                exec=ExecSpec(1, 1),
                inputs=(),
                outputs=(),
            )
            unused = node(
                "unused",
                "extra",
                definition=extra_def,
                exec_in=(0,),
                exec_out=(0,),
            )
            nodes = nodes + (unused,)
        wires = [
            wire("w-sf", PinKind.EXEC, "start", "start-out-0", 0, "fork", "fork-in-0", 0),
            wire("w-f0", PinKind.EXEC, "fork", "fork-out-0", 0, "wait0", "wait0-in-0", 0),
            wire("w-f1", PinKind.EXEC, "fork", "fork-out-1", 1, "wait1", "wait1-in-0", 0),
            wire("w-f2", PinKind.EXEC, "fork", "fork-out-2", 2, "close", "close-in-0", 0),
            wire("w-0j", PinKind.EXEC, "wait0", "wait0-out-0", 0, "join", "join-in-0", 0),
            wire("w-1j", PinKind.EXEC, "wait1", "wait1-out-0", 0, "join", "join-in-1", 1),
            wire("w-cj", PinKind.EXEC, "close", "close-out-0", 0, "join", "join-in-2", 2),
            wire("w-v0", PinKind.DATA, "var", "var-value-out", 0, "wait0", "wait0-queue-in", 0),
            wire("w-v1", PinKind.DATA, "var", "var-value-out", 0, "wait1", "wait1-queue-in", 0),
            wire("w-vc", PinKind.DATA, "var", "var-value-out", 0, "close", "close-queue-in", 0),
        ]
        return BoundGraph(
            nodes=nodes,
            wires=tuple(wires),
            variables=(GraphVariable(id="v-jobs", name="jobs", type="queue", capacity=8),),
        )

    def test_multiple_waiters_resume_on_inline_cooperative_scheduler(self) -> None:
        graph = self._inline_waiters_graph()
        result = run_graph(graph)
        names = [record.node_name for record in result.records]
        self.assertEqual(names.count("queue_wait"), 2)
        self.assertEqual(names.count("queue_close"), 1)
        self.assertIn("join", names)
        self.assertGreater(names.index("join"), max(
            index for index, name in enumerate(names) if name == "queue_wait"
        ))

    def test_deadlock_is_reported_for_single_threaded_empty_wait(self) -> None:
        wait = node(
            "wait",
            "queue_wait",
            exec_in=(0,),
            exec_out=(0,),
            data_in=(("queue", "queue"),),
        )
        var = node("var", "var", data_out=(("value", "queue"),), variable_name="jobs")
        start = node("start", "start", exec_out=(0,))
        graph = BoundGraph(
            nodes=(start, wait, var),
            wires=(
                wire("w-sw", PinKind.EXEC, "start", "start-out-0", 0, "wait", "wait-in-0", 0),
                wire("w-vw", PinKind.DATA, "var", "var-value-out", 0, "wait", "wait-queue-in", 0),
            ),
            variables=(GraphVariable(id="v-jobs", name="jobs", type="queue", capacity=8),),
        )
        runtime = _Runtime(graph)
        with self.assertRaisesRegex(ExecutionError, "deadlock: 1 activation"):
            runtime.run()
        self.assertEqual(runtime._waiters, {})
        self.assertEqual(runtime._variables["jobs"]._waiters, {})

    def test_waiters_are_unregistered_when_runtime_fails(self) -> None:
        with tempfile.TemporaryDirectory() as tmp:
            script = Path(tmp) / "boom.py"
            script.write_text(
                "def boom():\n    raise RuntimeError('boom')\n", encoding="utf-8"
            )
            spec = NodeSpec(
                name="boom",
                language="python",
                language_version="3.14",
                script=script,
                exec=ExecSpec(1, 1),
                inputs=(),
                outputs=(),
            )
            boom = node(
                "boom",
                "boom",
                definition=spec,
                exec_in=(0,),
                exec_out=(0,),
            )
            wait = node(
                "wait",
                "queue_wait",
                exec_in=(0,),
                exec_out=(0,),
                data_in=(("queue", "queue"),),
            )
            var = node("var", "var", data_out=(("value", "queue"),), variable_name="jobs")
            start = node("start", "start", exec_out=(0,))
            fork = node("fork", "fork", exec_in=(0,), exec_out=(0, 1))
            graph = BoundGraph(
                nodes=(start, fork, wait, boom, var),
                wires=(
                    wire("w-sf", PinKind.EXEC, "start", "start-out-0", 0, "fork", "fork-in-0", 0),
                    wire("w-fw", PinKind.EXEC, "fork", "fork-out-0", 0, "wait", "wait-in-0", 0),
                    wire("w-fb", PinKind.EXEC, "fork", "fork-out-1", 1, "boom", "boom-in-0", 0),
                    wire("w-vw", PinKind.DATA, "var", "var-value-out", 0, "wait", "wait-queue-in", 0),
                ),
                variables=(GraphVariable(id="v-jobs", name="jobs", type="queue", capacity=8),),
            )
            previous = os.environ.get("SABER_THREADS")
            os.environ["SABER_THREADS"] = "1"
            try:
                runtime = _Runtime(graph)
                with self.assertRaisesRegex(ExecutionError, "RuntimeError: boom"):
                    runtime.run()
                self.assertEqual(runtime._waiters, {})
                self.assertEqual(runtime._variables["jobs"]._waiters, {})
            finally:
                if previous is None:
                    os.environ.pop("SABER_THREADS", None)
                else:
                    os.environ["SABER_THREADS"] = previous


    def test_await_error_resumes_cooperatively_with_one_worker(self) -> None:
        with tempfile.TemporaryDirectory() as tmp:
            script = Path(tmp) / "fail.py"
            script.write_text(
                "def fail():\n    raise ValueError('boom')\n", encoding="utf-8"
            )
            spec = NodeSpec(
                name="fail",
                language="python",
                language_version="3.14",
                script=script,
                exec=ExecSpec(1, 1),
                inputs=(),
                outputs=(),
            )
            target = node(
                "target",
                "fail",
                definition=spec,
                exec_in=(0,),
                exec_out=(0,),
                data_out=(),
                expose_reference=True,
            )
            target = BoundNode(
                **{
                    **{f: getattr(target, f) for f in target.__slots__},
                    "data_outputs": (
                        DataPinBinding(
                            "target-callable_ref-out",
                            "callable_ref",
                            1,
                            "callable",
                            is_callable_ref=True,
                        ),
                    ),
                }
            )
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
            var = node("var", "var", data_out=(("value", "queue"),), variable_name="jobs")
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
            close = node(
                "close",
                "queue_close",
                exec_in=(0,),
                exec_out=(0,),
                data_in=(("queue", "queue"),),
            )
            start = node("start", "start", exec_out=(0,))
            fork = node("fork", "fork", exec_in=(0,), exec_out=(0, 1))
            join = node("join", "join", exec_in=(0, 1), exec_out=(0,))
            wires = [
                wire("w-sf", PinKind.EXEC, "start", "start-out-0", 0, "fork", "fork-in-0", 0),
                wire("w-fa", PinKind.EXEC, "fork", "fork-out-0", 0, "add", "add-in-0", 0),
                wire("w-aw", PinKind.EXEC, "add", "add-out-0", 0, "await", "await-in-0", 0),
                wire("w-ae", PinKind.EXEC, "await", "await-out-1", 1, "join", "join-in-0", 0),
                wire("w-fr", PinKind.EXEC, "fork", "fork-out-1", 1, "activation", "activation-in-0", 0),
                wire("w-ap", PinKind.EXEC, "activation", "activation-out-0", 0, "pop", "pop-in-0", 0),
                wire("w-pr", PinKind.EXEC, "pop", "pop-out-0", 0, "runner", "runner-in-0", 0),
                wire("w-rc", PinKind.EXEC, "runner", "runner-out-0", 0, "close", "close-in-0", 0),
                wire("w-cj", PinKind.EXEC, "close", "close-out-0", 0, "join", "join-in-1", 1),
                wire("w-aj", PinKind.DATA, "add", "add-job-out", 0, "await", "await-job-in", 0),
                wire("w-ta", PinKind.DATA, "target", "target-callable_ref-out", 0, "add", "add-callable-in", 1),
                wire("w-va", PinKind.DATA, "var", "var-value-out", 0, "add", "add-queue-in", 0),
                wire("w-vc", PinKind.DATA, "var", "var-value-out", 0, "activation", "activation-queue-in", 0),
                wire("w-vp", PinKind.DATA, "var", "var-value-out", 0, "pop", "pop-queue-in", 0),
                wire("w-vcl", PinKind.DATA, "var", "var-value-out", 0, "close", "close-queue-in", 0),
                wire("w-pc", PinKind.DATA, "pop", "pop-callable-out", 0, "runner", "runner-callable-in", 0),
            ]
            graph = BoundGraph(
                nodes=(
                    start, fork, target, var, add, await_node,
                    activation, pop, runner, close, join,
                ),
                wires=tuple(wires),
                variables=(GraphVariable(id="v-jobs", name="jobs", type="queue", capacity=8),),
            )
            previous = os.environ.get("SABER_THREADS")
            os.environ["SABER_THREADS"] = "1"
            try:
                result = run_graph(graph)
            finally:
                if previous is None:
                    os.environ.pop("SABER_THREADS", None)
                else:
                    os.environ["SABER_THREADS"] = previous
            await_records = [r for r in result.records if r.node_name == "await"]
            self.assertEqual(len(await_records), 1)
            self.assertIn("ValueError: boom", await_records[0].error or "")
            self.assertIn("join", [r.node_name for r in result.records])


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
