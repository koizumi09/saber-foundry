from __future__ import annotations

import io
import json
import os
import tempfile
import unittest
from contextlib import redirect_stderr, redirect_stdout
from pathlib import Path
from unittest import mock

from saber_foundry.catalog import CatalogError, load_catalog
from saber_foundry.cli import main
from saber_foundry.rust_runtime import (
    RustCompileError,
    RustInvocationError,
    invoke_rust_node,
)
from saber_foundry.types import (
    PayloadError,
    TypeParseError,
    build_node_schema,
    format_type,
    parse_type,
)

from tests.graph_builder import BNode, BPin, build_excalidraw


def run_cli(args: list[str]) -> tuple[int, str, str]:
    stdout = io.StringIO()
    stderr = io.StringIO()
    with redirect_stdout(stdout), redirect_stderr(stderr):
        code = main(args)
    return code, stdout.getvalue(), stderr.getvalue()


class TypeGrammarTest(unittest.TestCase):
    def test_parses_and_formats_nested_types(self) -> None:
        cases = {
            "bool": "bool",
            "int": "int",
            "float": "float",
            "string": "string",
            "bytes": "bytes",
            "any": "any",
            "list<int>": "list<int>",
            "list<list<string>>": "list<list<string>>",
            "map<string, int>": "map<string, int>",
            "map<string,list<any>>": "map<string, list<any>>",
            "queue": "queue",
            "callable": "callable",
            "job": "job",
        }
        for text, expected in cases.items():
            with self.subTest(text=text):
                self.assertEqual(format_type(parse_type(text)), expected)

    def test_rejects_bad_types(self) -> None:
        for text in [
            "",
            "number",
            "list",
            "list<>",
            "list<int",
            "list<int>>",
            "map<int, string>",
            "map<string>",
            "int extra",
            "list<queue>",
            "map<string, callable>",
        ]:
            with self.subTest(text=text):
                with self.assertRaises(TypeParseError):
                    parse_type(text)


class PayloadSchemaTest(unittest.TestCase):
    def test_encodes_and_rejects_bad_python_values(self) -> None:
        schema = build_node_schema(
            (("i", "int"), ("f", "float"), ("s", "string"), ("a", "any")),
            (),
        )
        schema.encode_inputs((1, 2, "x", None))
        schema.encode_inputs((0, 0.0, "", {"k": [1, True, None]}))
        bad_cases = [
            ((True, 1.0, "x", None), "expects int"),
            ((2**63, 1.0, "x", None), "outside the signed 64-bit range"),
            ((1, "x", "x", None), "expects float"),
            ((1, 1.0, 5, None), "expects string"),
            ((1, 1.0, "x", object()), "JSON-compatible"),
            ((1, 1.0, "x", {1: "x"}), "keys must be strings"),
            ((1, 1.0, "x", float("nan")), "non-finite"),
        ]
        for values, needle in bad_cases:
            with self.subTest(values=values):
                with self.assertRaisesRegex(PayloadError, needle):
                    schema.encode_inputs(values)  # type: ignore[arg-type]

    def test_rejects_resource_types_at_payload_boundaries(self) -> None:
        for type_name in ("queue", "callable", "job"):
            with self.subTest(type_name=type_name):
                with self.assertRaisesRegex(PayloadError, "resource type"):
                    build_node_schema((("x", type_name),), ())

    def test_bytes_and_exact_failure_messages(self) -> None:
        schema = build_node_schema((("b", "bytes"),), ())
        schema.encode_inputs((b"\x00\xff",))
        with self.assertRaisesRegex(PayloadError, "expects bytes"):
            schema.encode_inputs(("text",))  # type: ignore[arg-type]


class RustRuntimeTest(unittest.TestCase):
    @classmethod
    def setUpClass(cls) -> None:
        cls._tmp = tempfile.TemporaryDirectory()
        cls.root = Path(cls._tmp.name)
        cls._old_cache = os.environ.get("SABER_RUST_CACHE")
        os.environ["SABER_RUST_CACHE"] = str(cls.root / "rust-cache")
        (cls.root / "lib.rs").write_text(
            """
use std::collections::HashMap;

pub fn add(x: i64, y: i64) -> i64 {
    println!("rust add {}", x + y);
    x + y
}
pub fn no_outputs(x: i64) {
    println!("rust ignored {}", x);
}
pub fn safe_div(x: i64, y: i64) -> i64 {
    if y == 0 {
        panic!("division by zero");
    }
    x / y
}
pub fn echo(value: SaberValue) -> SaberValue {
    value
}
pub fn bool_roundtrip(x: bool) -> bool { x }
pub fn int_roundtrip(x: i64) -> i64 { x }
pub fn float_roundtrip(x: f64) -> f64 { x }
pub fn string_roundtrip(x: String) -> String { x }
pub fn bytes_roundtrip(x: Vec<u8>) -> Vec<u8> { x }
pub fn list_bool_roundtrip(x: Vec<bool>) -> Vec<bool> { x }
pub fn list_bytes_roundtrip(x: Vec<Vec<u8>>) -> Vec<Vec<u8>> { x }
pub fn map_list_roundtrip(x: HashMap<String, Vec<i64>>) -> HashMap<String, Vec<i64>> { x }
pub fn nested_roundtrip(x: Vec<Vec<String>>) -> Vec<Vec<String>> { x }
pub fn crash() -> i64 {
    std::process::exit(3);
}
""",
            encoding="utf-8",
        )
        node = lambda inputs, outputs, **extra: {
            "language": "rust",
            "languageVersion": "1.99",
            "script": "lib.rs",
            "exec": {"in": extra.get("exec_in", 0), "out": extra.get("exec_out", 0)},
            "inputs": inputs,
            "outputs": outputs,
            **({"error": extra["error"]} if "error" in extra else {}),
        }
        pin = lambda name, type_name: {"name": name, "type": type_name}
        nodes = {
            "add": node([pin("x", "int"), pin("y", "int")], [pin("sum", "int")]),
            "no_outputs": node([pin("x", "int")], []),
            "safe_div": node(
                [pin("x", "int"), pin("y", "int")],
                [pin("quotient", "int")],
                exec_in=1,
                exec_out=1,
                error=pin("error", "string"),
            ),
            "echo": node([pin("value", "any")], [pin("value", "any")]),
            "bool_roundtrip": node([pin("x", "bool")], [pin("out", "bool")]),
            "int_roundtrip": node([pin("x", "int")], [pin("out", "int")]),
            "float_roundtrip": node([pin("x", "float")], [pin("out", "float")]),
            "string_roundtrip": node([pin("x", "string")], [pin("out", "string")]),
            "bytes_roundtrip": node([pin("x", "bytes")], [pin("out", "bytes")]),
            "list_bool_roundtrip": node(
                [pin("x", "list<bool>")], [pin("out", "list<bool>")]
            ),
            "list_bytes_roundtrip": node(
                [pin("x", "list<bytes>")], [pin("out", "list<bytes>")]
            ),
            "map_list_roundtrip": node(
                [pin("x", "map<string, list<int>>")],
                [pin("out", "map<string, list<int>>")],
            ),
            "nested_roundtrip": node(
                [pin("x", "list<list<string>>")],
                [pin("out", "list<list<string>>")],
            ),
            "crash": node([], [pin("out", "int")]),
            "broken_syntax": node([], [pin("out", "int")]),
            "not_in_script": {
                **node([], [pin("out", "int")]),
                "script": "missing_fn.rs",
            },
            "broken_syntax": {
                **node([], [pin("out", "int")]),
                "script": "bad_syntax.rs",
            },
        }
        (cls.root / "bad_syntax.rs").write_text(
            'pub fn broken_syntax() -> i64 {\n    let value: i64 = "not a number";\n    value\n}\n',
            encoding="utf-8",
        )
        (cls.root / "missing_fn.rs").write_text(
            "pub fn other() -> i64 { 1 }\n", encoding="utf-8"
        )
        (cls.root / ".saber").write_text(json.dumps({"nodes": nodes}), encoding="utf-8")
        cls.catalog = load_catalog(cls.root / ".saber")

    @classmethod
    def tearDownClass(cls) -> None:
        if cls._old_cache is None:
            os.environ.pop("SABER_RUST_CACHE", None)
        else:
            os.environ["SABER_RUST_CACHE"] = cls._old_cache
        cls._tmp.cleanup()

    def test_roundtrips_all_supported_types(self) -> None:
        cases = [
            ("bool_roundtrip", (True,)),
            ("bool_roundtrip", (False,)),
            ("int_roundtrip", (0,)),
            ("int_roundtrip", (-(2**63),)),
            ("int_roundtrip", (2**63 - 1,)),
            ("float_roundtrip", (1.5,)),
            ("string_roundtrip", ("",)),
            ("string_roundtrip", ("héllo",)),
            ("bytes_roundtrip", (b"\x00\xffa",)),
            ("list_bool_roundtrip", ([True, False, True],)),
            ("list_bool_roundtrip", ([],)),
            ("list_bytes_roundtrip", ([b"a", b""],)),
            ("map_list_roundtrip", ({"a": [1, 2], "b": []},)),
            ("map_list_roundtrip", ({},)),
            ("nested_roundtrip", ([["x", "y"], []],)),
            ("echo", (None,)),
            ("echo", (True,)),
            ("echo", (42,)),
            ("echo", (1.5,)),
            ("echo", ("x",)),
            ("echo", ([],)),
            ("echo", ({},)),
            ("echo", ({"a": [1, None, True, {"b": "c"}]},)),
        ]
        for node_name, inputs in cases:
            with self.subTest(node_name=node_name, inputs=inputs):
                result = invoke_rust_node(self.catalog.nodes[node_name], inputs)
                self.assertEqual(result, inputs)

    def test_add_and_stdout_capture(self) -> None:
        stdout = io.StringIO()
        with redirect_stdout(stdout):
            result = invoke_rust_node(self.catalog.nodes["add"], (2, 3))
        self.assertEqual(result, (5,))
        self.assertIn("rust add 5", stdout.getvalue())

    def test_zero_outputs(self) -> None:
        stdout = io.StringIO()
        with redirect_stdout(stdout):
            result = invoke_rust_node(self.catalog.nodes["no_outputs"], (7,))
        self.assertEqual(result, ())
        self.assertIn("rust ignored 7", stdout.getvalue())

    def test_panic_is_reported_as_invocation_error(self) -> None:
        stderr = io.StringIO()
        with redirect_stderr(stderr):
            with self.assertRaises(RustInvocationError) as caught:
                invoke_rust_node(self.catalog.nodes["safe_div"], (1, 0))
        self.assertEqual(caught.exception.exception_type, "panic")
        self.assertIn("division by zero", caught.exception.message)
        self.assertIn("division by zero", stderr.getvalue())

    def test_compile_errors_are_actionable(self) -> None:
        for node_name, needle, script_name in [
            ("broken_syntax", "mismatched types", "bad_syntax.rs"),
            ("not_in_script", "not_in_script", "missing_fn.rs"),
        ]:
            with self.subTest(node_name=node_name):
                with self.assertRaises(RustCompileError) as caught:
                    invoke_rust_node(self.catalog.nodes[node_name], ())
                self.assertIn(script_name, str(caught.exception))
                self.assertIn(needle, str(caught.exception))

    def test_worker_crash_is_reported(self) -> None:
        with self.assertRaisesRegex(Exception, "exited before responding|exit code 3"):
            invoke_rust_node(self.catalog.nodes["crash"], ())

    def test_missing_rustc_is_reported(self) -> None:
        with mock.patch.dict(os.environ, {"SABER_RUSTC": "/definitely/missing/rustc"}):
            with self.assertRaisesRegex(RustCompileError, "was not found"):
                invoke_rust_node(self.catalog.nodes["no_outputs"], (1,))

    def test_payload_error_and_cache_do_not_touch_project(self) -> None:
        with self.assertRaisesRegex(PayloadError, "expects int"):
            invoke_rust_node(self.catalog.nodes["add"], ("2", 3))  # type: ignore[arg-type]
        # Build artifacts never land in the project directory.
        project_entries = {path.name for path in self.root.iterdir()}
        self.assertTrue(
            project_entries <= {
                ".saber",
                "lib.rs",
                "bad_syntax.rs",
                "missing_fn.rs",
                "rust-cache",
            }
        )
        self.assertFalse(
            any(name.startswith("saber_") for name in project_entries)
        )


class MixedLanguageGraphTest(unittest.TestCase):
    def setUp(self) -> None:
        self._tmp = tempfile.TemporaryDirectory()
        self.root = Path(self._tmp.name)
        self._old_cache = os.environ.get("SABER_RUST_CACHE")
        os.environ["SABER_RUST_CACHE"] = str(self.root / "rust-cache")

    def tearDown(self) -> None:
        if self._old_cache is None:
            os.environ.pop("SABER_RUST_CACHE", None)
        else:
            os.environ["SABER_RUST_CACHE"] = self._old_cache
        self._tmp.cleanup()

    def write_project(self) -> None:
        (self.root / "lib.rs").write_text(
            """
use std::collections::HashMap;

pub fn add(x: i64, y: i64) -> i64 {
    println!("rust add {}", x + y);
    x + y
}
pub fn safe_div(x: i64, y: i64) -> i64 {
    if y == 0 {
        panic!("division by zero");
    }
    x / y
}
pub fn boom(x: i64) -> i64 {
    if x == 0 {
        panic!("boom on zero");
    }
    10 / x
}
pub fn collect(xs: Vec<i64>) -> SaberValue {
    let mut m = HashMap::new();
    m.insert("sum".to_string(), SaberValue::Int(xs.iter().sum()));
    m.insert(
        "values".to_string(),
        SaberValue::List(xs.iter().map(|v| SaberValue::Int(*v)).collect()),
    );
    SaberValue::Map(m)
}
""",
            encoding="utf-8",
        )
        (self.root / "py.py").write_text(
            """
def double_it(x: int) -> int:
    print(f"python got {x}")
    return x * 2

def fallback(x: int) -> int:
    return x + 100
""",
            encoding="utf-8",
        )
        pin = lambda name, type_name: {"name": name, "type": type_name}
        nodes = {
            "add": {
                "language": "rust",
                "languageVersion": "1.99",
                "script": "lib.rs",
                "exec": {"in": 1, "out": 1},
                "inputs": [pin("x", "int"), pin("y", "int")],
                "outputs": [pin("sum", "int")],
            },
            "double_it": {
                "language": "python",
                "languageVersion": "3.14",
                "script": "py.py",
                "exec": {"in": 1, "out": 1},
                "inputs": [pin("x", "int")],
                "outputs": [pin("result", "int")],
            },
            "fallback": {
                "language": "python",
                "languageVersion": "3.14",
                "script": "py.py",
                "exec": {"in": 1, "out": 1},
                "inputs": [pin("x", "int")],
                "outputs": [pin("result", "int")],
            },
            "safe_div": {
                "language": "rust",
                "languageVersion": "1.99",
                "script": "lib.rs",
                "exec": {"in": 1, "out": 1},
                "inputs": [pin("x", "int"), pin("y", "int")],
                "outputs": [pin("quotient", "int")],
                "error": pin("error", "string"),
            },
            "collect": {
                "language": "rust",
                "languageVersion": "1.99",
                "script": "lib.rs",
                "exec": {"in": 0, "out": 0},
                "inputs": [pin("xs", "list<int>")],
                "outputs": [pin("value", "any")],
            },
            "boom": {
                "language": "rust",
                "languageVersion": "1.99",
                "script": "lib.rs",
                "exec": {"in": 1, "out": 1},
                "inputs": [pin("x", "int")],
                "outputs": [pin("result", "int")],
            },
        }
        (self.root / ".saber").write_text(json.dumps({"nodes": nodes}), encoding="utf-8")

    def mixed_graph(self) -> Path:
        nodes = [
            BNode(
                "start",
                "start",
                0,
                0,
                [
                    BPin("s-exec", "diamond", "output"),
                    BPin("s-x", "ellipse", "output", "x: int"),
                    BPin("s-y", "ellipse", "output", "y: int"),
                ],
            ),
            BNode(
                "add",
                "add",
                300,
                0,
                [
                    BPin("a-exi", "diamond", "input"),
                    BPin("a-x", "ellipse", "input", "x"),
                    BPin("a-y", "ellipse", "input", "y"),
                    BPin("a-exo", "diamond", "output"),
                    BPin("a-out", "ellipse", "output", "sum"),
                ],
            ),
            BNode(
                "dbl",
                "double_it",
                600,
                0,
                [
                    BPin("d-exi", "diamond", "input"),
                    BPin("d-x", "ellipse", "input", "x"),
                    BPin("d-exo", "diamond", "output"),
                    BPin("d-out", "ellipse", "output", "result"),
                ],
            ),
            BNode(
                "ret",
                "return",
                900,
                0,
                [
                    BPin("r-ex", "diamond", "input"),
                    BPin("r-out", "ellipse", "input", "value: int"),
                ],
            ),
        ]
        wires = [
            ("s-exec", "a-exi"),
            ("s-x", "a-x"),
            ("s-y", "a-y"),
            ("a-exo", "d-exi"),
            ("a-out", "d-x"),
            ("d-exo", "r-ex"),
            ("d-out", "r-out"),
        ]
        path = self.root / "mixed.excalidraw"
        path.write_text(json.dumps(build_excalidraw(nodes, wires)), encoding="utf-8")
        return path

    def test_cli_runs_mixed_language_graph(self) -> None:
        self.write_project()
        graph = self.mixed_graph()
        code, stdout, stderr = run_cli(
            [
                "run",
                str(graph),
                "--input",
                "x=3",
                "--input",
                "y=4",
                "--json",
            ]
        )
        self.assertEqual(code, 0, stderr)
        payload = json.loads(stdout)
        self.assertTrue(payload["ok"])
        self.assertEqual(payload["outputs"], {"value": 14})
        self.assertEqual(payload["stdout"], "rust add 7\npython got 7\n")
        self.assertEqual(payload["stderr"], "")
        self.assertEqual(
            [(record["nodeName"], record["inputs"], record["outputs"]) for record in payload["records"]],
            [("add", [3, 4], [7]), ("double_it", [7], [14])],
        )

    def test_cli_rust_error_pin_routes_to_error_path(self) -> None:
        self.write_project()
        nodes = [
            BNode(
                "start",
                "start",
                0,
                0,
                [
                    BPin("s-exec", "diamond", "output"),
                    BPin("s-x", "ellipse", "output", "x: int"),
                    BPin("s-y", "ellipse", "output", "y: int"),
                ],
            ),
            BNode(
                "div",
                "safe_div",
                300,
                0,
                [
                    BPin("d-exi", "diamond", "input"),
                    BPin("d-x", "ellipse", "input", "x"),
                    BPin("d-y", "ellipse", "input", "y"),
                    BPin("d-exo", "diamond", "output"),
                    BPin("d-err-ex", "diamond", "output"),
                    BPin("d-out", "ellipse", "output", "quotient"),
                    BPin("d-err", "ellipse", "output", "error"),
                ],
            ),
            BNode(
                "fb",
                "fallback",
                600,
                0,
                [
                    BPin("f-exi", "diamond", "input"),
                    BPin("f-x", "ellipse", "input", "x"),
                    BPin("f-exo", "diamond", "output"),
                    BPin("f-out", "ellipse", "output", "result"),
                ],
            ),
            BNode(
                "ret",
                "return",
                900,
                0,
                [
                    BPin("r-ex", "diamond", "input"),
                    BPin("r-out", "ellipse", "input", "value: int"),
                ],
            ),
        ]
        wires = [
            ("s-exec", "d-exi"),
            ("s-x", "d-x"),
            ("s-y", "d-y"),
            ("d-err-ex", "f-exi"),
            ("s-x", "f-x"),
            ("f-exo", "r-ex"),
            ("f-out", "r-out"),
        ]
        graph = self.root / "error_path.excalidraw"
        graph.write_text(json.dumps(build_excalidraw(nodes, wires)), encoding="utf-8")
        code, stdout, stderr = run_cli(
            [
                "run",
                str(graph),
                "--input",
                "x=10",
                "--input",
                "y=0",
                "--input",
                "never=0",
                "--json",
            ]
        )
        # `never` is not a declared graph input: usage error.
        self.assertEqual(code, 1)
        payload = json.loads(stdout)
        self.assertEqual(payload["phase"], "input")

        code, stdout, stderr = run_cli(
            [
                "run",
                str(graph),
                "--input",
                "x=10",
                "--input",
                "y=0",
                "--json",
            ]
        )
        self.assertEqual(code, 0, stderr)
        payload = json.loads(stdout)
        self.assertEqual(payload["outputs"], {"value": 110})
        records = payload["records"]
        self.assertEqual(records[0]["nodeName"], "safe_div")
        self.assertIn("division by zero", records[0]["error"])
        self.assertEqual(records[0]["outputs"], [])
        self.assertEqual(records[1]["nodeName"], "fallback")
        self.assertEqual(records[1]["outputs"], [110])

    def test_cli_rust_runtime_failure_json_and_compile_failure(self) -> None:
        self.write_project()
        nodes = [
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
                "boom",
                "boom",
                300,
                0,
                [
                    BPin("b-exi", "diamond", "input"),
                    BPin("b-x", "ellipse", "input", "x"),
                    BPin("b-exo", "diamond", "output"),
                    BPin("b-out", "ellipse", "output", "result"),
                ],
            ),
            BNode(
                "ret",
                "return",
                600,
                0,
                [
                    BPin("r-ex", "diamond", "input"),
                    BPin("r-out", "ellipse", "input", "value: int"),
                ],
            ),
        ]
        wires = [
            ("s-exec", "b-exi"),
            ("s-x", "b-x"),
            ("b-exo", "r-ex"),
            ("b-out", "r-out"),
        ]
        graph = self.root / "panic.excalidraw"
        graph.write_text(json.dumps(build_excalidraw(nodes, wires)), encoding="utf-8")
        code, stdout, stderr = run_cli(
            ["run", str(graph), "--input", "x=0", "--json"]
        )
        self.assertEqual(code, 2, stderr)
        payload = json.loads(stdout)
        self.assertFalse(payload["ok"])
        self.assertEqual(payload["phase"], "runtime")
        self.assertEqual(payload["error"]["type"], "panic")
        self.assertEqual(payload["error"]["nodeName"], "boom")
        self.assertEqual(payload["error"]["nodeId"], "boom")
        self.assertIn("boom on zero", payload["error"]["message"])
        self.assertIn("boom on zero", payload["error"]["traceback"])

        # Replace the Rust script with invalid code: compile phase, exit 1.
        (self.root / "lib.rs").write_text("pub fn add( {", encoding="utf-8")
        code, stdout, _ = run_cli(
            [
                "run",
                str(self.mixed_graph()),
                "--input",
                "x=1",
                "--input",
                "y=2",
                "--json",
            ]
        )
        self.assertEqual(code, 1)
        payload = json.loads(stdout)
        self.assertEqual(payload["phase"], "compile")
        self.assertIn("failed to compile Rust script", payload["message"])

    def test_saber_test_runs_rust_and_graph_nodes(self) -> None:
        self.write_project()
        # Inner graph node wrapping the Rust `add` node.
        inner_nodes = [
            BNode(
                "start",
                "start",
                0,
                0,
                [
                    BPin("s-exec", "diamond", "output"),
                    BPin("s-x", "ellipse", "output", "x: int"),
                    BPin("s-y", "ellipse", "output", "y: int"),
                ],
            ),
            BNode(
                "add",
                "add",
                300,
                0,
                [
                    BPin("a-exi", "diamond", "input"),
                    BPin("a-x", "ellipse", "input", "x"),
                    BPin("a-y", "ellipse", "input", "y"),
                    BPin("a-exo", "diamond", "output"),
                    BPin("a-out", "ellipse", "output", "sum"),
                ],
            ),
            BNode(
                "ret",
                "return",
                600,
                0,
                [
                    BPin("r-ex", "diamond", "input"),
                    BPin("r-out", "ellipse", "input", "sum: int"),
                ],
            ),
        ]
        inner_wires = [
            ("s-exec", "a-exi"),
            ("s-x", "a-x"),
            ("s-y", "a-y"),
            ("a-exo", "r-ex"),
            ("a-out", "r-out"),
        ]
        (self.root / "wrap.excalidraw").write_text(
            json.dumps(build_excalidraw(inner_nodes, inner_wires)),
            encoding="utf-8",
        )
        catalog = json.loads((self.root / ".saber").read_text(encoding="utf-8"))
        catalog["nodes"]["wrap"] = {
            "kind": "graph",
            "graph": "wrap.excalidraw",
            "exec": {"in": 1, "out": 1},
            "inputs": [
                {"name": "x", "type": "int"},
                {"name": "y", "type": "int"},
            ],
            "outputs": [{"name": "sum", "type": "int"}],
        }
        (self.root / ".saber").write_text(json.dumps(catalog), encoding="utf-8")
        tests = {
            "nodes": {
                "add": [
                    {
                        "name": "adds ints",
                        "inputs": {"x": 2, "y": 3},
                        "outputs": {"sum": 5},
                    },
                    {
                        "name": "rejects wrong input type",
                        "inputs": {"x": "2", "y": 3},
                        "raises": {"type": "TypeError"},
                    },
                ],
                "safe_div": [
                    {
                        "name": "divides",
                        "inputs": {"x": 10, "y": 2},
                        "outputs": {"quotient": 5},
                    },
                    {
                        "name": "reports error pin failure",
                        "inputs": {"x": 10, "y": 0},
                        "error": {"messageContains": "division by zero"},
                    },
                    {
                        "name": "panic type",
                        "inputs": {"x": 10, "y": 0},
                        "raises": {"type": "panic"},
                    },
                ],
                "collect": [
                    {
                        "name": "returns JSON-compatible structure",
                        "inputs": {"xs": [1, 2, 3]},
                        "outputs": {
                            "value": {"sum": 6, "values": [1, 2, 3]}
                        },
                    }
                ],
                "wrap": [
                    {
                        "name": "inner graph calls Rust",
                        "inputs": {"x": 4, "y": 5},
                        "outputs": {"sum": 9},
                    }
                ],
            }
        }
        (self.root / ".tests").write_text(json.dumps(tests), encoding="utf-8")
        code, stdout, stderr = run_cli(["test", "--root", str(self.root), "--json"])
        self.assertEqual(code, 0, stderr)
        report = json.loads(stdout)
        self.assertTrue(report["ok"], report)
        self.assertEqual(
            {suite["node"] for suite in report["nodes"]},
            {"add", "safe_div", "collect", "wrap"},
        )

        # Make one case fail and verify strict comparison catches it.
        tests["nodes"]["add"][0]["outputs"]["sum"] = 6
        (self.root / ".tests").write_text(json.dumps(tests), encoding="utf-8")
        code, stdout, _ = run_cli(
            ["test", "--root", str(self.root), "--node", "add", "--json"]
        )
        self.assertEqual(code, 1)
        report = json.loads(stdout)
        self.assertFalse(report["ok"])
        self.assertEqual(report["nodes"][0]["cases"][0]["status"], "failed")
        self.assertIn("output mismatch", report["nodes"][0]["cases"][0]["message"])


class CatalogPolyglotValidationTest(unittest.TestCase):
    def setUp(self) -> None:
        self._tmp = tempfile.TemporaryDirectory()
        self.root = Path(self._tmp.name)

    def tearDown(self) -> None:
        self._tmp.cleanup()

    def write(self, script_name: str, source: str, node: dict) -> Path:
        (self.root / script_name).write_text(source, encoding="utf-8")
        (self.root / ".saber").write_text(
            json.dumps({"nodes": {"node": node}}), encoding="utf-8"
        )
        return self.root / ".saber"

    def base_node(self, **overrides: object) -> dict:
        node = {
            "language": "rust",
            "languageVersion": "1.99",
            "script": "lib.rs",
            "exec": {"in": 0, "out": 0},
            "inputs": [{"name": "x", "type": "int"}],
            "outputs": [{"name": "out", "type": "int"}],
        }
        node.update(overrides)
        return node

    def test_supported_languages_and_rust_types_are_validated(self) -> None:
        path = self.write("lib.rs", "pub fn node(x: i64) -> i64 { x }", self.base_node())
        self.assertEqual(load_catalog(path).nodes["node"].language, "rust")

        path = self.write(
            "lib.rs",
            "pub fn node(x: i64) -> i64 { x }",
            self.base_node(language="ruby"),
        )
        with self.assertRaisesRegex(CatalogError, "is not supported"):
            load_catalog(path)

        path = self.write(
            "lib.rs",
            "pub fn node(x: i64) -> i64 { x }",
            self.base_node(inputs=[{"name": "x", "type": "list<"}]),
        )
        with self.assertRaisesRegex(CatalogError, "invalid type"):
            load_catalog(path)

        # Rust node names must be valid Rust identifiers (catalog keys).
        (self.root / "lib.rs").write_text(
            "pub fn node(x: i64) -> i64 { x }", encoding="utf-8"
        )
        (self.root / ".saber").write_text(
            json.dumps({"nodes": {"not-valid": self.base_node()}}), encoding="utf-8"
        )
        with self.assertRaisesRegex(CatalogError, "valid Rust function identifier"):
            load_catalog(self.root / ".saber")

    def test_python_pin_types_remain_free_form(self) -> None:
        (self.root / "lib.py").write_text("def node(x):\n    return x\n", encoding="utf-8")
        node = self.base_node(
            language="python",
            languageVersion="3.14",
            script="lib.py",
            inputs=[{"name": "x", "type": "custom-doc-type"}],
        )
        (self.root / ".saber").write_text(
            json.dumps({"nodes": {"node": node}}), encoding="utf-8"
        )
        catalog = load_catalog(self.root / ".saber")
        self.assertEqual(catalog.nodes["node"].inputs[0].type, "custom-doc-type")


if __name__ == "__main__":
    unittest.main()
