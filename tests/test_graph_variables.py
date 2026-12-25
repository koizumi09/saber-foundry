from __future__ import annotations

import io
import json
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
from saber_foundry.extract import Direction, PinKind
from saber_foundry.cli import main
from saber_foundry.execution import StatelessExecutionError, run_stateless_graph
from saber_foundry.variables import (
    GraphVariable,
    infer_python_type,
    load_graph_variables,
    parse_rust_variable_type,
)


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


def read_graph(variable: GraphVariable) -> BoundGraph:
    start = node("start", "start", exec_out=(0,))
    var = node("var", "var", data_out=(("value", variable.type),), variable_name=variable.name)
    ret = node("return", "return", exec_in=(0,), data_in=(("result", variable.type),))
    return BoundGraph(
        nodes=(start, var, ret),
        wires=(
            wire("w-sr", PinKind.EXEC, "start", "start-out-0", 0, "return", "return-in-0", 0),
            wire("w-vr", PinKind.DATA, "var", "var-value-out", 0, "return", "return-result-in", 0),
        ),
        variables=(variable,),
    )


def set_graph(
    variable: GraphVariable,
    literal_value: str,
    literal_type: str = "any",
) -> BoundGraph:
    start = node("start", "start", exec_out=(0,))
    literal = node("literal", "literal", data_out=(("value", literal_type),), literal_value=literal_value)
    var_set = node(
        "set",
        "var_set",
        exec_in=(0,),
        exec_out=(0,),
        data_in=(("value", variable.type),),
        variable_name=variable.name,
    )
    var = node("var", "var", data_out=(("value", variable.type),), variable_name=variable.name)
    ret = node("return", "return", exec_in=(0,), data_in=(("result", variable.type),))
    return BoundGraph(
        nodes=(start, literal, var_set, var, ret),
        wires=(
            wire("w-ss", PinKind.EXEC, "start", "start-out-0", 0, "set", "set-in-0", 0),
            wire("w-sr", PinKind.EXEC, "set", "set-out-0", 0, "return", "return-in-0", 0),
            wire("w-ls", PinKind.DATA, "literal", "literal-value-out", 0, "set", "set-value-in", 0),
            wire("w-vr", PinKind.DATA, "var", "var-value-out", 0, "return", "return-result-in", 0),
        ),
        variables=(variable,),
    )


class GraphVariableLoaderTest(unittest.TestCase):
    def test_loads_agnostic_python_and_rust_variables(self) -> None:
        with tempfile.TemporaryDirectory() as tmp:
            graph = Path(tmp) / "flow.excalidraw"
            graph.write_text("{}", encoding="utf-8")
            (Path(tmp) / "flow.vars").write_text(
                '{"version":1,"variables":['
                '{"id":"v1","name":"count","type":"int","initializer":{"kind":"value","value":3}},'
                '{"id":"v2","name":"py","language":"python","initializer":{"kind":"value","value":{"a":1}}},'
                '{"id":"v3","name":"rs","language":"rust","type":"i32","initializer":{"kind":"value","value":7}},'
                '{"id":"v4","name":"jobs","type":"queue","initializer":{"kind":"queue","capacity":8}}'
                ']}',
                encoding="utf-8",
            )
            variables, diagnostics = load_graph_variables(graph)
            self.assertEqual(diagnostics, [])
            self.assertEqual(variables["count"].type, "int")
            self.assertEqual(variables["count"].kind, "value")
            self.assertEqual(variables["count"].initial_value, 3)
            self.assertEqual(variables["py"].language, "python")
            self.assertEqual(variables["py"].type, "map<string, int>")
            self.assertEqual(variables["py"].initial_value, {"a": 1})
            self.assertEqual(variables["rs"].language, "rust")
            self.assertEqual(variables["rs"].declared_type, "i32")
            self.assertEqual(variables["rs"].type, "int")
            self.assertEqual(variables["rs"].initial_value, 7)
            self.assertTrue(variables["jobs"].is_queue)
            self.assertEqual(variables["jobs"].capacity, 8)

    def test_reports_invalid_language_type_and_value_diagnostics(self) -> None:
        with tempfile.TemporaryDirectory() as tmp:
            graph = Path(tmp) / "flow.excalidraw"
            graph.write_text("{}", encoding="utf-8")
            (Path(tmp) / "flow.vars").write_text(
                '{"version":1,"variables":['
                '{"id":"v1","name":"rs","language":"rust","initializer":{"kind":"value","value":1}},'
                '{"id":"v2","name":"py","language":"python","type":"string","initializer":{"kind":"value","value":1}},'
                '{"id":"v3","name":"bad","type":"int","initializer":{"kind":"value","value":"nope"}},'
                '{"id":"v4","name":"lang","language":"ruby","initializer":{"kind":"value","value":1}},'
                '{"id":"v5","name":"rsbad","language":"rust","type":"Option<i32>","initializer":{"kind":"value","value":1}}'
                ']}',
                encoding="utf-8",
            )
            variables, diagnostics = load_graph_variables(graph)
            self.assertEqual(variables, {})
            codes = {diagnostic.code for diagnostic in diagnostics}
            self.assertIn("vars-type", codes)
            self.assertIn("vars-value", codes)
            self.assertIn("vars-language", codes)

    def test_type_inference_and_rust_mapping_helpers(self) -> None:
        self.assertEqual(infer_python_type([1, 2]), "list<int>")
        self.assertEqual(infer_python_type({"a": 1.5}), "map<string, float>")
        self.assertEqual(parse_rust_variable_type("Vec<i32>"), "list<int>")
        self.assertEqual(parse_rust_variable_type("HashMap<String, f64>"), "map<string, float>")
        self.assertEqual(parse_rust_variable_type("Vec<u8>"), "bytes")
        with self.assertRaises(ValueError):
            parse_rust_variable_type("Option<i32>")


class GraphVariableFixtureTest(unittest.TestCase):
    def test_variables_fixture_runs_through_cli(self) -> None:
        fixture = Path(__file__).resolve().parent / "fixtures" / "variables"
        stdout = io.StringIO()
        stderr = io.StringIO()
        with redirect_stdout(stdout), redirect_stderr(stderr):
            code = main(
                ["run", str(fixture / "flow.excalidraw"), "--root", str(fixture)]
            )
        self.assertEqual(code, 0, stderr.getvalue())
        self.assertEqual(json.loads(stdout.getvalue()), {"result": 41})
        self.assertEqual(stderr.getvalue(), "")


class GraphVariableRuntimeTest(unittest.TestCase):
    def test_reads_initial_value_and_sets_agnostic_variable(self) -> None:
        variable = GraphVariable(
            id="v1", name="count", type="int", kind="value", initial_value=0
        )
        initial = run_stateless_graph(read_graph(variable))
        self.assertEqual(initial.outputs, (0,))
        updated = run_stateless_graph(set_graph(variable, "41"))
        self.assertEqual(updated.outputs, (41,))

    def test_var_set_outputs_updated_value(self) -> None:
        variable = GraphVariable(
            id="v1", name="count", type="int", kind="value", initial_value=0
        )
        start = node("start", "start", exec_out=(0,))
        literal = node("literal", "literal", data_out=(("value", "int"),), literal_value="41")
        var_set = node(
            "set",
            "var_set",
            exec_in=(0,),
            exec_out=(0,),
            data_in=(("value", "int"),),
            data_out=(("value", "int"),),
            variable_name="count",
        )
        ret = node("return", "return", exec_in=(0,), data_in=(("result", "int"),))
        graph = BoundGraph(
            nodes=(start, literal, var_set, ret),
            wires=(
                wire("w-ss", PinKind.EXEC, "start", "start-out-0", 0, "set", "set-in-0", 0),
                wire("w-sr", PinKind.EXEC, "set", "set-out-0", 0, "return", "return-in-0", 0),
                wire("w-ls", PinKind.DATA, "literal", "literal-value-out", 0, "set", "set-value-in", 0),
                wire("w-ur", PinKind.DATA, "set", "set-value-out", 0, "return", "return-result-in", 0),
            ),
            variables=(variable,),
        )
        result = run_stateless_graph(graph)
        self.assertEqual(result.outputs, (41,))
        set_record = next(record for record in result.records if record.node_name == "var_set")
        self.assertEqual(set_record.outputs, (41,))

    def test_python_variable_is_inferred_and_returns_snapshot(self) -> None:
        variable = GraphVariable(
            id="v1",
            name="items",
            type="list<int>",
            kind="value",
            language="python",
            initial_value=[1, 2],
        )
        result = run_stateless_graph(read_graph(variable))
        self.assertEqual(result.outputs, ([1, 2],))
        result.outputs[0].append(3)
        again = run_stateless_graph(read_graph(variable))
        self.assertEqual(again.outputs, ([1, 2],))

    def test_python_node_mutation_does_not_alias_variable(self) -> None:
        with tempfile.TemporaryDirectory() as tmp:
            script = Path(tmp) / "mutate.py"
            script.write_text(
                "def mutate(xs):\n    xs.append(3)\n    return xs\n",
                encoding="utf-8",
            )
            spec = NodeSpec(
                name="mutate",
                language="python",
                language_version="3.14",
                script=script,
                exec=ExecSpec(0, 0),
                inputs=(PinSpec("xs", "list<int>"),),
                outputs=(PinSpec("result", "list<int>"),),
            )
            variable = GraphVariable(
                id="v1",
                name="items",
                type="list<int>",
                kind="value",
                language="python",
                initial_value=[1, 2],
            )
            start = node("start", "start", exec_out=(0,))
            var = node("var", "var", data_out=(("value", "list<int>"),), variable_name="items")
            mutate = node(
                "mutate",
                "mutate",
                definition=spec,
                data_in=(("xs", "list<int>"),),
                data_out=(("result", "list<int>"),),
            )
            ret = node(
                "return",
                "return",
                exec_in=(0,),
                data_in=(("original", "list<int>"), ("mutated", "list<int>")),
            )
            graph = BoundGraph(
                nodes=(start, var, mutate, ret),
                wires=(
                    wire("w-sr", PinKind.EXEC, "start", "start-out-0", 0, "return", "return-in-0", 0),
                    wire("w-vr", PinKind.DATA, "var", "var-value-out", 0, "return", "return-original-in", 0),
                    wire("w-vm", PinKind.DATA, "var", "var-value-out", 0, "mutate", "mutate-xs-in", 0),
                    wire("w-mr", PinKind.DATA, "mutate", "mutate-result-out", 0, "return", "return-mutated-in", 1),
                ),
                variables=(variable,),
            )
            result = run_stateless_graph(graph)
            self.assertEqual(result.outputs, ([1, 2], [1, 2, 3]))

    def test_rust_variable_requires_matching_value_type(self) -> None:
        variable = GraphVariable(
            id="v1",
            name="rs_count",
            type="int",
            kind="value",
            language="rust",
            declared_type="i32",
            initial_value=0,
        )
        result = run_stateless_graph(set_graph(variable, "7"))
        self.assertEqual(result.outputs, (7,))
        with self.assertRaises(StatelessExecutionError) as ctx:
            run_stateless_graph(set_graph(variable, '"wrong"'))
        self.assertIn("expects int", str(ctx.exception))

    def test_var_set_rejects_queue_variable(self) -> None:
        variable = GraphVariable(id="v1", name="jobs", type="queue", kind="queue")
        with self.assertRaises(StatelessExecutionError) as ctx:
            run_stateless_graph(set_graph(variable, "1"))
        self.assertIn("cannot set queue variable", str(ctx.exception))


if __name__ == "__main__":
    unittest.main()
