from __future__ import annotations

import io
import json
import tempfile
import unittest
from contextlib import redirect_stderr, redirect_stdout
from pathlib import Path

from saber_foundry.bind import bind_graph
from saber_foundry.catalog import ExecSpec, NodeSpec, PinSpec
from saber_foundry.cli import main
from saber_foundry.execution import (
    ExecutionTraceEvent,
    StatelessExecutionError,
    run_stateless_graph,
)
from saber_foundry.extract import extract_graph
from saber_foundry.scene import parse_scene

from tests.graph_builder import BNode, BPin, build_excalidraw


class ExecutionVisibilityTest(unittest.TestCase):
    def setUp(self) -> None:
        self._tmp = tempfile.TemporaryDirectory()
        self.root = Path(self._tmp.name)

    def tearDown(self) -> None:
        self._tmp.cleanup()

    def make_graph(self, source: str, *, name: str = "increment"):
        script = self.root / f"{name}.py"
        script.write_text(source, encoding="utf-8")
        spec = NodeSpec(
            name=name,
            language="python",
            language_version="3.14",
            script=script,
            exec=ExecSpec(1, 1),
            inputs=(PinSpec("x", "int"),),
            outputs=(PinSpec("result", "int"),),
        )
        raw = build_excalidraw(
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
                    "node",
                    name,
                    300,
                    0,
                    [
                        BPin("n-exec-in", "diamond", "input"),
                        BPin("n-x", "ellipse", "input", "x"),
                        BPin("n-exec-out", "diamond", "output"),
                        BPin("n-out", "ellipse", "output", "result"),
                    ],
                ),
                BNode(
                    "ret",
                    "return",
                    600,
                    0,
                    [
                        BPin("r-exec", "diamond", "input"),
                        BPin("r-out", "ellipse", "input", "result: int"),
                    ],
                ),
            ],
            [
                ("s-exec", "n-exec-in"),
                ("n-exec-out", "r-exec"),
                ("s-x", "n-x"),
                ("n-out", "r-out"),
            ],
        )
        graph_path = self.root / "flow.excalidraw"
        graph_path.write_text(json.dumps(raw), encoding="utf-8")
        (self.root / ".saber").write_text(
            json.dumps(
                {
                    "nodes": {
                        name: {
                            "language": "python",
                            "languageVersion": "3.14",
                            "script": f"{name}.py",
                            "exec": {"in": 1, "out": 1},
                            "inputs": [{"name": "x", "type": "int"}],
                            "outputs": [{"name": "result", "type": "int"}],
                        }
                    }
                }
            ),
            encoding="utf-8",
        )
        extraction = extract_graph(parse_scene(raw))
        assert extraction.graph is not None, extraction.diagnostics
        binding = bind_graph(extraction.graph, {name: spec})
        assert binding.graph is not None, binding.diagnostics
        return binding.graph, graph_path

    def test_records_include_sequence_context_and_duration(self) -> None:
        graph, _ = self.make_graph(
            "import time\n"
            "def increment(x: int) -> int:\n"
            "    time.sleep(0.02)\n"
            "    return x + 1\n"
        )
        result = run_stateless_graph(graph, (41,))
        self.assertEqual(result.outputs, (42,))
        self.assertEqual(len(result.records), 1)
        record = result.records[0]
        self.assertEqual(record.sequence, 1)
        self.assertEqual(record.context, "root")
        self.assertEqual(record.inputs, (41,))
        self.assertEqual(record.outputs, (42,))
        self.assertGreaterEqual(record.duration_ms, 10.0)

    def test_trace_callback_reports_node_and_run_lifecycle(self) -> None:
        graph, _ = self.make_graph(
            "def increment(x: int) -> int:\n"
            "    return x + 1\n"
        )
        events: list[ExecutionTraceEvent] = []
        result = run_stateless_graph(graph, (41,), trace=events.append)
        self.assertEqual(result.outputs, (42,))

        self.assertEqual(
            [event.kind for event in events],
            [
                "run_started",
                "edge_fired",
                "node_started",
                "data_delivered",
                "node_finished",
                "edge_fired",
                "node_started",
                "data_delivered",
                "node_finished",
                "run_finished",
            ],
        )
        self.assertEqual(
            [event.sequence for event in events],
            list(range(1, len(events) + 1)),
        )
        self.assertTrue(all(event.elapsed_ms >= 0.0 for event in events))
        script_finished = next(
            event
            for event in events
            if event.kind == "node_finished" and event.node_name == "increment"
        )
        self.assertEqual(script_finished.outputs, (42,))
        self.assertIsNotNone(script_finished.duration_ms)
        self.assertEqual(script_finished.context, "root")
        self.assertEqual(script_finished.details.get("invocation"), 1)
        edge = next(event for event in events if event.kind == "edge_fired")
        self.assertIn("wireId", edge.details)
        data = next(event for event in events if event.kind == "data_delivered")
        self.assertEqual(data.inputs, (41,))
        self.assertEqual(data.node_name, "increment")
        self.assertEqual(edge.details.get("sourceNodeId"), "start")
        finished = events[-1]
        self.assertEqual(finished.outputs, (42,))
        self.assertIsNotNone(finished.duration_ms)

    def test_trace_callback_reports_failure_and_swallows_observer_errors(self) -> None:
        graph, _ = self.make_graph(
            "def increment(x: int) -> int:\n"
            "    raise ValueError('boom')\n"
        )
        events: list[ExecutionTraceEvent] = []
        with self.assertRaises(StatelessExecutionError):
            run_stateless_graph(graph, (1,), trace=events.append)
        kinds = [event.kind for event in events]
        self.assertIn("node_failed", kinds)
        self.assertEqual(kinds[-1], "run_failed")
        self.assertNotIn("run_finished", kinds)
        failed = next(event for event in events if event.kind == "node_failed")
        self.assertEqual(failed.node_name, "increment")
        self.assertIn("boom", failed.error or "")

        def broken_observer(_event: ExecutionTraceEvent) -> None:
            raise RuntimeError("observer broke")

        result = run_stateless_graph(
            self.make_graph(
                "def increment(x: int) -> int:\n"
                "    return x + 1\n"
            )[0],
            (41,),
            trace=broken_observer,
        )
        self.assertEqual(result.outputs, (42,))

    def test_cli_json_records_include_timing_and_context(self) -> None:
        graph, graph_path = self.make_graph(
            "def increment(x: int) -> int:\n"
            "    return x + 1\n"
        )
        # Binding used only to prove the fixture is valid; CLI loads it itself.
        self.assertIsNotNone(graph)
        stdout = io.StringIO()
        stderr = io.StringIO()
        with redirect_stdout(stdout), redirect_stderr(stderr):
            code = main(
                [
                    "run",
                    str(graph_path),
                    "--root",
                    str(self.root),
                    "--input",
                    "x=41",
                    "--json",
                    "--trace-jsonl",
                ]
            )
        self.assertEqual(code, 0, stderr.getvalue())
        payload = json.loads(stdout.getvalue())
        records = payload["records"]
        self.assertEqual(len(records), 1)
        record = records[0]
        self.assertEqual(record["sequence"], 1)
        self.assertEqual(record["nodeName"], "increment")
        self.assertEqual(record["context"], "root")
        self.assertGreaterEqual(record["durationMs"], 0.0)
        self.assertEqual(record["outputs"], [42])
        trace_events = [
            json.loads(line)
            for line in stderr.getvalue().splitlines()
            if line.strip()
        ]
        trace_kinds = [event["kind"] for event in trace_events]
        self.assertEqual(trace_kinds[0], "run_started")
        self.assertEqual(trace_kinds[-1], "run_finished")
        self.assertIn("edge_fired", trace_kinds)
        self.assertIn("data_delivered", trace_kinds)
        self.assertIn("node_started", trace_kinds)
        self.assertIn("node_finished", trace_kinds)


if __name__ == "__main__":
    unittest.main()
