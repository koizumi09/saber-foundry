from __future__ import annotations

import json
import os
import tempfile
import unittest
from dataclasses import replace
from pathlib import Path

from saber_foundry.bind import (
    BoundGraph,
    BoundNode,
    BoundWire,
    DataPinBinding,
    ExecPinBinding,
)
from saber_foundry.catalog import CatalogError, ExecSpec, NodeSpec, PinSpec, load_catalog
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


class _FakeItem:
    def __init__(self, alive: bool = True) -> None:
        self.alive = alive

    def owner_alive(self) -> bool:
        return self.alive


class QueueWatchModelTest(unittest.TestCase):
    def test_snapshot_state_revision_and_waiters(self) -> None:
        from saber_foundry.runtime import _Queue

        queue = _Queue(2)
        snap = queue.snapshot()
        self.assertEqual((snap.state, snap.length, snap.revision), ("empty", 0, 0))

        first = _FakeItem()
        self.assertIsNone(queue.add(first))
        snap = queue.snapshot()
        self.assertEqual((snap.state, snap.length, snap.revision), ("partial", 1, 1))

        self.assertIsNone(queue.add(_FakeItem()))
        snap = queue.snapshot()
        self.assertEqual((snap.state, snap.length, snap.revision), ("full", 2, 2))
        self.assertEqual(queue.add(_FakeItem()), "queue is full")
        self.assertEqual(queue.snapshot().revision, 2)

        # Watch changes that keep the queue partial: the space waiter wakes on
        # the full -> partial pop and observes the new revision.
        seen: list[int] = []
        self.assertTrue(
            queue.register_waiter(7, lambda: seen.append(queue.snapshot().revision), for_space=True)
        )
        popped = queue.pop()
        self.assertIs(popped, first)
        self.assertEqual(seen, [3])
        snap = queue.snapshot()
        self.assertEqual((snap.state, snap.length, snap.revision), ("partial", 1, 3))

        queue.close()
        snap = queue.snapshot()
        self.assertEqual((snap.state, snap.length, snap.revision), ("closed", 1, 4))
        self.assertEqual(queue.add(_FakeItem()), "queue is closed")

    def test_space_waiters_all_wake_and_can_unregister(self) -> None:
        from saber_foundry.runtime import _Queue

        queue = _Queue(1)
        queue.add(_FakeItem())
        woke: list[int] = []
        self.assertTrue(queue.register_waiter(1, lambda: woke.append(1), for_space=True))
        self.assertTrue(queue.register_waiter(2, lambda: woke.append(2), for_space=True))
        queue.remove_waiter(2)
        queue.pop()
        self.assertEqual(woke, [1])

    def test_dead_items_bump_revision_and_wake_space_waiter(self) -> None:
        from saber_foundry.runtime import _Queue

        queue = _Queue(1)
        dead = _FakeItem(alive=True)
        queue.add(dead)
        woke: list[int] = []
        self.assertTrue(queue.register_waiter(3, lambda: woke.append(3), for_space=True))
        dead.alive = False
        snap = queue.snapshot()
        self.assertEqual((snap.state, snap.length, snap.revision), ("empty", 0, 2))
        self.assertEqual(woke, [3])

    def test_loads_on_full_backpressure_default_and_override(self) -> None:
        from saber_foundry.variables import load_graph_variables

        with tempfile.TemporaryDirectory() as tmp:
            graph = Path(tmp) / "flow.excalidraw"
            graph.write_text("{}", encoding="utf-8")
            (Path(tmp) / "flow.vars").write_text(
                '{"version":1,"variables":['
                '{"id":"v1","name":"jobs","type":"queue","initializer":{"kind":"queue","capacity":8,"onFull":"wait"}},'
                '{"id":"v2","name":"other","type":"queue"}'
                ']}',
                encoding="utf-8",
            )
            variables, diagnostics = load_graph_variables(graph)
            self.assertEqual(diagnostics, [])
            self.assertEqual(variables["jobs"].on_full, "wait")
            self.assertEqual(variables["other"].on_full, "error")

            (Path(tmp) / "flow.vars").write_text(
                '{"version":1,"variables":['
                '{"id":"v1","name":"jobs","type":"queue","initializer":{"kind":"queue","onFull":"drop"}}'
                ']}',
                encoding="utf-8",
            )
            variables, diagnostics = load_graph_variables(graph)
            self.assertEqual(variables["jobs"].on_full, "error")
            self.assertTrue(any(d.code == "vars-on-full" for d in diagnostics))


class QueueRevisionRuntimeTest(unittest.TestCase):
    def _callable_ref_target(self) -> BoundNode:
        return node(
            "target",
            "target",
            data_out=(),
            expose_reference=True,
        ).__class__(
            **{
                **{f: getattr(node("target", "target"), f) for f in node("target", "target").__slots__},
                "data_outputs": (
                    DataPinBinding(
                        "target-callable_ref-out",
                        "callable_ref",
                        0,
                        "callable",
                        is_callable_ref=True,
                    ),
                ),
                "expose_reference": True,
            }
        )

    def _queue_add_node(self, node_id: str = "add", *, with_error_pin: bool = False) -> BoundNode:
        bound = node(
            node_id,
            "queue_add",
            exec_in=(0,),
            exec_out=(0, 1),
            data_in=(("queue", "queue"), ("callable", "callable")),
            data_out=(("job", "job"),),
        )
        if with_error_pin:
            bound = replace(
                bound,
                exec_outputs=(
                    ExecPinBinding(f"{node_id}-out-0", 0),
                    ExecPinBinding(f"{node_id}-out-1", 1, is_error=True),
                ),
                data_outputs=(
                    *bound.data_outputs,
                    DataPinBinding(f"{node_id}-error-out", "error", 1, "string", is_error=True),
                ),
            )
        return bound

    def _queue_pop_node(self, node_id: str = "pop", *, with_error_pin: bool = True) -> BoundNode:
        bound = node(
            node_id,
            "queue_pop",
            exec_in=(0,),
            exec_out=(0, 1),
            data_in=(("queue", "queue"),),
            data_out=(("callable", "callable"),),
        )
        if with_error_pin:
            bound = replace(
                bound,
                exec_outputs=(
                    ExecPinBinding(f"{node_id}-out-0", 0),
                    ExecPinBinding(f"{node_id}-out-1", 1, is_error=True),
                ),
                data_outputs=(
                    *bound.data_outputs,
                    DataPinBinding(f"{node_id}-error-out", "error", 1, "string", is_error=True),
                ),
            )
        return bound

    def test_queue_wait_and_activation_emit_state_length_revision(self) -> None:
        target = self._callable_ref_target()
        var = node("var", "var", data_out=(("value", "queue"),), variable_name="jobs")
        add = self._queue_add_node("add", with_error_pin=True)
        wait = node(
            "wait",
            "queue_wait",
            exec_in=(0,),
            exec_out=(0,),
            data_in=(("queue", "queue"),),
            data_out=(("state", "string"), ("length", "int"), ("revision", "int")),
        )
        activation = node(
            "activation",
            "activation",
            exec_in=(0,),
            exec_out=(0, 1, 2),
            data_in=(("queue", "queue"),),
            data_out=(("state", "string"), ("length", "int"), ("revision", "int")),
        )
        pop = self._queue_pop_node("pop")
        ret = node("return", "return", exec_in=(0,))
        start = node("start", "start", exec_out=(0,))
        graph = BoundGraph(
            nodes=(start, target, var, add, wait, activation, pop, ret),
            wires=(
                wire("w-si", PinKind.EXEC, "start", "start-out-0", 0, "add", "add-in-0", 0),
                wire("w-aw", PinKind.EXEC, "add", "add-out-0", 0, "wait", "wait-in-0", 0),
                wire("w-wa", PinKind.EXEC, "wait", "wait-out-0", 0, "activation", "activation-in-0", 0),
                wire("w-ap", PinKind.EXEC, "activation", "activation-out-0", 0, "pop", "pop-in-0", 0),
                wire("w-pr", PinKind.EXEC, "pop", "pop-out-0", 0, "return", "return-in-0", 0),
                wire("w-va", PinKind.DATA, "var", "var-value-out", 0, "add", "add-queue-in", 0),
                wire("w-vw", PinKind.DATA, "var", "var-value-out", 0, "wait", "wait-queue-in", 0),
                wire("w-vac", PinKind.DATA, "var", "var-value-out", 0, "activation", "activation-queue-in", 0),
                wire("w-vp", PinKind.DATA, "var", "var-value-out", 0, "pop", "pop-queue-in", 0),
                wire("w-ta", PinKind.DATA, "target", "target-callable_ref-out", 0, "add", "add-callable-in", 1),
            ),
            variables=(GraphVariable(id="v-jobs", name="jobs", type="queue", capacity=2),),
        )
        result = run_graph(graph)
        wait_record = next(r for r in result.records if r.node_name == "queue_wait")
        activation_record = next(r for r in result.records if r.node_name == "activation")
        self.assertEqual(wait_record.outputs, ("partial", 1, 1))
        self.assertEqual(activation_record.outputs, ("partial", 1, 1))

    def test_queue_pop_failure_exposes_error_reason_pin(self) -> None:
        var = node("var", "var", data_out=(("value", "queue"),), variable_name="jobs")
        pop = self._queue_pop_node("pop", with_error_pin=True)
        ret = node("return", "return", exec_in=(0,), data_in=(("error", "string"),))
        start = node("start", "start", exec_out=(0,))
        graph = BoundGraph(
            nodes=(start, var, pop, ret),
            wires=(
                wire("w-sp", PinKind.EXEC, "start", "start-out-0", 0, "pop", "pop-in-0", 0),
                wire("w-pe", PinKind.EXEC, "pop", "pop-out-1", 1, "return", "return-in-0", 0),
                wire("w-vp", PinKind.DATA, "var", "var-value-out", 0, "pop", "pop-queue-in", 0),
                wire("w-err", PinKind.DATA, "pop", "pop-error-out", 1, "return", "return-error-in", 0),
            ),
            variables=(GraphVariable(id="v-jobs", name="jobs", type="queue", capacity=2),),
        )
        result = run_graph(graph)
        self.assertEqual(result.outputs, ("queue is empty",))

    def test_queue_add_backpressure_wait_is_cooperative(self) -> None:
        target = self._callable_ref_target()
        var = node("var", "var", data_out=(("value", "queue"),), variable_name="jobs")
        start = node("start", "start", exec_out=(0,))
        fork = node("fork", "fork", exec_in=(0,), exec_out=(0, 1))
        join = node("join", "join", exec_in=(0, 1), exec_out=(0,))
        add1 = self._queue_add_node("add1", with_error_pin=True)
        add2 = self._queue_add_node("add2", with_error_pin=True)
        close = node(
            "close", "queue_close", exec_in=(0,), exec_out=(0,),
            data_in=(("queue", "queue"),),
        )
        wait = node(
            "wait", "queue_wait", exec_in=(0,), exec_out=(0,),
            data_in=(("queue", "queue"),),
            data_out=(("state", "string"), ("length", "int"), ("revision", "int")),
        )
        pop = self._queue_pop_node("pop")
        graph = BoundGraph(
            nodes=(start, fork, join, target, var, add1, add2, close, wait, pop),
            wires=(
                wire("w-sf", PinKind.EXEC, "start", "start-out-0", 0, "fork", "fork-in-0", 0),
                wire("w-f1", PinKind.EXEC, "fork", "fork-out-0", 0, "add1", "add1-in-0", 0),
                wire("w-f2", PinKind.EXEC, "fork", "fork-out-1", 1, "wait", "wait-in-0", 0),
                wire("w-12", PinKind.EXEC, "add1", "add1-out-0", 0, "add2", "add2-in-0", 0),
                wire("w-2c", PinKind.EXEC, "add2", "add2-out-0", 0, "close", "close-in-0", 0),
                wire("w-cj", PinKind.EXEC, "close", "close-out-0", 0, "join", "join-in-0", 0),
                wire("w-wp", PinKind.EXEC, "wait", "wait-out-0", 0, "pop", "pop-in-0", 0),
                wire("w-pj", PinKind.EXEC, "pop", "pop-out-0", 0, "join", "join-in-1", 1),
                wire("w-v1", PinKind.DATA, "var", "var-value-out", 0, "add1", "add1-queue-in", 0),
                wire("w-v2", PinKind.DATA, "var", "var-value-out", 0, "add2", "add2-queue-in", 0),
                wire("w-vw", PinKind.DATA, "var", "var-value-out", 0, "wait", "wait-queue-in", 0),
                wire("w-vp", PinKind.DATA, "var", "var-value-out", 0, "pop", "pop-queue-in", 0),
                wire("w-vc", PinKind.DATA, "var", "var-value-out", 0, "close", "close-queue-in", 0),
                wire("w-t1", PinKind.DATA, "target", "target-callable_ref-out", 0, "add1", "add1-callable-in", 1),
                wire("w-t2", PinKind.DATA, "target", "target-callable_ref-out", 0, "add2", "add2-callable-in", 1),
            ),
            variables=(
                GraphVariable(id="v-jobs", name="jobs", type="queue", capacity=1, on_full="wait"),
            ),
        )
        result = run_graph(graph)
        add_records = [r for r in result.records if r.node_name == "queue_add"]
        self.assertEqual(len(add_records), 2)
        self.assertTrue(all(r.error is None for r in add_records))
        self.assertEqual(sum(1 for r in result.records if r.node_name == "queue_pop"), 1)
        self.assertIn("join", [r.node_id for r in result.records])

    def test_queue_add_full_error_by_default_reports_reason(self) -> None:
        target = self._callable_ref_target()
        var = node("var", "var", data_out=(("value", "queue"),), variable_name="jobs")
        start = node("start", "start", exec_out=(0,))
        add1 = self._queue_add_node("add1", with_error_pin=True)
        add2 = self._queue_add_node("add2", with_error_pin=True)
        ret = node("return", "return", exec_in=(0,), data_in=(("error", "string"),))
        graph = BoundGraph(
            nodes=(start, var, add1, add2, target, ret),
            wires=(
                wire("w-s1", PinKind.EXEC, "start", "start-out-0", 0, "add1", "add1-in-0", 0),
                wire("w-12", PinKind.EXEC, "add1", "add1-out-0", 0, "add2", "add2-in-0", 0),
                wire("w-2e", PinKind.EXEC, "add2", "add2-out-1", 1, "return", "return-in-0", 0),
                wire("w-v1", PinKind.DATA, "var", "var-value-out", 0, "add1", "add1-queue-in", 0),
                wire("w-v2", PinKind.DATA, "var", "var-value-out", 0, "add2", "add2-queue-in", 0),
                wire("w-t1", PinKind.DATA, "target", "target-callable_ref-out", 0, "add1", "add1-callable-in", 1),
                wire("w-t2", PinKind.DATA, "target", "target-callable_ref-out", 0, "add2", "add2-callable-in", 1),
                wire("w-err", PinKind.DATA, "add2", "add2-error-out", 1, "return", "return-error-in", 0),
            ),
            variables=(GraphVariable(id="v-jobs", name="jobs", type="queue", capacity=1),),
        )
        result = run_graph(graph)
        self.assertEqual(result.outputs, ("queue is full",))

    def test_second_await_of_same_job_is_rejected(self) -> None:
        target = self._callable_ref_target()
        var = node("var", "var", data_out=(("value", "queue"),), variable_name="jobs")
        add = self._queue_add_node("add", with_error_pin=True)
        start = node("start", "start", exec_out=(0,))
        fork = node("fork", "fork", exec_in=(0,), exec_out=(0, 1))
        join = node("join", "join", exec_in=(0, 1), exec_out=(0,))
        await1 = node(
            "await1", "await", exec_in=(0,), exec_out=(0, 1),
            data_in=(("job", "job"),),
            data_out=(("result", "any"), ("error", "string")),
        )
        await2 = node(
            "await2", "await", exec_in=(0,), exec_out=(0, 1),
            data_in=(("job", "job"),),
            data_out=(("result", "any"), ("error", "string")),
        )
        graph = BoundGraph(
            nodes=(start, target, var, add, fork, join, await1, await2),
            wires=(
                wire("w-sa", PinKind.EXEC, "start", "start-out-0", 0, "add", "add-in-0", 0),
                wire("w-af", PinKind.EXEC, "add", "add-out-0", 0, "fork", "fork-in-0", 0),
                wire("w-f1", PinKind.EXEC, "fork", "fork-out-0", 0, "await1", "await1-in-0", 0),
                wire("w-f2", PinKind.EXEC, "fork", "fork-out-1", 1, "await2", "await2-in-0", 0),
                wire("w-1j", PinKind.EXEC, "await1", "await1-out-0", 0, "join", "join-in-0", 0),
                wire("w-2j", PinKind.EXEC, "await2", "await2-out-0", 0, "join", "join-in-1", 0),
                wire("w-va", PinKind.DATA, "var", "var-value-out", 0, "add", "add-queue-in", 0),
                wire("w-ta", PinKind.DATA, "target", "target-callable_ref-out", 0, "add", "add-callable-in", 1),
                wire("w-aj1", PinKind.DATA, "add", "add-job-out", 0, "await1", "await1-job-in", 0),
                wire("w-aj2", PinKind.DATA, "add", "add-job-out", 0, "await2", "await2-job-in", 0),
            ),
            variables=(GraphVariable(id="v-jobs", name="jobs", type="queue", capacity=2),),
        )
        with self.assertRaisesRegex(ExecutionError, "already awaited"):
            run_graph(graph)

    def test_script_node_rejects_resource_handle_at_runtime(self) -> None:
        with tempfile.TemporaryDirectory() as tmp:
            script = Path(tmp) / "handle.py"
            script.write_text("def handle(x):\n    return x\n", encoding="utf-8")
            spec = NodeSpec(
                name="handle",
                language="python",
                language_version="3.14",
                script=script,
                exec=ExecSpec(1, 1),
                inputs=(PinSpec("x", "any"),),
                outputs=(PinSpec("result", "any"),),
            )
            var = node("var", "var", data_out=(("value", "queue"),), variable_name="jobs")
            handle = node(
                "handle", "handle", definition=spec,
                exec_in=(0,), exec_out=(0,),
                data_in=(("x", "any"),),
                data_out=(("result", "any"),),
            )
            start = node("start", "start", exec_out=(0,))
            graph = BoundGraph(
                nodes=(start, var, handle),
                wires=(
                    wire("w-sh", PinKind.EXEC, "start", "start-out-0", 0, "handle", "handle-in-0", 0),
                    wire("w-vh", PinKind.DATA, "var", "var-value-out", 0, "handle", "handle-x-in", 0),
                ),
                variables=(GraphVariable(id="v-jobs", name="jobs", type="queue", capacity=2),),
            )
            with self.assertRaisesRegex(ExecutionError, "resource handle"):
                run_graph(graph)

    def test_multiple_independent_runners_consume_queue_items_once(self) -> None:
        with tempfile.TemporaryDirectory() as tmp:
            script = Path(tmp) / "work.py"
            script.write_text("def work():\n    return 7\n", encoding="utf-8")
            spec = NodeSpec(
                name="work",
                language="python",
                language_version="3.14",
                script=script,
                exec=ExecSpec(0, 0),
                inputs=(),
                outputs=(PinSpec("result", "int"),),
            )
            target = replace(
                node("target", "work", definition=spec, data_out=(), expose_reference=True),
                data_outputs=(
                    DataPinBinding("target-result-out", "result", 0, "int"),
                    DataPinBinding(
                        "target-callable_ref-out", "callable_ref", 1, "callable",
                        is_callable_ref=True,
                    ),
                ),
            )
            var = node("var", "var", data_out=(("value", "queue"),), variable_name="jobs")
            start = node("start", "start", exec_out=(0,))
            add1 = self._queue_add_node("add1", with_error_pin=True)
            add2 = self._queue_add_node("add2", with_error_pin=True)
            close = node(
                "close", "queue_close", exec_in=(0,), exec_out=(0,),
                data_in=(("queue", "queue"),),
            )
            fork = node("fork", "fork", exec_in=(0,), exec_out=(0, 1))
            join = node("join", "join", exec_in=(0, 1), exec_out=(0,))
            wait1 = node("wait1", "queue_wait", exec_in=(0,), exec_out=(0,), data_in=(("queue", "queue"),), data_out=(("state", "string"), ("length", "int"), ("revision", "int")))
            wait2 = node("wait2", "queue_wait", exec_in=(0,), exec_out=(0,), data_in=(("queue", "queue"),), data_out=(("state", "string"), ("length", "int"), ("revision", "int")))
            pop1 = self._queue_pop_node("pop1")
            pop2 = self._queue_pop_node("pop2")
            runner1 = node("runner1", "callable_runner", exec_in=(0,), exec_out=(0,), data_in=(("callable", "callable"),))
            runner2 = node("runner2", "callable_runner", exec_in=(0,), exec_out=(0,), data_in=(("callable", "callable"),))
            graph = BoundGraph(
                nodes=(start, target, var, add1, add2, close, fork, join, wait1, wait2, pop1, pop2, runner1, runner2),
                wires=(
                    wire("w-s1", PinKind.EXEC, "start", "start-out-0", 0, "add1", "add1-in-0", 0),
                    wire("w-12", PinKind.EXEC, "add1", "add1-out-0", 0, "add2", "add2-in-0", 0),
                    wire("w-2c", PinKind.EXEC, "add2", "add2-out-0", 0, "close", "close-in-0", 0),
                    wire("w-cf", PinKind.EXEC, "close", "close-out-0", 0, "fork", "fork-in-0", 0),
                    wire("w-f1", PinKind.EXEC, "fork", "fork-out-0", 0, "wait1", "wait1-in-0", 0),
                    wire("w-f2", PinKind.EXEC, "fork", "fork-out-1", 1, "wait2", "wait2-in-0", 0),
                    wire("w-wp1", PinKind.EXEC, "wait1", "wait1-out-0", 0, "pop1", "pop1-in-0", 0),
                    wire("w-wp2", PinKind.EXEC, "wait2", "wait2-out-0", 0, "pop2", "pop2-in-0", 0),
                    wire("w-pr1", PinKind.EXEC, "pop1", "pop1-out-0", 0, "runner1", "runner1-in-0", 0),
                    wire("w-pr2", PinKind.EXEC, "pop2", "pop2-out-0", 0, "runner2", "runner2-in-0", 0),
                    wire("w-r1j", PinKind.EXEC, "runner1", "runner1-out-0", 0, "join", "join-in-0", 0),
                    wire("w-r2j", PinKind.EXEC, "runner2", "runner2-out-0", 0, "join", "join-in-1", 1),
                    wire("w-v1", PinKind.DATA, "var", "var-value-out", 0, "add1", "add1-queue-in", 0),
                    wire("w-v2", PinKind.DATA, "var", "var-value-out", 0, "add2", "add2-queue-in", 0),
                    wire("w-vc", PinKind.DATA, "var", "var-value-out", 0, "close", "close-queue-in", 0),
                    wire("w-vw1", PinKind.DATA, "var", "var-value-out", 0, "wait1", "wait1-queue-in", 0),
                    wire("w-vw2", PinKind.DATA, "var", "var-value-out", 0, "wait2", "wait2-queue-in", 0),
                    wire("w-vp1", PinKind.DATA, "var", "var-value-out", 0, "pop1", "pop1-queue-in", 0),
                    wire("w-vp2", PinKind.DATA, "var", "var-value-out", 0, "pop2", "pop2-queue-in", 0),
                    wire("w-t1", PinKind.DATA, "target", "target-callable_ref-out", 1, "add1", "add1-callable-in", 1),
                    wire("w-t2", PinKind.DATA, "target", "target-callable_ref-out", 1, "add2", "add2-callable-in", 1),
                    wire("w-pc1", PinKind.DATA, "pop1", "pop1-callable-out", 0, "runner1", "runner1-callable-in", 0),
                    wire("w-pc2", PinKind.DATA, "pop2", "pop2-callable-out", 0, "runner2", "runner2-callable-in", 0),
                ),
                variables=(GraphVariable(id="v-jobs", name="jobs", type="queue", capacity=4),),
            )
            result = run_graph(graph)
            names = [r.node_name for r in result.records]
            self.assertEqual(names.count("queue_pop"), 2)
            self.assertEqual(names.count("work"), 2)
            self.assertIn("join", names)


class ResourceCatalogTest(unittest.TestCase):
    def test_catalog_rejects_resource_handle_on_script_but_allows_graph(self) -> None:
        with tempfile.TemporaryDirectory() as tmp:
            root = Path(tmp)
            script = root / "lib.py"
            script.write_text("def handle(q):\n    return q\n", encoding="utf-8")
            (root / "inner.excalidraw").write_text("{}", encoding="utf-8")
            catalog = root / ".saber"
            catalog.write_text(
                json.dumps(
                    {
                        "nodes": {
                            "handle": {
                                "language": "python",
                                "languageVersion": "3.14",
                                "script": "lib.py",
                                "exec": {"in": 1, "out": 1},
                                "inputs": [{"name": "q", "type": "queue"}],
                                "outputs": [],
                            }
                        }
                    }
                ),
                encoding="utf-8",
            )
            with self.assertRaisesRegex(CatalogError, "resource type"):
                load_catalog(catalog)
            catalog.write_text(
                json.dumps(
                    {
                        "nodes": {
                            "wrapper": {
                                "kind": "graph",
                                "graph": "inner.excalidraw",
                                "exec": {"in": 1, "out": 1},
                                "inputs": [{"name": "q", "type": "queue"}],
                                "outputs": [{"name": "job", "type": "job"}],
                            }
                        }
                    }
                ),
                encoding="utf-8",
            )
            loaded = load_catalog(catalog)
            self.assertEqual(loaded.nodes["wrapper"].inputs[0].type, "queue")
            self.assertEqual(loaded.nodes["wrapper"].outputs[0].type, "job")



class RunLimitsTest(unittest.TestCase):
    def _loop_graph(self, script_body: str) -> BoundGraph:
        tmp = tempfile.TemporaryDirectory()
        self.addCleanup(tmp.cleanup)
        script = Path(tmp.name) / "spin.py"
        script.write_text(script_body, encoding="utf-8")
        spec = NodeSpec(
            name="spin",
            language="python",
            language_version="3.14",
            script=script,
            exec=ExecSpec(1, 1),
            inputs=(),
            outputs=(),
        )
        spin = node(
            "spin", "spin", definition=spec, exec_in=(0,), exec_out=(0,)
        )
        start = node("start", "start", exec_out=(0,))
        return BoundGraph(
            nodes=(start, spin),
            wires=(
                wire("w-s", PinKind.EXEC, "start", "start-out-0", 0, "spin", "spin-in-0", 0),
                wire("w-loop", PinKind.EXEC, "spin", "spin-out-0", 0, "spin", "spin-in-0", 0),
            ),
        )

    def test_step_limit_stops_infinite_exec_cycle(self) -> None:
        graph = self._loop_graph("def spin():\n    return None\n")
        with self.assertRaisesRegex(ExecutionError, "step limit exceeded"):
            run_graph(graph, max_steps=12)

    def test_timeout_stops_long_running_cycle(self) -> None:
        import time
        graph = self._loop_graph("import time\n\ndef spin():\n    time.sleep(0.05)\n")
        started = time.monotonic()
        with self.assertRaisesRegex(ExecutionError, "timeout: graph execution exceeded"):
            run_graph(graph, timeout_seconds=0.01)
        self.assertLess(time.monotonic() - started, 2.0)

    def test_cancel_event_stops_before_and_during_nodes(self) -> None:
        import threading
        graph = self._loop_graph("import time\n\ndef spin():\n    time.sleep(0.05)\n")
        event = threading.Event()
        event.set()
        with self.assertRaisesRegex(ExecutionError, "cancelled"):
            run_graph(graph, cancel_event=event)

        event2 = threading.Event()
        def cancel_soon():
            event2.set()
        timer = threading.Timer(0.01, cancel_soon)
        timer.start()
        try:
            with self.assertRaisesRegex(ExecutionError, "cancelled"):
                run_graph(graph, cancel_event=event2)
        finally:
            timer.cancel()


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
