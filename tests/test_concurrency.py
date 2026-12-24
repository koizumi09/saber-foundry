from __future__ import annotations

import io
import json
import os
import shutil
import tempfile
import unittest
from contextlib import redirect_stderr, redirect_stdout
from pathlib import Path

from saber_foundry.bind import (
    BoundGraph,
    BoundNode,
    BoundWire,
    DataPinBinding,
    ExecPinBinding,
)
from saber_foundry.catalog import ExecSpec, NodeSpec, PinSpec
from saber_foundry.cli import main
from saber_foundry.extract import Direction, PinKind
from saber_foundry.runtime import ExecutionError, run_graph

from tests.graph_builder import BNode, BPin, build_excalidraw


def node_spec(
    name: str,
    script: Path,
    *,
    inputs: tuple[PinSpec, ...] = (),
    outputs: tuple[PinSpec, ...] = (),
    exec_in: int = 1,
    exec_out: int = 1,
) -> NodeSpec:
    return NodeSpec(
        name=name,
        language="python",
        language_version="3.14",
        script=script,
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


def fork_node(node_id: str = "fork") -> BoundNode:
    return bound_node(
        node_id,
        "fork",
        exec_in=(ExecPinBinding(f"{node_id}-in", 0),),
        exec_out=(
            ExecPinBinding(f"{node_id}-out-0", 0),
            ExecPinBinding(f"{node_id}-out-1", 1),
        ),
    )


def join_node(node_id: str = "join") -> BoundNode:
    return bound_node(
        node_id,
        "join",
        exec_in=(
            ExecPinBinding(f"{node_id}-in-0", 0),
            ExecPinBinding(f"{node_id}-in-1", 1),
        ),
        exec_out=(ExecPinBinding(f"{node_id}-out", 0),),
    )


def start_node(*, data_out: tuple[DataPinBinding, ...] = ()) -> BoundNode:
    return bound_node(
        "start",
        "start",
        is_start=True,
        exec_out=(ExecPinBinding("start-out", 0),),
        data_out=data_out,
    )


class ConcurrencyRuntimeTest(unittest.TestCase):
    def setUp(self) -> None:
        self._tmp = tempfile.TemporaryDirectory()
        self.root = Path(self._tmp.name)

    def tearDown(self) -> None:
        self._tmp.cleanup()

    def test_fork_runs_two_python_branches_concurrently_and_joins(self) -> None:
        script = self.root / "barrier.py"
        script.write_text(
            "import threading\n"
            "_barrier = threading.Barrier(2, timeout=2)\n\n"
            "def left():\n"
            "    _barrier.wait()\n\n"
            "def right():\n"
            "    _barrier.wait()\n",
            encoding="utf-8",
        )
        left = bound_node(
            "left",
            "left",
            definition=node_spec("left", script),
            exec_in=(ExecPinBinding("left-in", 0),),
            exec_out=(ExecPinBinding("left-out", 0),),
        )
        right = bound_node(
            "right",
            "right",
            definition=node_spec("right", script),
            exec_in=(ExecPinBinding("right-in", 0),),
            exec_out=(ExecPinBinding("right-out", 0),),
        )
        graph = BoundGraph(
            nodes=(start_node(), fork_node(), left, right, join_node()),
            wires=(
                bound_wire("w-sf", PinKind.EXEC, "start", "start-out", 0, "fork", "fork-in", 0),
                bound_wire("w-fl", PinKind.EXEC, "fork", "fork-out-0", 0, "left", "left-in", 0),
                bound_wire("w-fr", PinKind.EXEC, "fork", "fork-out-1", 1, "right", "right-in", 0),
                bound_wire("w-lj", PinKind.EXEC, "left", "left-out", 0, "join", "join-in-0", 0),
                bound_wire("w-rj", PinKind.EXEC, "right", "right-out", 0, "join", "join-in-1", 1),
            ),
        )
        result = run_graph(graph)
        names = [record.node_name for record in result.records]
        self.assertIn("fork", names)
        self.assertIn("left", names)
        self.assertIn("right", names)
        self.assertIn("join", names)
        self.assertLess(names.index("fork"), names.index("join"))

    def test_join_makes_both_branch_outputs_available_to_parent(self) -> None:
        script = self.root / "calc.py"
        script.write_text(
            "def double(x):\n"
            "    return x * 2\n\n"
            "def negate(x):\n"
            "    return -x\n\n"
            "def combine(a, b):\n"
            "    return a + b\n",
            encoding="utf-8",
        )
        start = start_node(
            data_out=(DataPinBinding("start-x", "x", 0, "int"),),
        )
        double = bound_node(
            "double",
            "double",
            definition=node_spec(
                "double",
                script,
                inputs=(PinSpec("x", "int"),),
                outputs=(PinSpec("result", "int"),),
            ),
            exec_in=(ExecPinBinding("double-in", 0),),
            exec_out=(ExecPinBinding("double-out", 0),),
            data_in=(DataPinBinding("double-x", "x", 0, "int"),),
            data_out=(DataPinBinding("double-result", "result", 0, "int"),),
        )
        negate = bound_node(
            "negate",
            "negate",
            definition=node_spec(
                "negate",
                script,
                inputs=(PinSpec("x", "int"),),
                outputs=(PinSpec("result", "int"),),
            ),
            exec_in=(ExecPinBinding("negate-in", 0),),
            exec_out=(ExecPinBinding("negate-out", 0),),
            data_in=(DataPinBinding("negate-x", "x", 0, "int"),),
            data_out=(DataPinBinding("negate-result", "result", 0, "int"),),
        )
        combine = bound_node(
            "combine",
            "combine",
            definition=node_spec(
                "combine",
                script,
                inputs=(PinSpec("a", "int"), PinSpec("b", "int")),
                outputs=(PinSpec("result", "int"),),
            ),
            exec_in=(ExecPinBinding("combine-in", 0),),
            exec_out=(ExecPinBinding("combine-out", 0),),
            data_in=(
                DataPinBinding("combine-a", "a", 0, "int"),
                DataPinBinding("combine-b", "b", 1, "int"),
            ),
            data_out=(DataPinBinding("combine-result", "result", 0, "int"),),
        )
        ret = bound_node(
            "return",
            "return",
            exec_in=(ExecPinBinding("return-in", 0),),
            data_in=(DataPinBinding("return-value", "value", 0, "int"),),
        )
        graph = BoundGraph(
            nodes=(start, fork_node(), double, negate, join_node(), combine, ret),
            wires=(
                bound_wire("w-sf", PinKind.EXEC, "start", "start-out", 0, "fork", "fork-in", 0),
                bound_wire("w-fd", PinKind.EXEC, "fork", "fork-out-0", 0, "double", "double-in", 0),
                bound_wire("w-fn", PinKind.EXEC, "fork", "fork-out-1", 1, "negate", "negate-in", 0),
                bound_wire("w-sd", PinKind.DATA, "start", "start-x", 0, "double", "double-x", 0, data_type="int"),
                bound_wire("w-sn", PinKind.DATA, "start", "start-x", 0, "negate", "negate-x", 0, data_type="int"),
                bound_wire("w-dj", PinKind.EXEC, "double", "double-out", 0, "join", "join-in-0", 0),
                bound_wire("w-nj", PinKind.EXEC, "negate", "negate-out", 0, "join", "join-in-1", 1),
                bound_wire("w-jc", PinKind.EXEC, "join", "join-out", 0, "combine", "combine-in", 0),
                bound_wire("w-dc", PinKind.DATA, "double", "double-result", 0, "combine", "combine-a", 0, data_type="int"),
                bound_wire("w-nc", PinKind.DATA, "negate", "negate-result", 0, "combine", "combine-b", 1, data_type="int"),
                bound_wire("w-cr", PinKind.EXEC, "combine", "combine-out", 0, "return", "return-in", 0),
                bound_wire("w-vr", PinKind.DATA, "combine", "combine-result", 0, "return", "return-value", 0, data_type="int"),
            ),
        )
        result = run_graph(graph, (5,))
        self.assertEqual(result.outputs, (5,))
        self.assertEqual(result.output_names, ("value",))

    def test_return_inside_branch_is_rejected(self) -> None:
        script = self.root / "noop.py"
        script.write_text("def work():\n    pass\n", encoding="utf-8")
        work = bound_node(
            "work",
            "work",
            definition=node_spec("work", script),
            exec_in=(ExecPinBinding("work-in", 0),),
            exec_out=(ExecPinBinding("work-out", 0),),
        )
        ret = bound_node(
            "bad-return",
            "return",
            exec_in=(ExecPinBinding("bad-return-in", 0),),
        )
        graph = BoundGraph(
            nodes=(start_node(), fork_node(), ret, work),
            wires=(
                bound_wire("w-sf", PinKind.EXEC, "start", "start-out", 0, "fork", "fork-in", 0),
                bound_wire("w-fr", PinKind.EXEC, "fork", "fork-out-0", 0, "bad-return", "bad-return-in", 0),
                bound_wire("w-fw", PinKind.EXEC, "fork", "fork-out-1", 1, "work", "work-in", 0),
            ),
        )
        with self.assertRaisesRegex(ExecutionError, "return is not allowed"):
            run_graph(graph)

    def test_join_with_only_one_arrival_reports_incomplete_join(self) -> None:
        script = self.root / "noop.py"
        script.write_text("def work():\n    pass\n", encoding="utf-8")
        work = bound_node(
            "work",
            "work",
            definition=node_spec("work", script),
            exec_in=(ExecPinBinding("work-in", 0),),
            exec_out=(ExecPinBinding("work-out", 0),),
        )
        graph = BoundGraph(
            nodes=(start_node(), work, join_node()),
            wires=(
                bound_wire("w-sw", PinKind.EXEC, "start", "start-out", 0, "work", "work-in", 0),
                bound_wire("w-wj", PinKind.EXEC, "work", "work-out", 0, "join", "join-in-0", 0),
            ),
        )
        with self.assertRaisesRegex(ExecutionError, "received 1 of 2 branch tokens"):
            run_graph(graph)

    def test_branch_dead_end_leaves_incomplete_parallel_region(self) -> None:
        script = self.root / "noop.py"
        script.write_text("def work():\n    pass\n", encoding="utf-8")
        work = bound_node(
            "work",
            "work",
            definition=node_spec("work", script),
            exec_in=(ExecPinBinding("work-in", 0),),
            exec_out=(ExecPinBinding("work-out", 0),),
        )
        graph = BoundGraph(
            nodes=(start_node(), fork_node(), work, join_node()),
            wires=(
                bound_wire("w-sf", PinKind.EXEC, "start", "start-out", 0, "fork", "fork-in", 0),
                bound_wire("w-fw", PinKind.EXEC, "fork", "fork-out-1", 1, "work", "work-in", 0),
                bound_wire("w-wj", PinKind.EXEC, "work", "work-out", 0, "join", "join-in-0", 0),
            ),
        )
        with self.assertRaisesRegex(ExecutionError, "did not all reach a matching join"):
            run_graph(graph)

    def test_first_unhandled_branch_failure_fails_fast(self) -> None:
        marker = self.root / "marker.txt"
        script = self.root / "flaky.py"
        script.write_text(
            "import time\n\n"
            "def fail():\n"
            "    raise RuntimeError('boom')\n\n"
            "def slow():\n"
            "    time.sleep(0.2)\n\n"
            "def after():\n"
            f"    open({str(marker)!r}, 'w').write('ran')\n",
            encoding="utf-8",
        )
        fail = bound_node(
            "fail",
            "fail",
            definition=node_spec("fail", script),
            exec_in=(ExecPinBinding("fail-in", 0),),
            exec_out=(ExecPinBinding("fail-out", 0),),
        )
        slow = bound_node(
            "slow",
            "slow",
            definition=node_spec("slow", script),
            exec_in=(ExecPinBinding("slow-in", 0),),
            exec_out=(ExecPinBinding("slow-out", 0),),
        )
        after = bound_node(
            "after",
            "after",
            definition=node_spec("after", script),
            exec_in=(ExecPinBinding("after-in", 0),),
            exec_out=(ExecPinBinding("after-out", 0),),
        )
        graph = BoundGraph(
            nodes=(start_node(), fork_node(), fail, slow, after, join_node()),
            wires=(
                bound_wire("w-sf", PinKind.EXEC, "start", "start-out", 0, "fork", "fork-in", 0),
                bound_wire("w-ff", PinKind.EXEC, "fork", "fork-out-0", 0, "fail", "fail-in", 0),
                bound_wire("w-fs", PinKind.EXEC, "fork", "fork-out-1", 1, "slow", "slow-in", 0),
                bound_wire("w-sa", PinKind.EXEC, "slow", "slow-out", 0, "after", "after-in", 0),
                bound_wire("w-aj", PinKind.EXEC, "after", "after-out", 0, "join", "join-in-0", 0),
                bound_wire("w-jj", PinKind.EXEC, "fail", "fail-out", 0, "join", "join-in-1", 1),
            ),
        )
        with self.assertRaisesRegex(ExecutionError, "RuntimeError: boom"):
            run_graph(graph)
        self.assertFalse(marker.exists())

    @unittest.skipUnless(shutil.which("rustc"), "rustc is required")
    def test_two_rust_branches_run_in_parallel_workers(self) -> None:
        sync_dir = self.root / "sync"
        sync_dir.mkdir()
        script = self.root / "rust_branch.rs"
        dir_literal = json.dumps(str(sync_dir))
        script.write_text(
            "use std::path::PathBuf;\n"
            "use std::time::{Duration, Instant};\n"
            "fn marker(name: &str) -> PathBuf {\n"
            f"    PathBuf::from({dir_literal}).join(name)\n"
            "}\n"
            "fn wait_for(name: &str) {\n"
            "    let started = Instant::now();\n"
            "    while !marker(name).exists() {\n"
            "        if started.elapsed() > Duration::from_secs(5) {\n"
            "            panic!(\"timed out waiting for the other Rust branch\");\n"
            "        }\n"
            "        std::thread::sleep(Duration::from_millis(5));\n"
            "    }\n"
            "}\n"
            "pub fn left() {\n"
            "    std::fs::write(marker(\"left\"), \"1\").unwrap();\n"
            "    wait_for(\"right\");\n"
            "}\n"
            "pub fn right() {\n"
            "    std::fs::write(marker(\"right\"), \"1\").unwrap();\n"
            "    wait_for(\"left\");\n"
            "}\n",
            encoding="utf-8",
        )
        def rust_spec(name: str) -> NodeSpec:
            return NodeSpec(
                name=name,
                language="rust",
                language_version="1.99",
                script=script,
                exec=ExecSpec(inputs=1, outputs=1),
                inputs=(),
                outputs=(),
            )
        left = bound_node(
            "left",
            "left",
            definition=rust_spec("left"),
            exec_in=(ExecPinBinding("left-in", 0),),
            exec_out=(ExecPinBinding("left-out", 0),),
        )
        right = bound_node(
            "right",
            "right",
            definition=rust_spec("right"),
            exec_in=(ExecPinBinding("right-in", 0),),
            exec_out=(ExecPinBinding("right-out", 0),),
        )
        graph = BoundGraph(
            nodes=(start_node(), fork_node(), left, right, join_node()),
            wires=(
                bound_wire("w-sf", PinKind.EXEC, "start", "start-out", 0, "fork", "fork-in", 0),
                bound_wire("w-fl", PinKind.EXEC, "fork", "fork-out-0", 0, "left", "left-in", 0),
                bound_wire("w-fr", PinKind.EXEC, "fork", "fork-out-1", 1, "right", "right-in", 0),
                bound_wire("w-lj", PinKind.EXEC, "left", "left-out", 0, "join", "join-in-0", 0),
                bound_wire("w-rj", PinKind.EXEC, "right", "right-out", 0, "join", "join-in-1", 1),
            ),
        )
        old_cache = os.environ.get("SABER_RUST_CACHE")
        os.environ["SABER_RUST_CACHE"] = str(self.root / "rust-cache")
        try:
            result = run_graph(graph)
        finally:
            if old_cache is None:
                os.environ.pop("SABER_RUST_CACHE", None)
            else:
                os.environ["SABER_RUST_CACHE"] = old_cache
        names = [record.node_name for record in result.records]
        self.assertIn("left", names)
        self.assertIn("right", names)
        self.assertIn("join", names)

    def test_branch_mutation_is_isolated_but_persists_within_branch(self) -> None:
        script = self.root / "isolate.py"
        script.write_text(
            "def mutate(value):\n"
            "    value.append(99)\n\n"
            "def identity(value):\n"
            "    return value\n\n"
            "def snapshot(value):\n"
            "    return value\n",
            encoding="utf-8",
        )
        list_type = "list<int>"
        start = start_node(
            data_out=(DataPinBinding("start-x", "x", 0, list_type),),
        )
        mutate = bound_node(
            "mutate",
            "mutate",
            definition=node_spec(
                "mutate",
                script,
                inputs=(PinSpec("value", list_type),),
                outputs=(),
            ),
            exec_in=(ExecPinBinding("mutate-in", 0),),
            exec_out=(ExecPinBinding("mutate-out", 0),),
            data_in=(DataPinBinding("mutate-value", "value", 0, list_type),),
        )
        identity = bound_node(
            "identity",
            "identity",
            definition=node_spec(
                "identity",
                script,
                inputs=(PinSpec("value", list_type),),
                outputs=(PinSpec("result", list_type),),
            ),
            exec_in=(ExecPinBinding("identity-in", 0),),
            exec_out=(ExecPinBinding("identity-out", 0),),
            data_in=(DataPinBinding("identity-value", "value", 0, list_type),),
            data_out=(DataPinBinding("identity-result", "result", 0, list_type),),
        )
        snapshot = bound_node(
            "snapshot",
            "snapshot",
            definition=node_spec(
                "snapshot",
                script,
                inputs=(PinSpec("value", list_type),),
                outputs=(PinSpec("result", list_type),),
            ),
            exec_in=(ExecPinBinding("snapshot-in", 0),),
            exec_out=(ExecPinBinding("snapshot-out", 0),),
            data_in=(DataPinBinding("snapshot-value", "value", 0, list_type),),
            data_out=(DataPinBinding("snapshot-result", "result", 0, list_type),),
        )
        ret = bound_node(
            "return",
            "return",
            exec_in=(ExecPinBinding("return-in", 0),),
            data_in=(
                DataPinBinding("return-original", "original", 0, list_type),
                DataPinBinding("return-mutated", "mutated", 1, list_type),
                DataPinBinding("return-observed", "observed", 2, list_type),
            ),
        )
        graph = BoundGraph(
            nodes=(start, fork_node(), mutate, identity, snapshot, join_node(), ret),
            wires=(
                bound_wire("w-sf", PinKind.EXEC, "start", "start-out", 0, "fork", "fork-in", 0),
                bound_wire("w-fm", PinKind.EXEC, "fork", "fork-out-0", 0, "mutate", "mutate-in", 0),
                bound_wire("w-mi", PinKind.EXEC, "mutate", "mutate-out", 0, "identity", "identity-in", 0),
                bound_wire("w-fs", PinKind.EXEC, "fork", "fork-out-1", 1, "snapshot", "snapshot-in", 0),
                bound_wire("w-ij", PinKind.EXEC, "identity", "identity-out", 0, "join", "join-in-0", 0),
                bound_wire("w-sj", PinKind.EXEC, "snapshot", "snapshot-out", 0, "join", "join-in-1", 1),
                bound_wire("w-jr", PinKind.EXEC, "join", "join-out", 0, "return", "return-in", 0),
                bound_wire("w-sm", PinKind.DATA, "start", "start-x", 0, "mutate", "mutate-value", 0, data_type=list_type),
                bound_wire("w-si", PinKind.DATA, "start", "start-x", 0, "identity", "identity-value", 0, data_type=list_type),
                bound_wire("w-ss", PinKind.DATA, "start", "start-x", 0, "snapshot", "snapshot-value", 0, data_type=list_type),
                bound_wire("w-so", PinKind.DATA, "start", "start-x", 0, "return", "return-original", 0, data_type=list_type),
                bound_wire("w-ir", PinKind.DATA, "identity", "identity-result", 0, "return", "return-mutated", 1, data_type=list_type),
                bound_wire("w-sr", PinKind.DATA, "snapshot", "snapshot-result", 0, "return", "return-observed", 2, data_type=list_type),
            ),
        )
        original = [1, 2]
        result = run_graph(graph, (original,))
        self.assertEqual(result.outputs, ([1, 2], [1, 2, 99], [1, 2]))
        self.assertEqual(original, [1, 2])


class ForkJoinBindingAndCliTest(unittest.TestCase):
    def test_cli_runs_graph_with_fork_and_join_builtins(self) -> None:
        with tempfile.TemporaryDirectory() as tmp:
            root = Path(tmp)
            (root / "left.py").write_text(
                "def left():\n    print('left')\n", encoding="utf-8"
            )
            (root / "right.py").write_text(
                "def right():\n    print('right')\n", encoding="utf-8"
            )
            (root / ".saber").write_text(
                json.dumps(
                    {
                        "nodes": {
                            "left": {
                                "language": "python",
                                "languageVersion": "3.14",
                                "script": "left.py",
                                "exec": {"in": 1, "out": 1},
                                "inputs": [],
                                "outputs": [],
                            },
                            "right": {
                                "language": "python",
                                "languageVersion": "3.14",
                                "script": "right.py",
                                "exec": {"in": 1, "out": 1},
                                "inputs": [],
                                "outputs": [],
                            },
                        }
                    }
                ),
                encoding="utf-8",
            )
            graph = build_excalidraw(
                [
                    BNode(
                        "start",
                        "start",
                        0,
                        0,
                        [BPin("s-exec", "diamond", "output")],
                    ),
                    BNode(
                        "fork",
                        "fork",
                        280,
                        0,
                        [
                            BPin("f-in", "diamond", "input"),
                            BPin("f-out-0", "diamond", "output"),
                            BPin("f-out-1", "diamond", "output"),
                        ],
                    ),
                    BNode(
                        "left",
                        "left",
                        560,
                        -80,
                        [
                            BPin("l-in", "diamond", "input"),
                            BPin("l-out", "diamond", "output"),
                        ],
                    ),
                    BNode(
                        "right",
                        "right",
                        560,
                        120,
                        [
                            BPin("r-in", "diamond", "input"),
                            BPin("r-out", "diamond", "output"),
                        ],
                    ),
                    BNode(
                        "join",
                        "join",
                        840,
                        0,
                        [
                            BPin("j-in-0", "diamond", "input"),
                            BPin("j-in-1", "diamond", "input"),
                            BPin("j-out", "diamond", "output"),
                        ],
                    ),
                    BNode(
                        "return",
                        "return",
                        1120,
                        0,
                        [BPin("ret-in", "diamond", "input")],
                    ),
                ],
                [
                    ("s-exec", "f-in"),
                    ("f-out-0", "l-in"),
                    ("f-out-1", "r-in"),
                    ("l-out", "j-in-0"),
                    ("r-out", "j-in-1"),
                    ("j-out", "ret-in"),
                ],
            )
            graph_path = root / "flow.excalidraw"
            graph_path.write_text(json.dumps(graph), encoding="utf-8")
            stdout = io.StringIO()
            stderr = io.StringIO()
            with redirect_stdout(stdout), redirect_stderr(stderr):
                code = main(["run", str(graph_path), "--json"])
            output = stdout.getvalue()
            self.assertEqual(code, 0, stderr.getvalue() + output)
            payload = json.loads(output)
            self.assertTrue(payload["ok"], payload)
            self.assertIn("left", payload["stdout"])
            self.assertIn("right", payload["stdout"])
            self.assertEqual(payload["outputs"], {})
            names = [record["nodeName"] for record in payload["records"]]
            self.assertIn("fork", names)
            self.assertIn("left", names)
            self.assertIn("right", names)
            self.assertIn("join", names)


if __name__ == "__main__":
    unittest.main()
