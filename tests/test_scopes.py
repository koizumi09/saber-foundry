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
from saber_foundry.runtime import _Runtime, run_graph


def node(
    node_id: str,
    name: str,
    *,
    definition: NodeSpec | None = None,
    exec_in: tuple[int, ...] = (),
    exec_out: tuple[int, ...] = (),
    data_in: tuple[tuple[str, str], ...] = (),
    data_out: tuple[tuple[str, str], ...] = (),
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


def script_spec(
    root: Path,
    name: str,
    source: str,
    *,
    inputs: tuple[PinSpec, ...] = (),
    outputs: tuple[PinSpec, ...] = (),
    exec_in: int = 1,
    exec_out: int = 1,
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


class SequenceScopeTest(unittest.TestCase):
    def test_later_sequence_branch_reads_previous_branch_output(self) -> None:
        with tempfile.TemporaryDirectory() as tmp:
            root = Path(tmp)
            first_spec = script_spec(
                root,
                "first",
                "def first():\n    return 10\n",
                outputs=(PinSpec("value", "int"),),
            )
            second_spec = script_spec(
                root,
                "second",
                "def second(value):\n    return value + 5\n",
                inputs=(PinSpec("value", "int"),),
                outputs=(PinSpec("result", "int"),),
            )
            start = node("start", "start", exec_out=(0,))
            sequence = node(
                "sequence", "sequence", exec_in=(0,), exec_out=(0, 1)
            )
            first = node(
                "first",
                "first",
                definition=first_spec,
                exec_in=(0,),
                exec_out=(0,),
                data_out=(("value", "int"),),
            )
            second = node(
                "second",
                "second",
                definition=second_spec,
                exec_in=(0,),
                exec_out=(0,),
                data_in=(("value", "int"),),
                data_out=(("result", "int"),),
            )
            ret = node(
                "return",
                "return",
                exec_in=(0,),
                data_in=(("result", "int"),),
            )
            graph = BoundGraph(
                nodes=(start, sequence, first, second, ret),
                wires=(
                    wire("w-ss", PinKind.EXEC, "start", "start-out-0", 0, "sequence", "sequence-in-0", 0),
                    wire("w-s1", PinKind.EXEC, "sequence", "sequence-out-0", 0, "first", "first-in-0", 0),
                    wire("w-s2", PinKind.EXEC, "sequence", "sequence-out-1", 1, "second", "second-in-0", 0),
                    wire("w-12", PinKind.DATA, "first", "first-value-out", 0, "second", "second-value-in", 0),
                    wire("w-2r", PinKind.EXEC, "second", "second-out-0", 0, "return", "return-in-0", 0),
                    wire("w-2v", PinKind.DATA, "second", "second-result-out", 0, "return", "return-result-in", 0),
                ),
            )
            result = run_graph(graph)
            self.assertEqual(result.outputs, (15,))
            self.assertEqual(result.output_names, ("result",))


class LoopScopeTest(unittest.TestCase):
    def test_loop_with_fork_join_keeps_iterations_isolated(self) -> None:
        with tempfile.TemporaryDirectory() as tmp:
            root = Path(tmp)
            step_spec = script_spec(
                root,
                "step",
                "counter = 0\n"
                "def step():\n"
                "    global counter\n"
                "    counter += 1\n"
                "    return [counter], counter < 3\n",
                outputs=(PinSpec("items", "list<int>"), PinSpec("keep", "bool")),
            )
            left_spec = script_spec(
                root,
                "left",
                "def left(items):\n    items.append(10)\n    return items\n",
                inputs=(PinSpec("items", "list<int>"),),
                outputs=(PinSpec("result", "list<int>"),),
            )
            right_spec = script_spec(
                root,
                "right",
                "def right(items):\n    items.append(20)\n    return items\n",
                inputs=(PinSpec("items", "list<int>"),),
                outputs=(PinSpec("result", "list<int>"),),
            )
            start = node("start", "start", exec_out=(0,))
            step = node(
                "step",
                "step",
                definition=step_spec,
                exec_in=(0,),
                exec_out=(0,),
                data_out=(("items", "list<int>"), ("keep", "bool")),
            )
            fork = node("fork", "fork", exec_in=(0,), exec_out=(0, 1))
            left = node(
                "left",
                "left",
                definition=left_spec,
                exec_in=(0,),
                exec_out=(0,),
                data_in=(("items", "list<int>"),),
                data_out=(("result", "list<int>"),),
            )
            right = node(
                "right",
                "right",
                definition=right_spec,
                exec_in=(0,),
                exec_out=(0,),
                data_in=(("items", "list<int>"),),
                data_out=(("result", "list<int>"),),
            )
            join = node("join", "join", exec_in=(0, 1), exec_out=(0,))
            branch = node(
                "branch",
                "branch",
                exec_in=(0,),
                exec_out=(0, 1),
                data_in=(("condition", "bool"),),
            )
            ret = node(
                "return",
                "return",
                exec_in=(0,),
                data_in=(
                    ("items", "list<int>"),
                    ("left", "list<int>"),
                    ("right", "list<int>"),
                ),
            )
            graph = BoundGraph(
                nodes=(start, step, fork, left, right, join, branch, ret),
                wires=(
                    wire("w-ss", PinKind.EXEC, "start", "start-out-0", 0, "step", "step-in-0", 0),
                    wire("w-sf", PinKind.EXEC, "step", "step-out-0", 0, "fork", "fork-in-0", 0),
                    wire("w-fl", PinKind.EXEC, "fork", "fork-out-0", 0, "left", "left-in-0", 0),
                    wire("w-fr", PinKind.EXEC, "fork", "fork-out-1", 1, "right", "right-in-0", 0),
                    wire("w-lj", PinKind.EXEC, "left", "left-out-0", 0, "join", "join-in-0", 0),
                    wire("w-rj", PinKind.EXEC, "right", "right-out-0", 0, "join", "join-in-1", 1),
                    wire("w-jb", PinKind.EXEC, "join", "join-out-0", 0, "branch", "branch-in-0", 0),
                    wire("w-bt", PinKind.EXEC, "branch", "branch-out-0", 0, "step", "step-in-0", 0),
                    wire("w-bf", PinKind.EXEC, "branch", "branch-out-1", 1, "return", "return-in-0", 0),
                    wire("w-si", PinKind.DATA, "step", "step-items-out", 0, "left", "left-items-in", 0),
                    wire("w-sr", PinKind.DATA, "step", "step-items-out", 0, "right", "right-items-in", 0),
                    wire("w-sb", PinKind.DATA, "step", "step-keep-out", 1, "branch", "branch-condition-in", 0),
                    wire("w-ri", PinKind.DATA, "step", "step-items-out", 0, "return", "return-items-in", 0),
                    wire("w-rl", PinKind.DATA, "left", "left-result-out", 0, "return", "return-left-in", 1),
                    wire("w-rr", PinKind.DATA, "right", "right-result-out", 0, "return", "return-right-in", 2),
                ),
            )
            result = run_graph(graph)
            self.assertEqual(result.outputs, ([3], [3, 10], [3, 20]))
            names = [record.node_name for record in result.records]
            self.assertEqual(names.count("step"), 3)
            self.assertEqual(names.count("join"), 3)
            self.assertEqual(names.count("left"), 3)
            self.assertEqual(names.count("right"), 3)

    def test_iteration_in_place_mutation_persists_without_rewriting_parent(self) -> None:
        with tempfile.TemporaryDirectory() as tmp:
            root = Path(tmp)
            tick_spec = script_spec(
                root,
                "tick",
                "counter = 0\n"
                "def tick():\n"
                "    global counter\n"
                "    counter += 1\n"
                "    return counter == 1, counter < 4\n",
                outputs=(PinSpec("first", "bool"), PinSpec("keep", "bool")),
            )
            seed_spec = script_spec(
                root,
                "seed",
                "def seed():\n    return [0]\n",
                outputs=(PinSpec("value", "list<int>"),),
            )
            mutate_spec = script_spec(
                root,
                "mutate",
                "def mutate(value):\n    value.append(len(value))\n",
                inputs=(PinSpec("value", "list<int>"),),
                outputs=(),
            )
            start = node("start", "start", exec_out=(0,))
            tick = node(
                "tick",
                "tick",
                definition=tick_spec,
                exec_in=(0,),
                exec_out=(0,),
                data_out=(("first", "bool"), ("keep", "bool")),
            )
            first_branch = node(
                "first-branch",
                "branch",
                exec_in=(0,),
                exec_out=(0, 1),
                data_in=(("condition", "bool"),),
            )
            seed = node(
                "seed",
                "seed",
                definition=seed_spec,
                exec_in=(0,),
                exec_out=(0,),
                data_out=(("value", "list<int>"),),
            )
            mutate = node(
                "mutate",
                "mutate",
                definition=mutate_spec,
                exec_in=(0,),
                exec_out=(0,),
                data_in=(("value", "list<int>"),),
            )
            continue1 = node(
                "continue1",
                "branch",
                exec_in=(0,),
                exec_out=(0, 1),
                data_in=(("condition", "bool"),),
            )
            continue2 = node(
                "continue2",
                "branch",
                exec_in=(0,),
                exec_out=(0, 1),
                data_in=(("condition", "bool"),),
            )
            ret = node(
                "return",
                "return",
                exec_in=(0,),
                data_in=(("value", "list<int>"),),
            )
            graph = BoundGraph(
                nodes=(start, tick, first_branch, seed, mutate, continue1, continue2, ret),
                wires=(
                    wire("w-st", PinKind.EXEC, "start", "start-out-0", 0, "tick", "tick-in-0", 0),
                    wire("w-tb", PinKind.EXEC, "tick", "tick-out-0", 0, "first-branch", "first-branch-in-0", 0),
                    wire("w-bs", PinKind.EXEC, "first-branch", "first-branch-out-0", 0, "seed", "seed-in-0", 0),
                    wire("w-bm", PinKind.EXEC, "first-branch", "first-branch-out-1", 1, "mutate", "mutate-in-0", 0),
                    wire("w-sc", PinKind.EXEC, "seed", "seed-out-0", 0, "continue1", "continue1-in-0", 0),
                    wire("w-mc", PinKind.EXEC, "mutate", "mutate-out-0", 0, "continue2", "continue2-in-0", 0),
                    wire("w-c1t", PinKind.EXEC, "continue1", "continue1-out-0", 0, "tick", "tick-in-0", 0),
                    wire("w-c1f", PinKind.EXEC, "continue1", "continue1-out-1", 1, "return", "return-in-0", 0),
                    wire("w-c2t", PinKind.EXEC, "continue2", "continue2-out-0", 0, "tick", "tick-in-0", 0),
                    wire("w-c2f", PinKind.EXEC, "continue2", "continue2-out-1", 1, "return", "return-in-0", 0),
                    wire("w-tf", PinKind.DATA, "tick", "tick-first-out", 0, "first-branch", "first-branch-condition-in", 0),
                    wire("w-tk", PinKind.DATA, "tick", "tick-keep-out", 1, "continue1", "continue1-condition-in", 0),
                    wire("w-tk2", PinKind.DATA, "tick", "tick-keep-out", 1, "continue2", "continue2-condition-in", 0),
                    wire("w-sm", PinKind.DATA, "seed", "seed-value-out", 0, "mutate", "mutate-value-in", 0),
                    wire("w-sr", PinKind.DATA, "seed", "seed-value-out", 0, "return", "return-value-in", 0),
                ),
            )
            runtime = _Runtime(graph)
            result = runtime.run()
            self.assertEqual(result.outputs, ([0, 1, 2, 3],))
            self.assertEqual(runtime._root_scope.values["seed"], ([0],))


class PureCacheScopeTest(unittest.TestCase):
    def test_pure_cache_reused_within_iteration_and_refreshed_next_iteration(self) -> None:
        with tempfile.TemporaryDirectory() as tmp:
            root = Path(tmp)
            step_spec = script_spec(
                root,
                "step",
                "counter = 0\n"
                "def step():\n"
                "    global counter\n"
                "    counter += 1\n"
                "    return counter, counter < 3\n",
                outputs=(PinSpec("counter", "int"), PinSpec("keep", "bool")),
            )
            double_spec = script_spec(
                root,
                "double",
                "def double(value):\n    return value * 2\n",
                inputs=(PinSpec("value", "int"),),
                outputs=(PinSpec("result", "int"),),
                exec_in=0,
                exec_out=0,
            )
            observe_spec = script_spec(
                root,
                "observe",
                "def observe(value):\n    return None\n",
                inputs=(PinSpec("value", "int"),),
                outputs=(),
            )
            start = node("start", "start", exec_out=(0,))
            step = node(
                "step",
                "step",
                definition=step_spec,
                exec_in=(0,),
                exec_out=(0,),
                data_out=(("counter", "int"), ("keep", "bool")),
            )
            double = node(
                "double",
                "double",
                definition=double_spec,
                data_in=(("value", "int"),),
                data_out=(("result", "int"),),
            )
            observe1 = node(
                "observe1",
                "observe",
                definition=observe_spec,
                exec_in=(0,),
                exec_out=(0,),
                data_in=(("value", "int"),),
            )
            observe2 = node(
                "observe2",
                "observe",
                definition=observe_spec,
                exec_in=(0,),
                exec_out=(0,),
                data_in=(("value", "int"),),
            )
            branch = node(
                "branch",
                "branch",
                exec_in=(0,),
                exec_out=(0, 1),
                data_in=(("condition", "bool"),),
            )
            graph = BoundGraph(
                nodes=(start, step, double, observe1, observe2, branch),
                wires=(
                    wire("w-ss", PinKind.EXEC, "start", "start-out-0", 0, "step", "step-in-0", 0),
                    wire("w-so1", PinKind.EXEC, "step", "step-out-0", 0, "observe1", "observe1-in-0", 0),
                    wire("w-o12", PinKind.EXEC, "observe1", "observe1-out-0", 0, "observe2", "observe2-in-0", 0),
                    wire("w-o2b", PinKind.EXEC, "observe2", "observe2-out-0", 0, "branch", "branch-in-0", 0),
                    wire("w-bs", PinKind.EXEC, "branch", "branch-out-0", 0, "step", "step-in-0", 0),
                    wire("w-sc", PinKind.DATA, "step", "step-counter-out", 0, "double", "double-value-in", 0),
                    wire("w-d1", PinKind.DATA, "double", "double-result-out", 0, "observe1", "observe1-value-in", 0),
                    wire("w-d2", PinKind.DATA, "double", "double-result-out", 0, "observe2", "observe2-value-in", 0),
                    wire("w-sb", PinKind.DATA, "step", "step-keep-out", 1, "branch", "branch-condition-in", 0),
                ),
            )
            result = run_graph(graph)
            pure_records = [r for r in result.records if r.node_name == "double"]
            self.assertEqual([r.outputs for r in pure_records], [(2,), (4,), (6,)])
            observe_inputs = [r.inputs for r in result.records if r.node_name == "observe"]
            self.assertEqual(observe_inputs, [(2,), (2,), (4,), (4,), (6,), (6,)])


class SequenceLoopScopeTest(unittest.TestCase):
    def test_loop_through_sequence_keeps_iteration_values(self) -> None:
        with tempfile.TemporaryDirectory() as tmp:
            root = Path(tmp)
            step_spec = script_spec(
                root,
                "step",
                "counter = 0\n"
                "def step():\n"
                "    global counter\n"
                "    counter += 1\n"
                "    return counter, counter < 3\n",
                outputs=(PinSpec("counter", "int"), PinSpec("keep", "bool")),
            )
            a_spec = script_spec(
                root,
                "a",
                "def a(counter):\n    return counter * 10\n",
                inputs=(PinSpec("counter", "int"),),
                outputs=(PinSpec("result", "int"),),
            )
            start = node("start", "start", exec_out=(0,))
            step = node(
                "step",
                "step",
                definition=step_spec,
                exec_in=(0,),
                exec_out=(0,),
                data_out=(("counter", "int"), ("keep", "bool")),
            )
            sequence = node(
                "sequence", "sequence", exec_in=(0,), exec_out=(0, 1)
            )
            a = node(
                "a",
                "a",
                definition=a_spec,
                exec_in=(0,),
                exec_out=(0,),
                data_in=(("counter", "int"),),
                data_out=(("result", "int"),),
            )
            branch = node(
                "branch",
                "branch",
                exec_in=(0,),
                exec_out=(0, 1),
                data_in=(("condition", "bool"),),
            )
            ret = node(
                "return",
                "return",
                exec_in=(0,),
                data_in=(("counter", "int"), ("result", "int")),
            )
            graph = BoundGraph(
                nodes=(start, step, sequence, a, branch, ret),
                wires=(
                    wire("w-ss", PinKind.EXEC, "start", "start-out-0", 0, "step", "step-in-0", 0),
                    wire("w-sq", PinKind.EXEC, "step", "step-out-0", 0, "sequence", "sequence-in-0", 0),
                    wire("w-qa", PinKind.EXEC, "sequence", "sequence-out-0", 0, "a", "a-in-0", 0),
                    wire("w-qb", PinKind.EXEC, "sequence", "sequence-out-1", 1, "branch", "branch-in-0", 0),
                    wire("w-bs", PinKind.EXEC, "branch", "branch-out-0", 0, "step", "step-in-0", 0),
                    wire("w-br", PinKind.EXEC, "branch", "branch-out-1", 1, "return", "return-in-0", 0),
                    wire("w-sa", PinKind.DATA, "step", "step-counter-out", 0, "a", "a-counter-in", 0),
                    wire("w-sb", PinKind.DATA, "step", "step-keep-out", 1, "branch", "branch-condition-in", 0),
                    wire("w-sc", PinKind.DATA, "step", "step-counter-out", 0, "return", "return-counter-in", 0),
                    wire("w-ar", PinKind.DATA, "a", "a-result-out", 0, "return", "return-result-in", 1),
                ),
            )
            result = run_graph(graph)
            self.assertEqual(result.outputs, (3, 30))
            names = [record.node_name for record in result.records]
            self.assertEqual(names.count("a"), 3)
            self.assertEqual(names.count("step"), 3)


class NestedSequenceForkScopeTest(unittest.TestCase):
    def test_fork_inside_sequence_branch_exports_values_to_next_branch(self) -> None:
        with tempfile.TemporaryDirectory() as tmp:
            root = Path(tmp)
            left_spec = script_spec(
                root,
                "left",
                "def left():\n    return 1\n",
                outputs=(PinSpec("result", "int"),),
            )
            right_spec = script_spec(
                root,
                "right",
                "def right():\n    return 2\n",
                outputs=(PinSpec("result", "int"),),
            )
            combine_spec = script_spec(
                root,
                "combine",
                "def combine(a, b):\n    return a + b\n",
                inputs=(PinSpec("a", "int"), PinSpec("b", "int")),
                outputs=(PinSpec("result", "int"),),
            )
            start = node("start", "start", exec_out=(0,))
            sequence = node("sequence", "sequence", exec_in=(0,), exec_out=(0, 1))
            fork = node("fork", "fork", exec_in=(0,), exec_out=(0, 1))
            left = node(
                "left", "left", definition=left_spec,
                exec_in=(0,), exec_out=(0,), data_out=(("result", "int"),),
            )
            right = node(
                "right", "right", definition=right_spec,
                exec_in=(0,), exec_out=(0,), data_out=(("result", "int"),),
            )
            join = node("join", "join", exec_in=(0, 1), exec_out=(0,))
            combine = node(
                "combine", "combine", definition=combine_spec,
                exec_in=(0,), exec_out=(0,),
                data_in=(("a", "int"), ("b", "int")),
                data_out=(("result", "int"),),
            )
            ret = node(
                "return", "return", exec_in=(0,),
                data_in=(("result", "int"),),
            )
            graph = BoundGraph(
                nodes=(start, sequence, fork, left, right, join, combine, ret),
                wires=(
                    wire("w-ss", PinKind.EXEC, "start", "start-out-0", 0, "sequence", "sequence-in-0", 0),
                    wire("w-sf", PinKind.EXEC, "sequence", "sequence-out-0", 0, "fork", "fork-in-0", 0),
                    wire("w-fl", PinKind.EXEC, "fork", "fork-out-0", 0, "left", "left-in-0", 0),
                    wire("w-fr", PinKind.EXEC, "fork", "fork-out-1", 1, "right", "right-in-0", 0),
                    wire("w-lj", PinKind.EXEC, "left", "left-out-0", 0, "join", "join-in-0", 0),
                    wire("w-rj", PinKind.EXEC, "right", "right-out-0", 0, "join", "join-in-1", 1),
                    wire("w-sc", PinKind.EXEC, "sequence", "sequence-out-1", 1, "combine", "combine-in-0", 0),
                    wire("w-cr", PinKind.EXEC, "combine", "combine-out-0", 0, "return", "return-in-0", 0),
                    wire("w-la", PinKind.DATA, "left", "left-result-out", 0, "combine", "combine-a-in", 0),
                    wire("w-rb", PinKind.DATA, "right", "right-result-out", 0, "combine", "combine-b-in", 1),
                    wire("w-cv", PinKind.DATA, "combine", "combine-result-out", 0, "return", "return-result-in", 0),
                ),
            )
            result = run_graph(graph)
            self.assertEqual(result.outputs, (3,))
