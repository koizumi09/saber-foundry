from __future__ import annotations

import json
import tempfile
import unittest
from pathlib import Path

from saber_foundry.bind import bind_graph
from saber_foundry.catalog import CatalogError, load_catalog
from saber_foundry.extract import extract_graph
from saber_foundry.runtime import ExecutionError, run_graph
from saber_foundry.scene import parse_scene
from saber_foundry.signals import load_graph_signals
from saber_foundry.resolver import resolve_graph_dependencies

from tests.graph_builder import BNode, BPin, build_excalidraw


def spatial_from(built: dict):
    extraction = extract_graph(parse_scene(built))
    assert extraction.ok and extraction.graph is not None, extraction.diagnostics
    return extraction.graph


def write_graph(path: Path, built: dict) -> None:
    path.write_text(json.dumps(built), encoding="utf-8")


def emit_node(
    node_id: str,
    signal_ref: str,
    inputs: list[str] | None = None,
    *,
    legacy: bool = False,
    mode: str = "sequence",
    x: float = 360,
) -> BNode:
    pins = [
        BPin(f"{node_id}-exec-in", "diamond", "input"),
        BPin(f"{node_id}-exec-out", "diamond", "output"),
    ]
    for index, name in enumerate(inputs or []):
        pins.append(BPin(f"{node_id}-in-{name}", "ellipse", "input", name))
    config = {"mode": mode}
    if legacy:
        config["event"] = signal_ref
    else:
        config["signal"] = signal_ref
    return BNode(node_id, "emit", x, 0, pins, config=json.dumps(config))


def listen_node(
    node_id: str,
    signal_ref: str,
    outputs: list[str] | None = None,
    *,
    legacy: bool = False,
    x: float = 720,
    y: float = 200,
) -> BNode:
    pins = [BPin(f"{node_id}-exec-out", "diamond", "output")]
    for index, name in enumerate(outputs or []):
        pins.append(BPin(f"{node_id}-out-{name}", "ellipse", "output", name))
    config = {}
    if legacy:
        config["event"] = signal_ref
    else:
        config["signal"] = signal_ref
    return BNode(node_id, "listen", x, y, pins, config=json.dumps(config))


class SignalsSidecarTest(unittest.TestCase):
    def test_loads_typed_zero_output_and_legacy_signals(self) -> None:
        with tempfile.TemporaryDirectory() as tmp:
            graph = Path(tmp) / "flow.excalidraw"
            graph.write_text("{}", encoding="utf-8")
            (Path(tmp) / "flow.signals").write_text(
                json.dumps(
                    {
                        "version": 1,
                        "signals": [
                            {
                                "id": "sig-order",
                                "name": "order_ready",
                                "outputs": [
                                    {"name": "order", "type": "int"},
                                    {"name": "total", "type": "float"},
                                ],
                                "passthrough": True,
                            },
                            {
                                "id": "sig-ping",
                                "name": "ping",
                                "outputs": [],
                            },
                            {
                                "id": "sig-legacy",
                                "name": "legacy",
                            },
                        ],
                    }
                ),
                encoding="utf-8",
            )
            signals, diagnostics = load_graph_signals(graph)
            self.assertEqual(diagnostics, [])
            self.assertEqual(
                [output.name for output in signals["sig-order"].outputs],
                ["order", "total"],
            )
            self.assertTrue(signals["sig-order"].passthrough)
            self.assertEqual(signals["sig-ping"].outputs, ())
            self.assertEqual(signals["sig-legacy"].outputs[0].name, "payload")
            self.assertEqual(signals["sig-legacy"].outputs[0].type, "any")

    def test_reports_bad_signals_files(self) -> None:
        with tempfile.TemporaryDirectory() as tmp:
            graph = Path(tmp) / "flow.excalidraw"
            graph.write_text("{}", encoding="utf-8")
            (Path(tmp) / "flow.signals").write_text("{bad", encoding="utf-8")
            signals, diagnostics = load_graph_signals(graph)
            self.assertEqual(signals, {})
            self.assertTrue(any(d.code == "signals-invalid" for d in diagnostics))

            (Path(tmp) / "flow.signals").write_text(
                json.dumps(
                    {
                        "version": 1,
                        "signals": [
                            {"id": "s1", "name": "dup"},
                            {"id": "s2", "name": "dup"},
                            {"id": "s3", "name": "bad", "outputs": "nope"},
                        ],
                    }
                ),
                encoding="utf-8",
            )
            signals, diagnostics = load_graph_signals(graph)
            codes = [d.code for d in diagnostics]
            self.assertIn("signals-duplicate", codes)
            self.assertIn("signals-invalid", codes)


class SignalsRuntimeTest(unittest.TestCase):
    def _compile_and_run(
        self,
        root: Path,
        graph_path: Path,
        inputs: tuple[object, ...] = (),
        *,
        catalog_nodes: dict | None = None,
    ):
        if catalog_nodes is not None:
            (root / ".saber").write_text(
                json.dumps({"nodes": catalog_nodes}), encoding="utf-8"
            )
        signals, signal_diags = load_graph_signals(graph_path)
        self.assertFalse(
            [d for d in signal_diags if d.severity == "error"], signal_diags
        )
        spatial = spatial_from(json.loads(graph_path.read_text(encoding="utf-8")))
        resolved = resolve_graph_dependencies(
            spatial,
            root,
            signals=signals,
            signals_loaded=(root / (graph_path.stem + ".signals")).is_file(),
            source_path=graph_path,
        )
        bound = bind_graph(
            spatial,
            resolved.nodes,
            subgraphs=resolved.node_subgraphs or resolved.subgraphs,
            signals=signals,
            local_signals=tuple(signals.values()),
            signals_loaded=(root / (graph_path.stem + ".signals")).is_file(),
            source_path=graph_path,
        )
        self.assertTrue(bound.ok, bound.diagnostics)
        return run_graph(bound.graph, inputs), bound.diagnostics

    def test_typed_multi_output_signal_and_listener_outputs(self) -> None:
        with tempfile.TemporaryDirectory() as tmp:
            root = Path(tmp)
            graph_path = root / "flow.excalidraw"
            (root / "flow.signals").write_text(
                json.dumps(
                    {
                        "version": 1,
                        "signals": [
                            {
                                "id": "sig-order",
                                "name": "order_ready",
                                "outputs": [
                                    {"name": "order", "type": "int"},
                                    {"name": "count", "type": "int"},
                                ],
                            }
                        ],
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
                        [
                            BPin("start-exec", "diamond", "output"),
                            BPin("start-order", "ellipse", "output", "order: int"),
                            BPin("start-count", "ellipse", "output", "count: int"),
                        ],
                    ),
                    emit_node("emit", "sig-order", ["order", "count"]),
                    listen_node("listen", "sig-order", ["order", "count"], x=720),
                ],
                [
                    ("start-exec", "emit-exec-in"),
                    ("start-order", "emit-in-order"),
                    ("start-count", "emit-in-count"),
                ],
            )
            write_graph(graph_path, graph)
            result, _ = self._compile_and_run(root, graph_path, (42, 7))
            listener_records = [r for r in result.records if r.node_id == "listen"]
            self.assertEqual(len(listener_records), 1)
            self.assertEqual(listener_records[0].outputs, (42, 7))

    def test_zero_output_signal_is_pure_notification(self) -> None:
        with tempfile.TemporaryDirectory() as tmp:
            root = Path(tmp)
            graph_path = root / "flow.excalidraw"
            (root / "flow.signals").write_text(
                json.dumps(
                    {
                        "version": 1,
                        "signals": [{"id": "sig-ping", "name": "ping", "outputs": []}],
                    }
                ),
                encoding="utf-8",
            )
            graph = build_excalidraw(
                [
                    BNode(
                        "start", "start", 0, 0,
                        [BPin("start-exec", "diamond", "output")],
                    ),
                    emit_node("emit", "sig-ping", []),
                    listen_node("listen", "sig-ping", [], x=720),
                ],
                [("start-exec", "emit-exec-in")],
            )
            write_graph(graph_path, graph)
            result, _ = self._compile_and_run(root, graph_path)
            listener_records = [r for r in result.records if r.node_id == "listen"]
            self.assertEqual(len(listener_records), 1)
            self.assertEqual(listener_records[0].inputs, ())
            self.assertEqual(listener_records[0].outputs, ())

    def test_all_declared_outputs_are_required_on_firing(self) -> None:
        with tempfile.TemporaryDirectory() as tmp:
            root = Path(tmp)
            graph_path = root / "flow.excalidraw"
            (root / "flow.signals").write_text(
                json.dumps(
                    {
                        "version": 1,
                        "signals": [
                            {
                                "id": "s1",
                                "name": "pair",
                                "outputs": [
                                    {"name": "a", "type": "int"},
                                    {"name": "b", "type": "int"},
                                ],
                            }
                        ],
                    }
                ),
                encoding="utf-8",
            )
            graph = build_excalidraw(
                [
                    BNode("start", "start", 0, 0, [BPin("start-exec", "diamond", "output")]),
                    BNode(
                        "lit",
                        "literal",
                        0,
                        200,
                        [BPin("lit-out", "ellipse", "output", "1")],
                    ),
                    emit_node("emit", "s1", ["a", "b"]),
                ],
                [
                    ("start-exec", "emit-exec-in"),
                    ("lit-out", "emit-in-a"),
                ],
            )
            write_graph(graph_path, graph)
            with self.assertRaisesRegex(ExecutionError, "required on firing"):
                self._compile_and_run(root, graph_path)

    def test_legacy_event_config_without_sidecar_still_works(self) -> None:
        with tempfile.TemporaryDirectory() as tmp:
            root = Path(tmp)
            graph_path = root / "flow.excalidraw"
            graph = build_excalidraw(
                [
                    BNode(
                        "start", "start", 0, 0,
                        [
                            BPin("start-exec", "diamond", "output"),
                            BPin("start-payload", "ellipse", "output", "payload: any"),
                        ],
                    ),
                    emit_node("emit", "tick", ["payload"], legacy=True),
                    listen_node("listen", "tick", ["payload"], legacy=True, x=720),
                ],
                [
                    ("start-exec", "emit-exec-in"),
                    ("start-payload", "emit-in-payload"),
                ],
            )
            write_graph(graph_path, graph)
            result, _ = self._compile_and_run(root, graph_path, ("hello",))
            listener_records = [r for r in result.records if r.node_id == "listen"]
            self.assertEqual(len(listener_records), 1)
            self.assertEqual(listener_records[0].outputs, ("hello",))

    def test_unresolved_listener_is_inactive_and_unresolved_emit_errors_when_reached(self) -> None:
        with tempfile.TemporaryDirectory() as tmp:
            root = Path(tmp)
            (root / "flow.signals").write_text(
                json.dumps({"version": 1, "signals": []}), encoding="utf-8"
            )
            listener_only = build_excalidraw(
                [
                    BNode("start", "start", 0, 0, [BPin("start-exec", "diamond", "output")]),
                    listen_node("listen", "missing-signal", ["payload"], x=720),
                ],
                [],
            )
            write_graph(root / "listener.excalidraw", listener_only)
            result, diagnostics = self._compile_and_run(root, root / "listener.excalidraw")
            self.assertTrue(any(d.code == "signal-unresolved" for d in diagnostics))
            self.assertEqual(result.records, ())

            emit_only = build_excalidraw(
                [
                    BNode("start", "start", 0, 0, [BPin("start-exec", "diamond", "output")]),
                    emit_node("emit", "missing-signal", ["payload"]),
                ],
                [("start-exec", "emit-exec-in")],
            )
            write_graph(root / "emit.excalidraw", emit_only)
            with self.assertRaisesRegex(ExecutionError, "unresolved signal"):
                self._compile_and_run(root, root / "emit.excalidraw")

    def test_cross_entrypoint_data_dependency_is_rejected(self) -> None:
        with tempfile.TemporaryDirectory() as tmp:
            root = Path(tmp)
            script = root / "code.py"
            script.write_text("def add(x):\n    return x + 1\n", encoding="utf-8")
            catalog_nodes = {
                "add": {
                    "language": "python",
                    "languageVersion": "3.14",
                    "script": "code.py",
                    "exec": {"in": 1, "out": 1},
                    "inputs": [{"name": "x", "type": "int"}],
                    "outputs": [{"name": "result", "type": "int"}],
                }
            }
            (root / "flow.signals").write_text(
                json.dumps(
                    {
                        "version": 1,
                        "signals": [
                            {"id": "s1", "name": "ping", "outputs": []}
                        ],
                    }
                ),
                encoding="utf-8",
            )
            graph = build_excalidraw(
                [
                    BNode(
                        "start", "start", 0, 0,
                        [
                            BPin("start-exec", "diamond", "output"),
                            BPin("start-x", "ellipse", "output", "x: int"),
                        ],
                    ),
                    emit_node("emit", "s1", []),
                    listen_node("listen", "s1", [], x=720),
                    BNode(
                        "add", "add", 1080, 0,
                        [
                            BPin("add-exec-in", "diamond", "input"),
                            BPin("add-x", "ellipse", "input", "x"),
                            BPin("add-exec-out", "diamond", "output"),
                            BPin("add-result", "ellipse", "output", "result"),
                        ],
                    ),
                ],
                [
                    ("start-exec", "emit-exec-in"),
                    ("listen-exec-out", "add-exec-in"),
                    ("start-x", "add-x"),
                ],
            )
            write_graph(root / "flow.excalidraw", graph)
            with self.assertRaisesRegex(ExecutionError, "dependency error"):
                self._compile_and_run(
                    root, root / "flow.excalidraw", (1,), catalog_nodes=catalog_nodes
                )

    def test_start_activation_cannot_read_listener_output(self) -> None:
        with tempfile.TemporaryDirectory() as tmp:
            root = Path(tmp)
            script = root / "code.py"
            script.write_text("def add(x):\n    return x + 1\n", encoding="utf-8")
            catalog_nodes = {
                "add": {
                    "language": "python",
                    "languageVersion": "3.14",
                    "script": "code.py",
                    "exec": {"in": 1, "out": 1},
                    "inputs": [{"name": "x", "type": "int"}],
                    "outputs": [{"name": "result", "type": "int"}],
                }
            }
            (root / "flow.signals").write_text(
                json.dumps(
                    {
                        "version": 1,
                        "signals": [
                            {
                                "id": "s1",
                                "name": "provide",
                                "outputs": [{"name": "value", "type": "int"}],
                            }
                        ],
                    }
                ),
                encoding="utf-8",
            )
            graph = build_excalidraw(
                [
                    BNode("start", "start", 0, 0, [BPin("start-exec", "diamond", "output")]),
                    BNode("lit", "literal", 0, 200, [BPin("lit-out", "ellipse", "output", "5")]),
                    emit_node("emit", "s1", ["value"]),
                    listen_node("listen", "s1", ["value"], x=720),
                    BNode(
                        "add", "add", 1080, 0,
                        [
                            BPin("add-exec-in", "diamond", "input"),
                            BPin("add-x", "ellipse", "input", "x"),
                            BPin("add-exec-out", "diamond", "output"),
                            BPin("add-result", "ellipse", "output", "result"),
                        ],
                    ),
                ],
                [
                    ("start-exec", "emit-exec-in"),
                    ("lit-out", "emit-in-value"),
                    ("emit-exec-out", "add-exec-in"),
                    ("listen-out-value", "add-x"),
                ],
            )
            write_graph(root / "flow.excalidraw", graph)
            with self.assertRaisesRegex(ExecutionError, "dependency error"):
                self._compile_and_run(
                    root, root / "flow.excalidraw", catalog_nodes=catalog_nodes
                )

    def test_passthrough_signal_reaches_child_graph_instances(self) -> None:
        with tempfile.TemporaryDirectory() as tmp:
            root = Path(tmp)
            log = root / "log.txt"
            script = root / "observe.py"
            script.write_text(
                "def observe(x):\n"
                f"    with open({str(log)!r}, 'a', encoding='utf-8') as handle:\n"
                "        handle.write(f'{x}\\n')\n",
                encoding="utf-8",
            )
            catalog_nodes = {
                "observe": {
                    "language": "python",
                    "languageVersion": "3.14",
                    "script": "observe.py",
                    "exec": {"in": 1, "out": 1},
                    "inputs": [{"name": "x", "type": "int"}],
                    "outputs": [],
                },
                "child": {
                    "kind": "graph",
                    "graph": "child.excalidraw",
                    "exec": {"in": 1, "out": 1},
                    "inputs": [],
                    "outputs": [],
                },
            }
            (root / ".saber").write_text(
                json.dumps({"nodes": catalog_nodes}), encoding="utf-8"
            )
            signal_json = json.dumps(
                {
                    "version": 1,
                    "signals": [
                        {
                            "id": "s1",
                            "name": "ping",
                            "outputs": [{"name": "x", "type": "int"}],
                            "passthrough": True,
                        }
                    ],
                }
            )
            # Child graph inherits the root's passthrough signal.
            # Child graph emits the inherited passthrough signal.
            child = build_excalidraw(
                [
                    BNode("start", "start", 0, 0, [BPin("start-exec", "diamond", "output")]),
                    BNode("lit", "literal", 0, 200, [BPin("lit-out", "ellipse", "output", "5")]),
                    emit_node("emit", "s1", ["x"]),
                    listen_node("child-listen", "s1", ["x"], x=720),
                    BNode(
                        "child-observe", "observe", 1080, 200,
                        [
                            BPin("co-exec-in", "diamond", "input"),
                            BPin("co-x", "ellipse", "input", "x"),
                            BPin("co-exec-out", "diamond", "output"),
                        ],
                    ),
                    BNode("ret", "return", 1440, 0, [BPin("ret-exec", "diamond", "input")]),
                ],
                [
                    ("start-exec", "emit-exec-in"),
                    ("lit-out", "emit-in-x"),
                    ("emit-exec-out", "ret-exec"),
                    ("child-listen-exec-out", "co-exec-in"),
                    ("child-listen-out-x", "co-x"),
                ],
            )
            write_graph(root / "child.excalidraw", child)
            # Root registers passthrough signal and listens to it too.
            (root / "root.signals").write_text(signal_json, encoding="utf-8")
            root_graph = build_excalidraw(
                [
                    BNode("start", "start", 0, 0, [BPin("start-exec", "diamond", "output")]),
                    BNode(
                        "child-node", "child", 360, 0,
                        [
                            BPin("child-exec-in", "diamond", "input"),
                            BPin("child-exec-out", "diamond", "output"),
                        ],
                    ),
                    listen_node("root-listen", "s1", ["x"], x=720),
                    BNode(
                        "root-observe", "observe", 1080, 300,
                        [
                            BPin("ro-exec-in", "diamond", "input"),
                            BPin("ro-x", "ellipse", "input", "x"),
                            BPin("ro-exec-out", "diamond", "output"),
                        ],
                    ),
                ],
                [
                    ("start-exec", "child-exec-in"),
                    ("root-listen-exec-out", "ro-exec-in"),
                    ("root-listen-out-x", "ro-x"),
                ],
            )
            write_graph(root / "root.excalidraw", root_graph)
            self._compile_and_run(root, root / "root.excalidraw")
            lines = log.read_text(encoding="utf-8").splitlines()
            self.assertEqual(lines.count("5"), 2)

    def test_non_passthrough_signal_is_not_visible_to_child_graphs(self) -> None:
        with tempfile.TemporaryDirectory() as tmp:
            root = Path(tmp)
            (root / ".saber").write_text(
                json.dumps(
                    {
                        "nodes": {
                            "child": {
                                "kind": "graph",
                                "graph": "child.excalidraw",
                                "exec": {"in": 1, "out": 1},
                                "inputs": [],
                                "outputs": [],
                            }
                        }
                    }
                ),
                encoding="utf-8",
            )
            child = build_excalidraw(
                [
                    BNode("start", "start", 0, 0, [BPin("start-exec", "diamond", "output")]),
                    emit_node("emit", "s1", ["payload"]),
                    BNode("ret", "return", 720, 0, [BPin("ret-exec", "diamond", "input")]),
                ],
                [("start-exec", "emit-exec-in"), ("emit-exec-out", "ret-exec")],
            )
            write_graph(root / "child.excalidraw", child)
            (root / "root.signals").write_text(
                json.dumps(
                    {
                        "version": 1,
                        "signals": [
                            {
                                "id": "s1",
                                "name": "local_only",
                                "outputs": [{"name": "payload", "type": "any"}],
                                "passthrough": False,
                            }
                        ],
                    }
                ),
                encoding="utf-8",
            )
            root_graph = build_excalidraw(
                [
                    BNode("start", "start", 0, 0, [BPin("start-exec", "diamond", "output")]),
                    BNode(
                        "child-node", "child", 360, 0,
                        [
                            BPin("child-exec-in", "diamond", "input"),
                            BPin("child-exec-out", "diamond", "output"),
                        ],
                    ),
                    BNode("ret", "return", 720, 0, [BPin("ret-exec", "diamond", "input")]),
                ],
                [("start-exec", "child-exec-in"), ("child-exec-out", "ret-exec")],
            )
            write_graph(root / "root.excalidraw", root_graph)
            with self.assertRaisesRegex(ExecutionError, "unresolved signal"):
                self._compile_and_run(root, root / "root.excalidraw")

    def test_signals_fixture_compiles_and_dispatches(self) -> None:
        fixture = Path(__file__).resolve().parent / "fixtures" / "signals"
        result, diagnostics = self._compile_and_run(
            fixture, fixture / "flow.excalidraw", (7,)
        )
        self.assertEqual(diagnostics, ())
        listener_records = [r for r in result.records if r.node_id == "listen"]
        self.assertEqual(len(listener_records), 1)
        self.assertEqual(listener_records[0].outputs, (7,))
        observe_records = [r for r in result.records if r.node_id == "observe"]
        self.assertEqual(len(observe_records), 1)
        self.assertEqual(observe_records[0].inputs, (7,))

    def _write_observer_nodes(self, root: Path, log: Path) -> dict:
        (root / "observe.py").write_text(
            "def observe(x):\n"
            f"    with open({str(log)!r}, 'a', encoding='utf-8') as handle:\n"
            "        handle.write(f'{x}\\n')\n",
            encoding="utf-8",
        )
        (root / "boom.py").write_text(
            "def boom(x):\n    raise ValueError('listener boom')\n",
            encoding="utf-8",
        )
        return {
            "observe": {
                "language": "python",
                "languageVersion": "3.14",
                "script": "observe.py",
                "exec": {"in": 1, "out": 1},
                "inputs": [{"name": "x", "type": "int"}],
                "outputs": [],
            },
            "boom": {
                "language": "python",
                "languageVersion": "3.14",
                "script": "boom.py",
                "exec": {"in": 1, "out": 1},
                "inputs": [{"name": "x", "type": "int"}],
                "outputs": [],
            },
        }

    def test_sequential_listener_error_stops_later_listeners(self) -> None:
        with tempfile.TemporaryDirectory() as tmp:
            root = Path(tmp)
            log = root / "log.txt"
            catalog_nodes = self._write_observer_nodes(root, log)
            (root / "flow.signals").write_text(
                json.dumps(
                    {
                        "version": 1,
                        "signals": [
                            {
                                "id": "s1",
                                "name": "ping",
                                "outputs": [{"name": "x", "type": "int"}],
                            }
                        ],
                    }
                ),
                encoding="utf-8",
            )
            graph = build_excalidraw(
                [
                    BNode("start", "start", 0, 0, [BPin("start-exec", "diamond", "output")]),
                    BNode("lit", "literal", 0, 200, [BPin("lit-out", "ellipse", "output", "1")]),
                    emit_node("emit", "s1", ["x"], mode="sequence"),
                    listen_node("listen1", "s1", ["x"], x=720, y=0),
                    BNode(
                        "boom", "boom", 1080, 0,
                        [
                            BPin("boom-exec-in", "diamond", "input"),
                            BPin("boom-x", "ellipse", "input", "x"),
                            BPin("boom-exec-out", "diamond", "output"),
                        ],
                    ),
                    listen_node("listen2", "s1", ["x"], x=720, y=300),
                    BNode(
                        "observe", "observe", 1080, 300,
                        [
                            BPin("obs-exec-in", "diamond", "input"),
                            BPin("obs-x", "ellipse", "input", "x"),
                            BPin("obs-exec-out", "diamond", "output"),
                        ],
                    ),
                ],
                [
                    ("start-exec", "emit-exec-in"),
                    ("lit-out", "emit-in-x"),
                    ("listen1-exec-out", "boom-exec-in"),
                    ("listen1-out-x", "boom-x"),
                    ("listen2-exec-out", "obs-exec-in"),
                    ("listen2-out-x", "obs-x"),
                ],
            )
            write_graph(root / "flow.excalidraw", graph)
            with self.assertRaisesRegex(ExecutionError, "listener boom"):
                self._compile_and_run(
                    root, root / "flow.excalidraw", catalog_nodes=catalog_nodes
                )
            self.assertFalse(log.exists())

    def test_parallel_listener_error_runs_other_listeners_then_propagates(self) -> None:
        with tempfile.TemporaryDirectory() as tmp:
            root = Path(tmp)
            log = root / "log.txt"
            catalog_nodes = self._write_observer_nodes(root, log)
            (root / "flow.signals").write_text(
                json.dumps(
                    {
                        "version": 1,
                        "signals": [
                            {
                                "id": "s1",
                                "name": "ping",
                                "outputs": [{"name": "x", "type": "int"}],
                            }
                        ],
                    }
                ),
                encoding="utf-8",
            )
            graph = build_excalidraw(
                [
                    BNode("start", "start", 0, 0, [BPin("start-exec", "diamond", "output")]),
                    BNode("lit", "literal", 0, 200, [BPin("lit-out", "ellipse", "output", "1")]),
                    emit_node("emit", "s1", ["x"], mode="parallel"),
                    listen_node("listen1", "s1", ["x"], x=720, y=0),
                    BNode(
                        "boom", "boom", 1080, 0,
                        [
                            BPin("boom-exec-in", "diamond", "input"),
                            BPin("boom-x", "ellipse", "input", "x"),
                            BPin("boom-exec-out", "diamond", "output"),
                        ],
                    ),
                    listen_node("listen2", "s1", ["x"], x=720, y=300),
                    BNode(
                        "observe", "observe", 1080, 300,
                        [
                            BPin("obs-exec-in", "diamond", "input"),
                            BPin("obs-x", "ellipse", "input", "x"),
                            BPin("obs-exec-out", "diamond", "output"),
                        ],
                    ),
                ],
                [
                    ("start-exec", "emit-exec-in"),
                    ("lit-out", "emit-in-x"),
                    ("listen1-exec-out", "boom-exec-in"),
                    ("listen1-out-x", "boom-x"),
                    ("listen2-exec-out", "obs-exec-in"),
                    ("listen2-out-x", "obs-x"),
                ],
            )
            write_graph(root / "flow.excalidraw", graph)
            with self.assertRaisesRegex(ExecutionError, "listener boom"):
                self._compile_and_run(
                    root, root / "flow.excalidraw", catalog_nodes=catalog_nodes
                )
            self.assertEqual(log.read_text(encoding="utf-8").splitlines(), ["1"])

    def test_multiple_emitters_fire_listener_once_per_emit(self) -> None:
        with tempfile.TemporaryDirectory() as tmp:
            root = Path(tmp)
            log = root / "log.txt"
            catalog_nodes = self._write_observer_nodes(root, log)
            (root / "flow.signals").write_text(
                json.dumps(
                    {
                        "version": 1,
                        "signals": [
                            {
                                "id": "s1",
                                "name": "ping",
                                "outputs": [{"name": "x", "type": "int"}],
                            }
                        ],
                    }
                ),
                encoding="utf-8",
            )
            graph = build_excalidraw(
                [
                    BNode("start", "start", 0, 0, [BPin("start-exec", "diamond", "output")]),
                    BNode("lit1", "literal", 0, 200, [BPin("lit1-out", "ellipse", "output", "1")]),
                    BNode("lit2", "literal", 0, 400, [BPin("lit2-out", "ellipse", "output", "2")]),
                    emit_node("emit1", "s1", ["x"], x=360),
                    emit_node("emit2", "s1", ["x"], x=720),
                    listen_node("listen", "s1", ["x"], x=1080),
                    BNode(
                        "observe", "observe", 1440, 200,
                        [
                            BPin("obs-exec-in", "diamond", "input"),
                            BPin("obs-x", "ellipse", "input", "x"),
                            BPin("obs-exec-out", "diamond", "output"),
                        ],
                    ),
                ],
                [
                    ("start-exec", "emit1-exec-in"),
                    ("emit1-exec-out", "emit2-exec-in"),
                    ("lit1-out", "emit1-in-x"),
                    ("lit2-out", "emit2-in-x"),
                    ("listen-exec-out", "obs-exec-in"),
                    ("listen-out-x", "obs-x"),
                ],
            )
            write_graph(root / "flow.excalidraw", graph)
            self._compile_and_run(root, root / "flow.excalidraw", catalog_nodes=catalog_nodes)
            self.assertEqual(log.read_text(encoding="utf-8").splitlines(), ["1", "2"])

    def test_nested_emit_from_listener_reaches_second_signal(self) -> None:
        with tempfile.TemporaryDirectory() as tmp:
            root = Path(tmp)
            log = root / "log.txt"
            catalog_nodes = self._write_observer_nodes(root, log)
            (root / "flow.signals").write_text(
                json.dumps(
                    {
                        "version": 1,
                        "signals": [
                            {
                                "id": "s1",
                                "name": "first",
                                "outputs": [{"name": "x", "type": "int"}],
                            },
                            {
                                "id": "s2",
                                "name": "second",
                                "outputs": [{"name": "y", "type": "int"}],
                            },
                        ],
                    }
                ),
                encoding="utf-8",
            )
            graph = build_excalidraw(
                [
                    BNode("start", "start", 0, 0, [BPin("start-exec", "diamond", "output")]),
                    BNode("lit", "literal", 0, 200, [BPin("lit-out", "ellipse", "output", "5")]),
                    emit_node("emit1", "s1", ["x"], x=360),
                    listen_node("listen1", "s1", ["x"], x=720),
                    emit_node("emit2", "s2", ["y"], x=1080),
                    listen_node("listen2", "s2", ["y"], x=1440),
                    BNode(
                        "observe", "observe", 1800, 200,
                        [
                            BPin("obs-exec-in", "diamond", "input"),
                            BPin("obs-x", "ellipse", "input", "x"),
                            BPin("obs-exec-out", "diamond", "output"),
                        ],
                    ),
                ],
                [
                    ("start-exec", "emit1-exec-in"),
                    ("lit-out", "emit1-in-x"),
                    ("listen1-exec-out", "emit2-exec-in"),
                    ("listen1-out-x", "emit2-in-y"),
                    ("listen2-exec-out", "obs-exec-in"),
                    ("listen2-out-y", "obs-x"),
                ],
            )
            write_graph(root / "flow.excalidraw", graph)
            self._compile_and_run(root, root / "flow.excalidraw", catalog_nodes=catalog_nodes)
            self.assertEqual(log.read_text(encoding="utf-8").splitlines(), ["5"])

    def test_child_local_signal_shadowing_does_not_reach_parent_listener(self) -> None:
        with tempfile.TemporaryDirectory() as tmp:
            root = Path(tmp)
            log = root / "log.txt"
            catalog_nodes = self._write_observer_nodes(root, log)
            catalog_nodes["child"] = {
                "kind": "graph",
                "graph": "child.excalidraw",
                "exec": {"in": 1, "out": 1},
                "inputs": [],
                "outputs": [],
            }
            (root / ".saber").write_text(
                json.dumps({"nodes": catalog_nodes}), encoding="utf-8"
            )
            (root / "root.signals").write_text(
                json.dumps(
                    {
                        "version": 1,
                        "signals": [
                            {
                                "id": "s-root",
                                "name": "ping",
                                "outputs": [{"name": "x", "type": "int"}],
                                "passthrough": True,
                            }
                        ],
                    }
                ),
                encoding="utf-8",
            )
            (root / "child.signals").write_text(
                json.dumps(
                    {
                        "version": 1,
                        "signals": [
                            {
                                "id": "s-child",
                                "name": "ping",
                                "outputs": [{"name": "x", "type": "int"}],
                            }
                        ],
                    }
                ),
                encoding="utf-8",
            )
            child = build_excalidraw(
                [
                    BNode("start", "start", 0, 0, [BPin("start-exec", "diamond", "output")]),
                    BNode("lit", "literal", 0, 200, [BPin("lit-out", "ellipse", "output", "5")]),
                    emit_node("emit", "s-child", ["x"]),
                    listen_node("child-listen", "s-child", ["x"], x=720),
                    BNode(
                        "child-observe", "observe", 1080, 200,
                        [
                            BPin("co-exec-in", "diamond", "input"),
                            BPin("co-x", "ellipse", "input", "x"),
                            BPin("co-exec-out", "diamond", "output"),
                        ],
                    ),
                    BNode("ret", "return", 1440, 0, [BPin("ret-exec", "diamond", "input")]),
                ],
                [
                    ("start-exec", "emit-exec-in"),
                    ("lit-out", "emit-in-x"),
                    ("emit-exec-out", "ret-exec"),
                    ("child-listen-exec-out", "co-exec-in"),
                    ("child-listen-out-x", "co-x"),
                ],
            )
            write_graph(root / "child.excalidraw", child)
            root_graph = build_excalidraw(
                [
                    BNode("start", "start", 0, 0, [BPin("start-exec", "diamond", "output")]),
                    BNode(
                        "child-node", "child", 360, 0,
                        [
                            BPin("child-exec-in", "diamond", "input"),
                            BPin("child-exec-out", "diamond", "output"),
                        ],
                    ),
                    listen_node("root-listen", "s-root", ["x"], x=720),
                    BNode(
                        "root-observe", "observe", 1080, 300,
                        [
                            BPin("ro-exec-in", "diamond", "input"),
                            BPin("ro-x", "ellipse", "input", "x"),
                            BPin("ro-exec-out", "diamond", "output"),
                        ],
                    ),
                ],
                [
                    ("start-exec", "child-exec-in"),
                    ("root-listen-exec-out", "ro-exec-in"),
                    ("root-listen-out-x", "ro-x"),
                ],
            )
            write_graph(root / "root.excalidraw", root_graph)
            self._compile_and_run(root, root / "root.excalidraw")
            self.assertEqual(log.read_text(encoding="utf-8").splitlines(), ["5"])

    def test_local_signal_shadowing_inherited_reports_warning(self) -> None:
        with tempfile.TemporaryDirectory() as tmp:
            root = Path(tmp)
            (root / ".saber").write_text(
                json.dumps(
                    {
                        "nodes": {
                            "child": {
                                "kind": "graph",
                                "graph": "child.excalidraw",
                                "exec": {"in": 1, "out": 1},
                                "inputs": [],
                                "outputs": [],
                            }
                        }
                    }
                ),
                encoding="utf-8",
            )
            child = build_excalidraw(
                [
                    BNode("start", "start", 0, 0, [BPin("start-exec", "diamond", "output")]),
                    BNode("ret", "return", 360, 0, [BPin("ret-exec", "diamond", "input")]),
                ],
                [("start-exec", "ret-exec")],
            )
            write_graph(root / "child.excalidraw", child)
            (root / "child.signals").write_text(
                json.dumps(
                    {
                        "version": 1,
                        "signals": [{"id": "s-child", "name": "ping", "outputs": []}],
                    }
                ),
                encoding="utf-8",
            )
            root_graph = build_excalidraw(
                [
                    BNode("start", "start", 0, 0, [BPin("start-exec", "diamond", "output")]),
                    BNode(
                        "child-node", "child", 360, 0,
                        [
                            BPin("child-exec-in", "diamond", "input"),
                            BPin("child-exec-out", "diamond", "output"),
                        ],
                    ),
                    BNode("ret", "return", 720, 0, [BPin("ret-exec", "diamond", "input")]),
                ],
                [("start-exec", "child-exec-in"), ("child-exec-out", "ret-exec")],
            )
            write_graph(root / "root.excalidraw", root_graph)
            root_signals, root_diags = load_graph_signals(root / "root.excalidraw")
            self.assertEqual(root_diags, [])
            # Register same-name signal on root to trigger shadowing warning.
            (root / "root.signals").write_text(
                json.dumps(
                    {
                        "version": 1,
                        "signals": [
                            {
                                "id": "s-root",
                                "name": "ping",
                                "outputs": [],
                                "passthrough": True,
                            }
                        ],
                    }
                ),
                encoding="utf-8",
            )
            root_signals, root_diags = load_graph_signals(root / "root.excalidraw")
            resolved = resolve_graph_dependencies(
                spatial_from(root_graph),
                root,
                signals=root_signals,
                signals_loaded=True,
                source_path=root / "root.excalidraw",
            )
            codes = [d.code for d in resolved.diagnostics]
            self.assertIn("signal-shadowed", codes)


if __name__ == "__main__":
    unittest.main()
