from __future__ import annotations

import unittest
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
from saber_foundry.catalog import ExecSpec, NodeSpec, PinSpec, load_workspace
from saber_foundry.extract import (
    Direction,
    GraphNode,
    GraphPin,
    GraphWire,
    PinKind,
    PinSide,
    SpatialGraph,
    extract_graph,
)
from saber_foundry.geometry import Point, Rect
from saber_foundry.variables import GraphVariable
from saber_foundry.scene import load_scene

REPO_ROOT = Path(__file__).resolve().parent.parent
EXAMPLES = REPO_ROOT / "tests" / "fixtures" / "project"
REFERENCE = EXAMPLES / "reference.excalidraw"


def pin(
    pin_id: str,
    kind: PinKind,
    side: PinSide,
    *,
    label: str | None = None,
    node_id: str = "n",
) -> GraphPin:
    return GraphPin(
        id=pin_id,
        node_id=node_id,
        kind=kind,
        side=side,
        center=Point(0, 0),
        label=label,
        label_id=None,
    )


def exec_pin(
    pin_id: str, side: PinSide, *, label: str | None = None, node_id: str = "n"
) -> GraphPin:
    return pin(pin_id, PinKind.EXEC, side, label=label, node_id=node_id)


def data_pin(
    pin_id: str, side: PinSide, *, label: str | None = None, node_id: str = "n"
) -> GraphPin:
    return pin(pin_id, PinKind.DATA, side, label=label, node_id=node_id)


def node(node_id: str, title: str, pins: list[GraphPin], *, direction: Direction = Direction.LEFT_TO_RIGHT) -> GraphNode:
    return GraphNode(
        id=node_id,
        title=title,
        rect=Rect(0, 0, 100, 100),
        direction=direction,
        direction_arrow_id=f"dir-{node_id}",
        pins=tuple(pins),
    )


def start_node(node_id: str = "start") -> GraphNode:
    return node(node_id, "start", [exec_pin(f"{node_id}-exec-out", PinSide.OUTPUT, node_id=node_id)])


def spec(
    name: str,
    *,
    inputs: tuple[PinSpec, ...] = (),
    outputs: tuple[PinSpec, ...] = (),
    exec_in: int = 0,
    exec_out: int = 0,
    error: PinSpec | None = None,
) -> NodeSpec:
    return NodeSpec(
        name=name,
        language="python",
        language_version="3.14",
        script=Path(f"{name}.py"),
        exec=ExecSpec(inputs=exec_in, outputs=exec_out),
        inputs=inputs,
        outputs=outputs,
        error=error,
    )


def spatial_graph(nodes: list[GraphNode], wires: tuple[GraphWire, ...] = ()) -> SpatialGraph:
    return SpatialGraph(nodes=tuple(nodes), wires=wires)


class ResourceBindingTest(unittest.TestCase):
    def _queue_add(self) -> GraphNode:
        return node(
            "add",
            "queue_add",
            [
                exec_pin("add-in", PinSide.INPUT, node_id="add"),
                exec_pin("add-out-0", PinSide.OUTPUT, label="0", node_id="add"),
                exec_pin("add-out-1", PinSide.OUTPUT, label="1", node_id="add"),
                data_pin("add-queue", PinSide.INPUT, label="queue", node_id="add"),
                data_pin("add-callable", PinSide.INPUT, label="callable", node_id="add"),
                data_pin("add-job", PinSide.OUTPUT, label="job", node_id="add"),
                data_pin("add-error", PinSide.OUTPUT, label="error", node_id="add"),
            ],
        )

    def _await(self, node_id: str) -> GraphNode:
        return node(
            node_id,
            "await",
            [
                exec_pin(f"{node_id}-in", PinSide.INPUT, node_id=node_id),
                exec_pin(f"{node_id}-out-0", PinSide.OUTPUT, label="0", node_id=node_id),
                exec_pin(f"{node_id}-out-1", PinSide.OUTPUT, label="1", node_id=node_id),
                data_pin(f"{node_id}-job", PinSide.INPUT, label="job", node_id=node_id),
                data_pin(f"{node_id}-result", PinSide.OUTPUT, label="result", node_id=node_id),
                data_pin(f"{node_id}-error", PinSide.OUTPUT, label="error", node_id=node_id),
            ],
        )

    def test_job_handle_cannot_fan_out_to_two_awaits(self) -> None:
        graph = spatial_graph(
            [start_node(), self._queue_add(), self._await("a1"), self._await("a2")],
            (
                GraphWire("w1", "add-job", "a1-job"),
                GraphWire("w2", "add-job", "a2-job"),
            ),
        )
        result = bind_graph(graph, {})
        codes = [d.code for d in result.diagnostics]
        self.assertIn("job-multiple-consumers", codes)
        self.assertIsNone(result.graph)

    def test_resource_handle_cannot_cross_script_boundary(self) -> None:
        script = spec(
            "handle",
            inputs=(PinSpec("q", "queue"),),
            exec_in=1,
            exec_out=1,
        )
        var = replace(
            node(
                "var",
                "var",
                [data_pin("var-value", PinSide.OUTPUT, label="value", node_id="var")],
            ),
            config='{"variable":"jobs"}',
        )
        handle = node(
            "handle",
            "handle",
            [
                exec_pin("handle-in", PinSide.INPUT, node_id="handle"),
                exec_pin("handle-out", PinSide.OUTPUT, node_id="handle"),
                data_pin("handle-q", PinSide.INPUT, label="q", node_id="handle"),
            ],
        )
        graph = spatial_graph(
            [start_node(), var, handle],
            (GraphWire("wq", "var-value", "handle-q"),),
        )
        result = bind_graph(
            graph,
            {"handle": script},
            variables={
                "jobs": GraphVariable(id="v-jobs", name="jobs", type="queue")
            },
        )
        codes = [d.code for d in result.diagnostics]
        self.assertIn("resource-boundary", codes)
        self.assertIsNone(result.graph)


class ValueVariableBindingTest(unittest.TestCase):
    def test_binds_var_and_var_set_for_value_variable(self) -> None:
        var = replace(
            node(
                "var",
                "var",
                [data_pin("var-value", PinSide.OUTPUT, label="value", node_id="var")],
            ),
            config='{"variable":"count"}',
        )
        var_set = replace(
            node(
                "set",
                "var_set",
                [
                    exec_pin("set-in", PinSide.INPUT, node_id="set"),
                    exec_pin("set-out", PinSide.OUTPUT, node_id="set"),
                    data_pin("set-value", PinSide.INPUT, label="value", node_id="set"),
                ],
            ),
            config='{"variable":"count"}',
        )
        graph = spatial_graph([start_node(), var, var_set])
        result = bind_graph(
            graph,
            {},
            variables={
                "count": GraphVariable(
                    id="v-count", name="count", type="int", kind="value", initial_value=0
                )
            },
        )
        self.assertTrue(result.ok, result.diagnostics)
        assert result.graph is not None
        bound_var = next(item for item in result.graph.nodes if item.id == "var")
        bound_set = next(item for item in result.graph.nodes if item.id == "set")
        self.assertTrue(bound_var.is_var)
        self.assertEqual(bound_var.data_outputs[0].type, "int")
        self.assertTrue(bound_set.is_var_set)
        self.assertEqual(bound_set.data_inputs[0].type, "int")

    def test_binds_new_variable_pin_labels_and_var_set_output(self) -> None:
        var = replace(
            node(
                "var",
                "var",
                [data_pin("var-value", PinSide.OUTPUT, label="count", node_id="var")],
            ),
            config='{"variable":"count"}',
        )
        var_set = replace(
            node(
                "set",
                "var_set",
                [
                    exec_pin("set-in", PinSide.INPUT, node_id="set"),
                    exec_pin("set-out", PinSide.OUTPUT, node_id="set"),
                    data_pin("set-value", PinSide.INPUT, label="count", node_id="set"),
                    data_pin("set-updated", PinSide.OUTPUT, label="count", node_id="set"),
                ],
            ),
            config='{"variable":"count"}',
        )
        graph = spatial_graph([start_node(), var, var_set])
        result = bind_graph(
            graph,
            {},
            variables={
                "count": GraphVariable(
                    id="v-count", name="count", type="int", kind="value", initial_value=0
                )
            },
        )
        self.assertTrue(result.ok, result.diagnostics)
        assert result.graph is not None
        bound_var = next(item for item in result.graph.nodes if item.id == "var")
        bound_set = next(item for item in result.graph.nodes if item.id == "set")
        self.assertEqual(bound_var.data_outputs[0].name, "count")
        self.assertEqual(bound_set.data_inputs[0].name, "count")
        self.assertEqual(bound_set.data_outputs[0].name, "count")
        self.assertEqual(bound_set.data_outputs[0].type, "int")

    def test_var_set_rejects_queue_and_unknown_variables(self) -> None:
        def var_set_node(name: str) -> GraphNode:
            return replace(
                node(
                    "set",
                    "var_set",
                    [
                        exec_pin("set-in", PinSide.INPUT, node_id="set"),
                        exec_pin("set-out", PinSide.OUTPUT, node_id="set"),
                        data_pin("set-value", PinSide.INPUT, label="value", node_id="set"),
                    ],
                ),
                config=f'{{"variable":"{name}"}}',
            )

        queue_result = bind_graph(
            spatial_graph([start_node(), var_set_node("jobs")]),
            {},
            variables={
                "jobs": GraphVariable(id="v-jobs", name="jobs", type="queue")
            },
        )
        self.assertIn("var-type", [d.code for d in queue_result.diagnostics])
        unknown_result = bind_graph(
            spatial_graph([start_node(), var_set_node("missing")]),
            {},
            variables={},
        )
        self.assertIn("var-unknown", [d.code for d in unknown_result.diagnostics])


class ReferenceBindingTest(unittest.TestCase):
    @classmethod
    def setUpClass(cls) -> None:
        extraction = extract_graph(load_scene(REFERENCE))
        assert extraction.graph is not None, extraction.diagnostics
        cls.spatial = extraction.graph
        cls.catalog = load_workspace(EXAMPLES)

    def test_reference_binds_cleanly(self) -> None:
        result = bind_graph(self.spatial, self.catalog)
        self.assertTrue(result.ok, result.diagnostics)
        self.assertEqual(result.diagnostics, ())
        graph = result.graph
        assert graph is not None
        self.assertIsInstance(graph, BoundGraph)
        self.assertEqual(
            [node.id for node in graph.nodes],
            ["node-start", "node-source", "node-increment", "node-print"],
        )

        start = graph.start_node
        self.assertTrue(start.is_start)
        self.assertEqual(start.name, "start")
        self.assertIsNone(start.definition)
        self.assertEqual(start.exec_inputs, ())
        self.assertEqual(start.data_inputs, ())
        self.assertEqual(start.data_outputs, ())
        self.assertEqual(start.exec_outputs, (ExecPinBinding(pin_id="pin-start-exec-out", ordinal=0),))

        increment = next(node for node in graph.nodes if node.id == "node-increment")
        self.assertFalse(increment.is_start)
        self.assertEqual(increment.name, "increment")
        self.assertEqual(increment.definition.name, "increment")
        self.assertEqual(
            increment.exec_inputs,
            (ExecPinBinding(pin_id="pin-increment-exec-in", ordinal=0),),
        )
        self.assertEqual(
            increment.exec_outputs,
            (ExecPinBinding(pin_id="pin-increment-exec-out", ordinal=0),),
        )
        self.assertEqual(
            increment.data_inputs,
            (DataPinBinding(pin_id="pin-increment-x", name="x", ordinal=0, type="int"),),
        )
        self.assertEqual(
            increment.data_outputs,
            (DataPinBinding(pin_id="pin-increment-result", name="result", ordinal=0, type="int"),),
        )

    def test_reference_bound_wires(self) -> None:
        result = bind_graph(self.spatial, self.catalog)
        assert result.graph is not None
        wires = {wire.id: wire for wire in result.graph.wires}
        self.assertEqual(
            wires["wire-start-increment"],
            BoundWire(
                id="wire-start-increment",
                kind=PinKind.EXEC,
                source_node_id="node-start",
                source_pin_id="pin-start-exec-out",
                source_port=0,
                target_node_id="node-increment",
                target_pin_id="pin-increment-exec-in",
                target_port=0,
                data_type=None,
            ),
        )
        self.assertEqual(
            wires["wire-source-x"],
            BoundWire(
                id="wire-source-x",
                kind=PinKind.DATA,
                source_node_id="node-source",
                source_pin_id="pin-source-value",
                source_port=0,
                target_node_id="node-increment",
                target_pin_id="pin-increment-x",
                target_port=0,
                data_type="int",
            ),
        )


class BindingDiagnosticsTest(unittest.TestCase):
    @classmethod
    def setUpClass(cls) -> None:
        extraction = extract_graph(load_scene(REFERENCE))
        assert extraction.graph is not None
        cls.spatial = extraction.graph
        cls.catalog = load_workspace(EXAMPLES)

    def codes(self, result) -> list[str]:
        return [diagnostic.code for diagnostic in result.diagnostics]

    def replace_node(self, graph: SpatialGraph, node_id: str, **changes) -> SpatialGraph:
        return replace(
            graph,
            nodes=tuple(
                replace(node, **changes) if node.id == node_id else node
                for node in graph.nodes
            ),
        )

    def test_missing_start(self) -> None:
        graph = replace(
            self.spatial,
            nodes=tuple(node for node in self.spatial.nodes if node.title != "start"),
        )
        result = bind_graph(graph, self.catalog)
        self.assertEqual(self.codes(result), ["start-missing"])

    def test_multiple_start_nodes(self) -> None:
        start = next(node for node in self.spatial.nodes if node.title == "start")
        duplicate = replace(start, id="node-start-2")
        graph = replace(self.spatial, nodes=self.spatial.nodes + (duplicate,))
        result = bind_graph(graph, self.catalog)
        self.assertIn("start-multiple", self.codes(result))

    def test_unknown_catalog_node(self) -> None:
        graph = self.replace_node(self.spatial, "node-source", title="missing")
        result = bind_graph(graph, self.catalog)
        self.assertEqual(self.codes(result), ["unknown-node"])
        self.assertEqual(result.diagnostics[0].element_id, "node-source")

    def test_exec_count_mismatch(self) -> None:
        increment = next(node for node in self.spatial.nodes if node.id == "node-increment")
        graph = self.replace_node(
            self.spatial,
            "node-increment",
            pins=tuple(pin for pin in increment.pins if pin.id != "pin-increment-exec-out"),
        )
        result = bind_graph(graph, self.catalog)
        self.assertEqual(self.codes(result), ["exec-output-count-mismatch"])
        self.assertEqual(result.diagnostics[0].element_id, "node-increment")

    def test_data_count_mismatch(self) -> None:
        increment = next(node for node in self.spatial.nodes if node.id == "node-increment")
        graph = self.replace_node(
            self.spatial,
            "node-increment",
            pins=tuple(pin for pin in increment.pins if pin.id != "pin-increment-x"),
        )
        result = bind_graph(graph, self.catalog)
        self.assertEqual(self.codes(result), ["data-input-count-mismatch"])

    def test_single_data_label_must_match_catalog_name(self) -> None:
        node = next(node for node in self.spatial.nodes if node.id == "node-source")
        pins = tuple(
            replace(pin, label="wrong") if pin.id == "pin-source-value" else pin
            for pin in node.pins
        )
        graph = self.replace_node(self.spatial, "node-source", pins=pins)
        result = bind_graph(graph, self.catalog)
        self.assertEqual(self.codes(result), ["data-label-mismatch"])
        self.assertEqual(result.diagnostics[0].element_id, "pin-source-value")

    def test_data_wire_types_must_match(self) -> None:
        catalog = dict(self.catalog)
        increment = catalog["increment"]
        catalog["increment"] = replace(
            increment, inputs=(PinSpec(name="x", type="string"),)
        )
        result = bind_graph(self.spatial, catalog)
        self.assertEqual(self.codes(result), ["data-type-mismatch"])
        self.assertEqual(result.diagnostics[0].element_id, "wire-source-x")

    def test_start_constraints(self) -> None:
        bad_start = node(
            "start",
            "start",
            [
                exec_pin("start-exec-in", PinSide.INPUT, node_id="start"),
                exec_pin("start-exec-a", PinSide.OUTPUT, node_id="start"),
                exec_pin("start-exec-b", PinSide.OUTPUT, node_id="start"),
                data_pin("start-data-in", PinSide.INPUT, node_id="start"),
                data_pin("start-data-out", PinSide.OUTPUT, node_id="start"),
            ],
        )
        result = bind_graph(spatial_graph([bad_start]), {})
        self.assertEqual(
            self.codes(result),
            [
                "start-exec-inputs-not-allowed",
                "start-exec-output-count-mismatch",
                "start-data-inputs-not-allowed",
                "data-pin-missing-label",
            ],
        )

    def test_top_level_start_data_outputs_declare_graph_inputs(self) -> None:
        start = node(
            "start",
            "start",
            [
                exec_pin("start-exec", PinSide.OUTPUT, node_id="start"),
                data_pin("start-x", PinSide.OUTPUT, label="x: int", node_id="start"),
                data_pin("start-name", PinSide.OUTPUT, label="name: string", node_id="start"),
            ],
        )
        result = bind_graph(spatial_graph([start]), {})
        self.assertTrue(result.ok, result.diagnostics)
        assert result.graph is not None
        bound_start = result.graph.start_node
        self.assertEqual(
            bound_start.data_outputs,
            (
                DataPinBinding(pin_id="start-x", name="x", ordinal=0, type="int"),
                DataPinBinding(pin_id="start-name", name="name", ordinal=1, type="string"),
            ),
        )

    def test_top_level_start_input_labels_are_validated(self) -> None:
        start = node(
            "start",
            "start",
            [
                exec_pin("start-exec", PinSide.OUTPUT, node_id="start"),
                data_pin("start-a", PinSide.OUTPUT, label="x: int", node_id="start"),
                data_pin("start-b", PinSide.OUTPUT, label="x: string", node_id="start"),
            ],
        )
        result = bind_graph(spatial_graph([start]), {})
        self.assertEqual(self.codes(result), ["data-pin-duplicate-label"])

    def test_exec_pin_order_comes_from_ascending_numeric_labels(self) -> None:
        router = node(
            "router",
            "router",
            [
                exec_pin("router-in", PinSide.INPUT, node_id="router"),
                exec_pin("router-10", PinSide.OUTPUT, label="10", node_id="router"),
                exec_pin("router-2", PinSide.OUTPUT, label="2", node_id="router"),
                exec_pin("router-5", PinSide.OUTPUT, label="5", node_id="router"),
            ],
        )
        catalog = {
            "router": spec("router", exec_in=1, exec_out=3),
        }
        result = bind_graph(spatial_graph([start_node(), router]), catalog)
        self.assertTrue(result.ok, result.diagnostics)
        assert result.graph is not None
        bound_router = next(node for node in result.graph.nodes if node.id == "router")
        self.assertEqual(
            bound_router.exec_outputs,
            (
                ExecPinBinding(pin_id="router-2", ordinal=0),
                ExecPinBinding(pin_id="router-5", ordinal=1),
                ExecPinBinding(pin_id="router-10", ordinal=2),
            ),
        )

    def test_builtin_literal_binds_text_as_value(self) -> None:
        literal = node(
            "lit",
            "literal",
            [data_pin("lit-out", PinSide.OUTPUT, label="Hello world", node_id="lit")],
        )
        result = bind_graph(spatial_graph([start_node(), literal]), {})
        self.assertTrue(result.ok, result.diagnostics)
        assert result.graph is not None
        bound = next(node for node in result.graph.nodes if node.id == "lit")
        self.assertTrue(bound.is_literal)
        self.assertFalse(bound.is_branch)
        self.assertIsNone(bound.definition)
        self.assertEqual(bound.literal_value, "Hello world")
        self.assertEqual(
            bound.data_outputs,
            (DataPinBinding(pin_id="lit-out", name="value", ordinal=0, type="string"),),
        )

    def test_builtin_literal_infers_python_types(self) -> None:
        cases = [
            ("15", "int"),
            ("-2", "int"),
            ("0.0", "float"),
            ('"Hello"', "string"),
            ("Hello world", "string"),
            ("True", "bool"),
            ("None", "NoneType"),
            ("[1, 2]", "list"),
            ('{"a": 1}', "dict"),
        ]
        for text, expected in cases:
            with self.subTest(text=text):
                literal = node(
                    "lit",
                    "literal",
                    [data_pin("lit-out", PinSide.OUTPUT, label=text, node_id="lit")],
                )
                result = bind_graph(spatial_graph([start_node(), literal]), {})
                self.assertTrue(result.ok, result.diagnostics)
                assert result.graph is not None
                bound = next(node for node in result.graph.nodes if node.id == "lit")
                self.assertEqual(bound.data_outputs[0].type, expected)

    def test_builtin_literal_requires_text_value(self) -> None:
        literal = node(
            "lit",
            "literal",
            [data_pin("lit-out", PinSide.OUTPUT, label=None, node_id="lit")],
        )
        result = bind_graph(spatial_graph([start_node(), literal]), {})
        self.assertEqual(self.codes(result), ["literal-value-missing"])

    def test_builtin_branch_binds_without_catalog(self) -> None:
        branch = node(
            "branch",
            "branch",
            [
                exec_pin("branch-in", PinSide.INPUT, node_id="branch"),
                exec_pin("branch-false", PinSide.OUTPUT, label="2", node_id="branch"),
                exec_pin("branch-true", PinSide.OUTPUT, label="1", node_id="branch"),
                data_pin("branch-condition", PinSide.INPUT, label="condition", node_id="branch"),
            ],
        )
        result = bind_graph(spatial_graph([start_node(), branch]), {})
        self.assertTrue(result.ok, result.diagnostics)
        assert result.graph is not None
        bound = next(node for node in result.graph.nodes if node.id == "branch")
        self.assertTrue(bound.is_branch)
        self.assertIsNone(bound.definition)
        self.assertFalse(bound.is_start)
        self.assertEqual(
            bound.exec_inputs,
            (ExecPinBinding(pin_id="branch-in", ordinal=0),),
        )
        self.assertEqual(
            bound.exec_outputs,
            (
                ExecPinBinding(pin_id="branch-true", ordinal=0),
                ExecPinBinding(pin_id="branch-false", ordinal=1),
            ),
        )
        self.assertEqual(
            bound.data_inputs,
            (DataPinBinding(pin_id="branch-condition", name="condition", ordinal=0, type="bool"),),
        )
        self.assertEqual(bound.data_outputs, ())

    def test_builtin_branch_validates_shape(self) -> None:
        branch = node(
            "branch",
            "branch",
            [
                exec_pin("branch-in", PinSide.INPUT, node_id="branch"),
                exec_pin("branch-only-out", PinSide.OUTPUT, label="1", node_id="branch"),
            ],
        )
        result = bind_graph(spatial_graph([start_node(), branch]), {})
        self.assertEqual(
            self.codes(result),
            ["exec-output-count-mismatch", "data-input-count-mismatch"],
        )

    def test_exec_labels_must_exist_and_be_unique_numbers(self) -> None:
        target = node(
            "n",
            "n",
            [
                exec_pin("n-out-none", PinSide.OUTPUT, label=None, node_id="n"),
                exec_pin("n-out-text", PinSide.OUTPUT, label="x", node_id="n"),
                exec_pin("n-out-1a", PinSide.OUTPUT, label="1", node_id="n"),
                exec_pin("n-out-1b", PinSide.OUTPUT, label="1", node_id="n"),
            ],
        )
        catalog = {"n": spec("n", exec_out=4)}
        result = bind_graph(spatial_graph([start_node(), target]), catalog)
        self.assertEqual(
            self.codes(result),
            [
                "exec-pin-missing-label",
                "exec-pin-non-numeric-label",
                "exec-pin-duplicate-label",
            ],
        )

    def test_multiple_data_pins_map_by_label_to_catalog_order(self) -> None:
        target = node(
            "merge",
            "merge",
            [
                data_pin("merge-in-b", PinSide.INPUT, label="b", node_id="merge"),
                data_pin("merge-in-a", PinSide.INPUT, label="a", node_id="merge"),
                data_pin("merge-out-1", PinSide.OUTPUT, node_id="merge"),
            ],
        )
        catalog = {
            "merge": spec(
                "merge",
                inputs=(PinSpec("a", "int"), PinSpec("b", "int")),
                outputs=(PinSpec("sum", "int"),),
            )
        }
        result = bind_graph(spatial_graph([start_node(), target]), catalog)
        self.assertTrue(result.ok, result.diagnostics)
        assert result.graph is not None
        bound = next(node for node in result.graph.nodes if node.id == "merge")
        self.assertEqual(
            bound.data_inputs,
            (
                DataPinBinding(pin_id="merge-in-a", name="a", ordinal=0, type="int"),
                DataPinBinding(pin_id="merge-in-b", name="b", ordinal=1, type="int"),
            ),
        )
        # Single output label is optional and maps to the only catalog output.
        self.assertEqual(
            bound.data_outputs,
            (DataPinBinding(pin_id="merge-out-1", name="sum", ordinal=0, type="int"),),
        )

    def test_multiple_data_pins_need_matching_labels(self) -> None:
        target = node(
            "merge",
            "merge",
            [
                data_pin("merge-in-none", PinSide.INPUT, label=None, node_id="merge"),
                data_pin("merge-in-unknown", PinSide.INPUT, label="z", node_id="merge"),
            ],
        )
        catalog = {
            "merge": spec(
                "merge",
                inputs=(PinSpec("a", "int"), PinSpec("b", "int")),
            )
        }
        result = bind_graph(spatial_graph([start_node(), target]), catalog)
        self.assertEqual(
            self.codes(result),
            ["data-pin-missing-label", "data-pin-unknown-label"],
        )

    def test_multiple_data_pins_reject_duplicate_labels(self) -> None:
        target = node(
            "merge",
            "merge",
            [
                data_pin("merge-in-1", PinSide.INPUT, label="a", node_id="merge"),
                data_pin("merge-in-2", PinSide.INPUT, label="a", node_id="merge"),
            ],
        )
        catalog = {
            "merge": spec(
                "merge",
                inputs=(PinSpec("a", "int"), PinSpec("b", "int")),
            )
        }
        result = bind_graph(spatial_graph([start_node(), target]), catalog)
        self.assertEqual(self.codes(result), ["data-pin-duplicate-label"])

    def test_unlabelled_single_data_pins_are_valid(self) -> None:
        target = node(
            "id",
            "id",
            [
                data_pin("id-in", PinSide.INPUT, label=None, node_id="id"),
                data_pin("id-out", PinSide.OUTPUT, label=None, node_id="id"),
            ],
        )
        catalog = {
            "id": spec(
                "id",
                inputs=(PinSpec("x", "int"),),
                outputs=(PinSpec("result", "int"),),
            )
        }
        result = bind_graph(spatial_graph([start_node(), target]), catalog)
        self.assertTrue(result.ok, result.diagnostics)
        assert result.graph is not None
        bound = next(node for node in result.graph.nodes if node.id == "id")
        self.assertEqual(
            bound.data_inputs,
            (DataPinBinding(pin_id="id-in", name="x", ordinal=0, type="int"),),
        )
        self.assertEqual(
            bound.data_outputs,
            (DataPinBinding(pin_id="id-out", name="result", ordinal=0, type="int"),),
        )


    def test_error_output_and_exec_pins_bind(self) -> None:
        foo = node(
            "foo",
            "foo",
            [
                exec_pin("foo-exec-in", PinSide.INPUT, node_id="foo"),
                exec_pin("foo-exec-out", PinSide.OUTPUT, label="1", node_id="foo"),
                exec_pin("foo-exec-error", PinSide.OUTPUT, label="2", node_id="foo"),
                data_pin("foo-in-a", PinSide.INPUT, label="a", node_id="foo"),
                data_pin("foo-in-b", PinSide.INPUT, label="b", node_id="foo"),
                data_pin("foo-in-c", PinSide.INPUT, label="c", node_id="foo"),
                data_pin("foo-out-one", PinSide.OUTPUT, label="out1", node_id="foo"),
                data_pin("foo-out-two", PinSide.OUTPUT, label="out2", node_id="foo"),
                data_pin("foo-out-error", PinSide.OUTPUT, label="error", node_id="foo"),
            ],
        )
        catalog = {
            "foo": spec(
                "foo",
                inputs=(PinSpec("a", "int"), PinSpec("b", "int"), PinSpec("c", "int")),
                outputs=(PinSpec("out1", "int"), PinSpec("out2", "int")),
                exec_in=1,
                exec_out=1,
                error=PinSpec("error", "string"),
            )
        }
        result = bind_graph(spatial_graph([start_node(), foo]), catalog)
        self.assertTrue(result.ok, result.diagnostics)
        assert result.graph is not None
        bound = next(node for node in result.graph.nodes if node.id == "foo")
        self.assertEqual(
            bound.exec_outputs,
            (
                ExecPinBinding(pin_id="foo-exec-out", ordinal=0),
                ExecPinBinding(pin_id="foo-exec-error", ordinal=1, is_error=True),
            ),
        )
        self.assertEqual(
            bound.normal_exec_outputs,
            (ExecPinBinding(pin_id="foo-exec-out", ordinal=0),),
        )
        self.assertEqual(
            bound.error_exec_output,
            ExecPinBinding(pin_id="foo-exec-error", ordinal=1, is_error=True),
        )
        self.assertEqual(
            bound.data_outputs,
            (
                DataPinBinding(pin_id="foo-out-one", name="out1", ordinal=0, type="int"),
                DataPinBinding(pin_id="foo-out-two", name="out2", ordinal=1, type="int"),
                DataPinBinding(
                    pin_id="foo-out-error",
                    name="error",
                    ordinal=2,
                    type="string",
                    is_error=True,
                ),
            ),
        )
        self.assertEqual(
            bound.normal_data_outputs,
            bound.data_outputs[:2],
        )
        self.assertEqual(bound.error_output, bound.data_outputs[2])
        self.assertEqual(len(bound.data_inputs), 3)

    def test_error_pins_when_node_has_no_normal_outputs(self) -> None:
        foo = node(
            "foo",
            "foo",
            [
                exec_pin("foo-exec-in", PinSide.INPUT, node_id="foo"),
                exec_pin("foo-exec-error", PinSide.OUTPUT, node_id="foo"),
                data_pin("foo-out-error", PinSide.OUTPUT, node_id="foo"),
            ],
        )
        catalog = {
            "foo": spec(
                "foo",
                exec_in=1,
                exec_out=0,
                error=PinSpec("error", "string"),
            )
        }
        result = bind_graph(spatial_graph([start_node(), foo]), catalog)
        self.assertTrue(result.ok, result.diagnostics)
        assert result.graph is not None
        bound = next(node for node in result.graph.nodes if node.id == "foo")
        self.assertEqual(
            bound.exec_outputs,
            (ExecPinBinding(pin_id="foo-exec-error", ordinal=0, is_error=True),),
        )
        self.assertEqual(
            bound.data_outputs,
            (
                DataPinBinding(
                    pin_id="foo-out-error",
                    name="error",
                    ordinal=0,
                    type="string",
                    is_error=True,
                ),
            ),
        )

    def test_drawing_without_error_pins_mismatches_catalog(self) -> None:
        foo = node(
            "foo",
            "foo",
            [
                exec_pin("foo-exec-in", PinSide.INPUT, node_id="foo"),
                exec_pin("foo-exec-out", PinSide.OUTPUT, node_id="foo"),
                data_pin("foo-in-a", PinSide.INPUT, label="a", node_id="foo"),
                data_pin("foo-in-b", PinSide.INPUT, label="b", node_id="foo"),
                data_pin("foo-in-c", PinSide.INPUT, label="c", node_id="foo"),
                data_pin("foo-out-one", PinSide.OUTPUT, label="out1", node_id="foo"),
                data_pin("foo-out-two", PinSide.OUTPUT, label="out2", node_id="foo"),
            ],
        )
        catalog = {
            "foo": spec(
                "foo",
                inputs=(PinSpec("a", "int"), PinSpec("b", "int"), PinSpec("c", "int")),
                outputs=(PinSpec("out1", "int"), PinSpec("out2", "int")),
                exec_in=1,
                exec_out=1,
                error=PinSpec("error", "string"),
            )
        }
        result = bind_graph(spatial_graph([start_node(), foo]), catalog)
        self.assertEqual(
            self.codes(result),
            ["exec-output-count-mismatch", "data-output-count-mismatch"],
        )


if __name__ == "__main__":
    unittest.main()
