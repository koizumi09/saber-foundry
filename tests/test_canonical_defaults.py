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
    bind_graph,
)
from saber_foundry.canonical import CanonicalError, coerce_canonical_value
from saber_foundry.catalog import (
    CatalogError,
    ExecSpec,
    NodeKind,
    NodeSpec,
    PinSpec,
    load_catalog,
)
from saber_foundry.cli import main
from saber_foundry.execution import (
    StatelessExecutionError,
    run_stateless_graph,
)
from saber_foundry.extract import Direction, PinKind, extract_graph
from saber_foundry.scene import parse_scene

from tests.graph_builder import BNode, BPin, build_excalidraw


def write_node_catalog(
    root: Path,
    *,
    name: str = "foo",
    inputs: list[dict] | None = None,
    outputs: list[dict] | None = None,
    kind: str = "script",
    graph: str | None = None,
) -> Path:
    if kind == "script":
        script = root / "lib.py"
        if not script.exists():
            script.write_text(
                "\n".join(
                    f"def {candidate}():\n    pass\n"
                    for candidate in ("foo", "bar", "node")
                ),
                encoding="utf-8",
            )
        entry = {
            "language": "python",
            "languageVersion": "3.14",
            "script": "lib.py",
            "exec": {"in": 0, "out": 0},
            "inputs": inputs or [],
            "outputs": outputs or [],
        }
    else:
        if graph is not None:
            (root / graph).write_text("{}", encoding="utf-8")
        entry = {
            "kind": "graph",
            "graph": graph or "inner.excalidraw",
            "exec": {"in": 0, "out": 0},
            "inputs": inputs or [],
            "outputs": outputs or [],
        }
    catalog = root / ".saber"
    catalog.write_text(
        json.dumps({"nodes": {name: entry}}), encoding="utf-8"
    )
    return catalog


def bnode(
    node_id: str,
    name: str,
    *,
    definition: NodeSpec | None = None,
    exec_in: tuple[tuple[int, bool], ...] = (),
    exec_out: tuple[tuple[int, bool], ...] = (),
    data_in: tuple[tuple[str, str, bool, bool, object], ...] = (),
    data_out: tuple[tuple[str, str, bool], ...] = (),
    is_start: bool = False,
    subgraph: BoundGraph | None = None,
) -> BoundNode:
    return BoundNode(
        id=node_id,
        name=name,
        is_start=is_start,
        definition=definition,
        direction=Direction.LEFT_TO_RIGHT,
        exec_inputs=tuple(
            ExecPinBinding(f"{node_id}-in-{ordinal}", ordinal=ordinal, is_error=err)
            for ordinal, err in exec_in
        ),
        exec_outputs=tuple(
            ExecPinBinding(f"{node_id}-out-{ordinal}", ordinal=ordinal, is_error=err)
            for ordinal, err in exec_out
        ),
        data_inputs=tuple(
            DataPinBinding(
                f"{node_id}-{name}-in",
                name=name,
                ordinal=ordinal,
                type=type_name,
                is_error=is_error,
                has_default=has_default,
                default=default,
            )
            for ordinal, (name, type_name, is_error, has_default, default) in enumerate(data_in)
        ),
        data_outputs=tuple(
            DataPinBinding(
                f"{node_id}-{name}-out",
                name=name,
                ordinal=ordinal,
                type=type_name,
                is_error=is_error,
            )
            for ordinal, (name, type_name, is_error) in enumerate(data_out)
        ),
        subgraph=subgraph,
    )


def bwire(
    wire_id: str,
    kind: PinKind,
    source: str,
    source_port: int,
    target: str,
    target_port: int,
) -> BoundWire:
    return BoundWire(
        id=wire_id,
        kind=kind,
        source_node_id=source,
        source_pin_id=f"{source}-pin",
        source_port=source_port,
        target_node_id=target,
        target_pin_id=f"{target}-pin",
        target_port=target_port,
        data_type="any" if kind is PinKind.DATA else None,
    )


class CanonicalValueTest(unittest.TestCase):
    def test_canonical_coercion_modes(self) -> None:
        self.assertEqual(coerce_canonical_value(1, "float"), 1.0)
        self.assertIs(type(coerce_canonical_value(1, "float")), float)
        self.assertEqual(coerce_canonical_value("hé", "bytes", source="json"), b"h\xc3\xa9")
        self.assertEqual(coerce_canonical_value([0, 255], "bytes", source="json"), b"\x00\xff")
        self.assertEqual(coerce_canonical_value({"a": 1}, "map<string, float>"), {"a": 1.0})
        self.assertIsNone(coerce_canonical_value(None, "any", source="json"))
        self.assertEqual(
            coerce_canonical_value({"a": [None, True, 1, 2.5, "x"]}, "any"),
            {"a": [None, True, 1, 2.5, "x"]},
        )
        for value, type_name, needle in [
            (True, "int", "expects int"),
            (2**63, "int", "signed 64-bit"),
            (float("nan"), "float", "non-finite"),
            (object(), "any", "JSON-compatible"),
            ({1: "x"}, "any", "keys must be strings"),
            ("nope", "int", "expects int"),
        ]:
            with self.subTest(value=value, type_name=type_name):
                with self.assertRaisesRegex(CanonicalError, needle):
                    coerce_canonical_value(value, type_name)


class CatalogDefaultValidationTest(unittest.TestCase):
    def setUp(self) -> None:
        self._tmp = tempfile.TemporaryDirectory()
        self.root = Path(self._tmp.name)

    def tearDown(self) -> None:
        self._tmp.cleanup()

    def test_valid_defaults_are_canonicalized(self) -> None:
        cases = [
            ("bool", True, True),
            ("int", 7, 7),
            ("float", 1, 1.0),
            ("string", "hello", "hello"),
            ("bytes", "hé", b"h\xc3\xa9"),
            ("bytes", [0, 255], b"\x00\xff"),
            ("list<map<string, float>>", [{"a": 1}], [{"a": 1.0}]),
            ("map<string, int>", {"a": 1}, {"a": 1}),
            ("any", None, None),
            ("any", {"a": [True, None]}, {"a": [True, None]}),
        ]
        for type_name, raw_default, expected in cases:
            with self.subTest(type_name=type_name, raw_default=raw_default):
                catalog = write_node_catalog(
                    self.root,
                    inputs=[{"name": "x", "type": type_name, "default": raw_default}],
                )
                spec = load_catalog(catalog).nodes["foo"]
                pin = spec.inputs[0]
                self.assertTrue(pin.has_default)
                self.assertEqual(pin.default, expected)
                if type_name == "float":
                    self.assertIs(type(pin.default), float)

    def test_invalid_defaults_are_catalog_errors(self) -> None:
        cases = [
            ("int", "nope", "expects int"),
            ("int", True, "expects int"),
            ("int", 2**63, "signed 64-bit"),
            ("string", None, "expects string"),
            ("bytes", [256], "bytes"),
            ("list<int>", [1, "x"], "expects int"),
            ("map<string, int>", {"a": "x"}, "expects int"),
            ("any", {"a": float("nan")}, "non-finite"),
        ]
        for type_name, raw_default, needle in cases:
            with self.subTest(type_name=type_name, raw_default=raw_default):
                # raw JSON text so NaN/Infinity cases are exercised too.
                script = self.root / "lib.py"
                script.write_text("def foo():\n    pass\n", encoding="utf-8")
                raw_default_text = (
                    "NaN" if isinstance(raw_default, float) and raw_default != raw_default
                    else json.dumps(raw_default)
                )
                (self.root / ".saber").write_text(
                    '{"nodes":{"foo":{"language":"python","languageVersion":"3.14",'
                    '"script":"lib.py","exec":{"in":0,"out":0},"inputs":[{"name":"x",'
                    f'"type":{json.dumps(type_name)},"default":{raw_default_text}}}],'
                    '"outputs":[]}}}',
                    encoding="utf-8",
                )
                with self.assertRaisesRegex(CatalogError, needle):
                    load_catalog(self.root / ".saber")

    def test_output_and_resource_defaults_are_rejected(self) -> None:
        catalog = write_node_catalog(
            self.root,
            outputs=[{"name": "out", "type": "int", "default": 1}],
        )
        with self.assertRaisesRegex(CatalogError, "only allowed on input pins"):
            load_catalog(catalog)

        catalog = write_node_catalog(
            self.root,
            name="wrapper",
            kind="graph",
            graph="inner.excalidraw",
            inputs=[{"name": "q", "type": "queue", "default": None}],
        )
        with self.assertRaisesRegex(CatalogError, "resource types cannot have default values"):
            load_catalog(catalog)

    def test_explicit_null_default_is_preserved_only_for_any(self) -> None:
        catalog = write_node_catalog(
            self.root,
            inputs=[{"name": "x", "type": "any", "default": None}],
        )
        pin = load_catalog(catalog).nodes["foo"].inputs[0]
        self.assertTrue(pin.has_default)
        self.assertIsNone(pin.default)


class BinderDefaultValidationTest(unittest.TestCase):
    def _bind(self, definition: NodeSpec):
        built = build_excalidraw(
            [
                BNode("start", "start", 0, 0, [BPin("s-exec", "diamond", "output")]),
                BNode(
                    "foo",
                    "foo",
                    300,
                    0,
                    [
                        BPin("f-exi", "diamond", "input"),
                        BPin("f-exo", "diamond", "output"),
                        BPin("f-x", "ellipse", "input", "x"),
                        BPin("f-out", "ellipse", "output", "result"),
                    ],
                ),
            ],
            [("s-exec", "f-exi")],
        )
        extraction = extract_graph(parse_scene(built))
        assert extraction.graph is not None, extraction.diagnostics
        return bind_graph(extraction.graph, {"foo": definition})

    def test_binder_coerces_manual_node_spec_defaults(self) -> None:
        definition = NodeSpec(
            name="foo",
            language="python",
            language_version="3.14",
            script=Path("foo.py"),
            exec=ExecSpec(1, 1),
            inputs=(PinSpec("x", "float", has_default=True, default=1),),
            outputs=(PinSpec("result", "int"),),
        )
        result = self._bind(definition)
        self.assertTrue(result.ok, result.diagnostics)
        assert result.graph is not None
        node = next(node for node in result.graph.nodes if node.id == "foo")
        binding = node.data_inputs[0]
        self.assertTrue(binding.has_default)
        self.assertEqual(binding.default, 1.0)
        self.assertIs(type(binding.default), float)

    def test_binder_reports_invalid_manual_defaults(self) -> None:
        definition = NodeSpec(
            name="foo",
            language="python",
            language_version="3.14",
            script=Path("foo.py"),
            exec=ExecSpec(1, 1),
            inputs=(PinSpec("x", "int", has_default=True, default="bad"),),
            outputs=(PinSpec("result", "int"),),
        )
        result = self._bind(definition)
        self.assertFalse(result.ok)
        self.assertIn("data-default-invalid", [d.code for d in result.diagnostics])

    def test_binder_rejects_output_defaults(self) -> None:
        definition = NodeSpec(
            name="foo",
            language="python",
            language_version="3.14",
            script=Path("foo.py"),
            exec=ExecSpec(1, 1),
            inputs=(),
            outputs=(PinSpec("result", "int", has_default=True, default=1),),
        )
        result = self._bind(definition)
        self.assertFalse(result.ok)
        self.assertIn("data-default-not-allowed", [d.code for d in result.diagnostics])


class InterpreterDefaultApplicationTest(unittest.TestCase):
    def setUp(self) -> None:
        self._tmp = tempfile.TemporaryDirectory()
        self.root = Path(self._tmp.name)

    def tearDown(self) -> None:
        self._tmp.cleanup()

    def test_default_is_coerced_and_mutable_defaults_do_not_persist(self) -> None:
        script = self.root / "mutate.py"
        script.write_text(
            "def mutate(xs: list[int]) -> list[int]:\n"
            "    xs.append(9)\n"
            "    return xs\n",
            encoding="utf-8",
        )
        spec = NodeSpec(
            name="mutate",
            language="python",
            language_version="3.14",
            script=script,
            exec=ExecSpec(1, 1),
            inputs=(PinSpec("xs", "list<int>"),),
            outputs=(PinSpec("result", "list<int>"),),
        )
        start = bnode("start", "start", is_start=True, exec_out=((0, False),))
        mutate = bnode(
            "mutate",
            "mutate",
            definition=spec,
            exec_in=((0, False),),
            exec_out=((0, False),),
            data_in=(("xs", "list<int>", False, True, [1, 2]),),
            data_out=(("result", "list<int>", False),),
        )
        ret = bnode(
            "return",
            "return",
            exec_in=((0, False),),
            data_in=(("result", "list<int>", False, False, None),),
        )
        graph = BoundGraph(
            nodes=(start, mutate, ret),
            wires=(
                bwire("w-s", PinKind.EXEC, "start", 0, "mutate", 0),
                bwire("w-r", PinKind.EXEC, "mutate", 0, "return", 0),
                bwire("w-d", PinKind.DATA, "mutate", 0, "return", 0),
            ),
        )
        first = run_stateless_graph(graph, ())
        second = run_stateless_graph(graph, ())
        self.assertEqual(first.outputs, ([1, 2, 9],))
        self.assertEqual(second.outputs, ([1, 2, 9],))

    def test_any_null_default_and_start_input_coercion(self) -> None:
        script = self.root / "echo.py"
        script.write_text(
            "def echo(x):\n    return x\n"
            "def as_float(x: float) -> float:\n    return x\n",
            encoding="utf-8",
        )
        echo_spec = NodeSpec(
            name="echo",
            language="python",
            language_version="3.14",
            script=script,
            exec=ExecSpec(1, 1),
            inputs=(PinSpec("x", "any"),),
            outputs=(PinSpec("result", "any"),),
        )
        start = bnode(
            "start",
            "start",
            is_start=True,
            exec_out=((0, False),),
            data_out=(("value", "float", False),),
        )
        echo = bnode(
            "echo",
            "echo",
            definition=NodeSpec(
                name="echo",
                language="python",
                language_version="3.14",
                script=script,
                exec=ExecSpec(1, 1),
                inputs=(PinSpec("x", "any"),),
                outputs=(PinSpec("result", "any"),),
            ),
            exec_in=((0, False),),
            exec_out=((0, False),),
            data_in=(("x", "any", False, True, None),),
            data_out=(("result", "any", False),),
        )
        ret = bnode(
            "return",
            "return",
            exec_in=((0, False),),
            data_in=(
                ("first", "float", False, False, None),
                ("second", "any", False, False, None),
            ),
        )
        graph = BoundGraph(
            nodes=(start, echo, ret),
            wires=(
                bwire("w-s", PinKind.EXEC, "start", 0, "echo", 0),
                bwire("w-r", PinKind.EXEC, "echo", 0, "return", 0),
                bwire("w-d0", PinKind.DATA, "start", 0, "return", 0),
                bwire("w-d1", PinKind.DATA, "echo", 0, "return", 1),
            ),
        )
        result = run_stateless_graph(graph, (3,))
        self.assertEqual(result.outputs, (3.0, None))
        self.assertIs(type(result.outputs[0]), float)

    def test_graph_node_boundary_coerces_default_and_output(self) -> None:
        inner_start = bnode(
            "inner-start",
            "start",
            is_start=True,
            exec_out=((0, False),),
            data_out=(("x", "float", False),),
        )
        inner_ret = bnode(
            "inner-return",
            "return",
            exec_in=((0, False),),
            data_in=(("result", "float", False, False, None),),
        )
        inner = BoundGraph(
            nodes=(inner_start, inner_ret),
            wires=(
                bwire("iw-e", PinKind.EXEC, "inner-start", 0, "inner-return", 0),
                bwire("iw-d", PinKind.DATA, "inner-start", 0, "inner-return", 0),
            ),
        )
        graph_definition = NodeSpec(
            name="wrapper",
            language=None,
            language_version=None,
            script=None,
            exec=ExecSpec(1, 1),
            inputs=(PinSpec("x", "float"),),
            outputs=(PinSpec("result", "float"),),
            kind=NodeKind.GRAPH,
            graph=Path("inner.excalidraw"),
        )
        start = bnode(
            "start",
            "start",
            is_start=True,
            exec_out=((0, False),),
        )
        wrapper = bnode(
            "wrapper",
            "wrapper",
            definition=graph_definition,
            exec_in=((0, False),),
            exec_out=((0, False),),
            data_in=(("x", "float", False, True, 1),),
            data_out=(("result", "float", False),),
            subgraph=inner,
        )
        ret = bnode(
            "return",
            "return",
            exec_in=((0, False),),
            data_in=(("result", "float", False, False, None),),
        )
        outer = BoundGraph(
            nodes=(start, wrapper, ret),
            wires=(
                bwire("w-s", PinKind.EXEC, "start", 0, "wrapper", 0),
                bwire("w-r", PinKind.EXEC, "wrapper", 0, "return", 0),
                bwire("w-d", PinKind.DATA, "wrapper", 0, "return", 0),
            ),
        )
        result = run_stateless_graph(outer, ())
        self.assertEqual(result.outputs, (1.0,))
        self.assertIs(type(result.outputs[0]), float)

    def test_node_test_case_can_omit_defaulted_input(self) -> None:
        script = self.root / "node.py"
        script.write_text(
            "def node(x: float) -> float:\n    return x\n",
            encoding="utf-8",
        )
        (self.root / ".saber").write_text(
            json.dumps(
                {
                    "nodes": {
                        "node": {
                            "language": "python",
                            "languageVersion": "3.14",
                            "script": "node.py",
                            "exec": {"in": 0, "out": 0},
                            "inputs": [
                                {"name": "x", "type": "float", "default": 1}
                            ],
                            "outputs": [{"name": "result", "type": "float"}],
                        }
                    }
                }
            ),
            encoding="utf-8",
        )
        (self.root / ".tests").write_text(
            json.dumps(
                {
                    "nodes": {
                        "node": [
                            {
                                "name": "uses default",
                                "inputs": {},
                                "outputs": {"result": 1.0},
                            }
                        ]
                    }
                }
            ),
            encoding="utf-8",
        )
        stdout = io.StringIO()
        stderr = io.StringIO()
        with redirect_stdout(stdout), redirect_stderr(stderr):
            code = main(["test", "--root", str(self.root), "--json"])
        self.assertEqual(code, 0, stderr.getvalue() + stdout.getvalue())
        report = json.loads(stdout.getvalue())
        self.assertTrue(report["ok"], report)


if __name__ == "__main__":
    unittest.main()
