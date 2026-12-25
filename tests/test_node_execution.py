from __future__ import annotations

import json
import os
import tempfile
import unittest
from pathlib import Path

from saber_foundry.catalog import (
    CatalogError,
    ExecSpec,
    NodeSpec,
    PinSpec,
    load_catalog,
)
from saber_foundry.execution import (
    NodeCompileError,
    NodeInvocationError,
    NodePayloadError,
    invoke_script_node,
)


def python_spec(
    root: Path,
    name: str,
    source: str,
    *,
    inputs: tuple[PinSpec, ...] = (),
    outputs: tuple[PinSpec, ...] = (),
) -> NodeSpec:
    script = root / f"{name}.py"
    script.write_text(source, encoding="utf-8")
    return NodeSpec(
        name=name,
        language="python",
        language_version="3.14",
        script=script,
        exec=ExecSpec(0, 0),
        inputs=inputs,
        outputs=outputs,
    )


class ScriptNodeInvocationTest(unittest.TestCase):
    def setUp(self) -> None:
        self._tmp = tempfile.TemporaryDirectory()
        self.root = Path(self._tmp.name)

    def tearDown(self) -> None:
        self._tmp.cleanup()

    def test_python_node_uses_fresh_state_every_call(self) -> None:
        spec = python_spec(
            self.root,
            "next_value",
            "counter = 0\n"
            "def next_value() -> int:\n"
            "    global counter\n"
            "    counter += 1\n"
            "    return counter\n",
            outputs=(PinSpec("value", "int"),),
        )
        self.assertEqual(invoke_script_node(spec, ()), (1,))
        self.assertEqual(invoke_script_node(spec, ()), (1,))
        self.assertEqual(invoke_script_node(spec, ()), (1,))

    def test_python_boundary_encodes_and_decodes_canonical_values(self) -> None:
        spec = python_spec(
            self.root,
            "mutate_input",
            "class MyInt(int):\n"
            "    pass\n"
            "def mutate_input(values: list[int]) -> int:\n"
            "    values.append(99)\n"
            "    return MyInt(7)\n",
            inputs=(PinSpec("values", "list<int>"),),
            outputs=(PinSpec("result", "int"),),
        )
        original = [1, 2]
        result = invoke_script_node(spec, (original,))
        self.assertEqual(original, [1, 2])
        self.assertEqual(result, (7,))
        self.assertIs(type(result[0]), int)

    def test_python_errors_are_structured(self) -> None:
        spec = python_spec(
            self.root,
            "fail",
            "def fail(x: int) -> int:\n"
            "    raise ValueError('bad value')\n",
            inputs=(PinSpec("x", "int"),),
            outputs=(PinSpec("out", "int"),),
        )
        with self.assertRaises(NodeInvocationError) as caught:
            invoke_script_node(spec, (1,))
        self.assertEqual(caught.exception.exception_type, "ValueError")
        self.assertEqual(caught.exception.original_message, "bad value")
        self.assertIn("ValueError", caught.exception.traceback_text)

        with self.assertRaises(NodePayloadError) as payload:
            invoke_script_node(spec, ("not an int",))  # type: ignore[arg-type]
        self.assertEqual(payload.exception.exception_type, "TypeError")

    def test_python_wrong_output_type_fails_at_protobuf_boundary(self) -> None:
        spec = python_spec(
            self.root,
            "wrong",
            "def wrong() -> int:\n"
            "    return {'not': 'an int'}\n",
            outputs=(PinSpec("out", "int"),),
        )
        with self.assertRaises(NodePayloadError):
            invoke_script_node(spec, ())

    def test_python_syntax_error_is_compile_error(self) -> None:
        spec = python_spec(
            self.root,
            "broken",
            "def broken(:\n",
            outputs=(PinSpec("out", "int"),),
        )
        with self.assertRaises(NodeCompileError):
            invoke_script_node(spec, ())

    def test_rust_node_is_wrapped_by_invoker(self) -> None:
        script = self.root / "add.rs"
        script.write_text(
            "pub fn add(x: i64, y: i64) -> i64 { x + y }\n",
            encoding="utf-8",
        )
        spec = NodeSpec(
            name="add",
            language="rust",
            language_version="1.99",
            script=script,
            exec=ExecSpec(0, 0),
            inputs=(PinSpec("x", "int"), PinSpec("y", "int")),
            outputs=(PinSpec("sum", "int"),),
        )
        self.assertEqual(invoke_script_node(spec, (2, 3)), (5,))

    def test_python_helpers_are_loaded_fresh_per_invocation(self) -> None:
        helper = self.root / "helper.py"
        helper.write_text(
            "counter = 0\n"
            "def bump():\n"
            "    global counter\n"
            "    counter += 1\n"
            "    return counter\n",
            encoding="utf-8",
        )
        spec = python_spec(
            self.root,
            "use_helper",
            "import helper\n"
            "def use_helper() -> int:\n"
            "    return helper.bump()\n",
            outputs=(PinSpec("result", "int"),),
        )
        spec = NodeSpec(
            **{
                **{field: getattr(spec, field) for field in spec.__slots__},
                "files": (helper,),
                "catalog_dir": self.root,
            }
        )
        self.assertEqual(invoke_script_node(spec, ()), (1,))
        self.assertEqual(invoke_script_node(spec, ()), (1,))

    def test_python_helper_packages_and_stdlib_imports(self) -> None:
        pkg = self.root / "helpers"
        pkg.mkdir()
        (pkg / "__init__.py").write_text("", encoding="utf-8")
        (pkg / "math_utils.py").write_text(
            "import math\n"
            "def hypot_rounded(x: int, y: int) -> int:\n"
            "    return round(math.hypot(x, y))\n",
            encoding="utf-8",
        )
        spec = python_spec(
            self.root,
            "calc",
            "from helpers.math_utils import hypot_rounded\n"
            "def calc(x: int, y: int) -> int:\n"
            "    return hypot_rounded(x, y)\n",
            inputs=(PinSpec("x", "int"), PinSpec("y", "int")),
            outputs=(PinSpec("result", "int"),),
        )
        spec = NodeSpec(
            **{
                **{field: getattr(spec, field) for field in spec.__slots__},
                "files": tuple(sorted(pkg.glob("*"))),
                "catalog_dir": self.root,
            }
        )
        self.assertEqual(invoke_script_node(spec, (3, 4)), (5,))

    def test_catalog_declares_expands_and_validates_helper_files(self) -> None:
        helpers = self.root / "lib"
        helpers.mkdir()
        (helpers / "util.py").write_text("VALUE = 1\n", encoding="utf-8")
        (self.root / "node.py").write_text(
            "from lib.util import VALUE\ndef node() -> int:\n    return VALUE\n",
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
                            "files": ["lib"],
                            "exec": {"in": 0, "out": 0},
                            "inputs": [],
                            "outputs": [{"name": "result", "type": "int"}],
                        }
                    }
                }
            ),
            encoding="utf-8",
        )
        spec = load_catalog(self.root / ".saber").nodes["node"]
        self.assertEqual(
            [path.name for path in spec.files],
            ["util.py"],
        )
        self.assertEqual(invoke_script_node(spec, ()), (1,))
        self.assertEqual(spec.catalog_dir, self.root.resolve())

        (self.root / ".saber").write_text(
            json.dumps(
                {
                    "nodes": {
                        "node": {
                            "language": "python",
                            "languageVersion": "3.14",
                            "script": "node.py",
                            "files": ["../outside.py"],
                            "exec": {"in": 0, "out": 0},
                            "inputs": [],
                            "outputs": [{"name": "result", "type": "int"}],
                        }
                    }
                }
            ),
            encoding="utf-8",
        )
        with self.assertRaisesRegex(CatalogError, "must stay inside the catalog directory"):
            load_catalog(self.root / ".saber")

    def test_rust_local_helper_and_cargo_dependency(self) -> None:
        cache = self.root / "rust-cache"
        dep = self.root / "depcrate"
        (dep / "src").mkdir(parents=True)
        (dep / "Cargo.toml").write_text(
            "[package]\n"
            'name = "depcrate"\n'
            'version = "0.1.0"\n'
            'edition = "2021"\n',
            encoding="utf-8",
        )
        (dep / "src" / "lib.rs").write_text(
            "pub fn add_two(x: i64) -> i64 { x + 2 }\n",
            encoding="utf-8",
        )
        (self.root / "Cargo.toml").write_text(
            "[package]\n"
            'name = "unused"\n'
            'version = "0.1.0"\n'
            'edition = "2021"\n'
            "[lib]\n"
            'path = "depcrate/src/lib.rs"\n'
            "[dependencies]\n"
            'depcrate = { path = "depcrate" }\n',
            encoding="utf-8",
        )
        helper = self.root / "helper.rs"
        helper.write_text(
            "pub fn add_one(x: i64) -> i64 { x + 1 }\n",
            encoding="utf-8",
        )
        script = self.root / "node.rs"
        script.write_text(
            "mod helper;\n"
            "pub fn combined(x: i64) -> i64 { depcrate::add_two(helper::add_one(x)) }\n",
            encoding="utf-8",
        )
        (self.root / ".saber").write_text(
            json.dumps(
                {
                    "nodes": {
                        "combined": {
                            "language": "rust",
                            "languageVersion": "1.99",
                            "script": "node.rs",
                            "files": ["helper.rs", "Cargo.toml", "depcrate"],
                            "exec": {"in": 0, "out": 0},
                            "inputs": [{"name": "x", "type": "int"}],
                            "outputs": [{"name": "result", "type": "int"}],
                        }
                    }
                }
            ),
            encoding="utf-8",
        )
        previous = os.environ.get("SABER_RUST_CACHE")
        os.environ["SABER_RUST_CACHE"] = str(cache)
        try:
            spec = load_catalog(self.root / ".saber").nodes["combined"]
            self.assertEqual(invoke_script_node(spec, (40,)), (43,))
            helper.write_text(
                "pub fn add_one(x: i64) -> i64 { x + 5 }\n",
                encoding="utf-8",
            )
            self.assertEqual(invoke_script_node(spec, (40,)), (47,))
        finally:
            if previous is None:
                os.environ.pop("SABER_RUST_CACHE", None)
            else:
                os.environ["SABER_RUST_CACHE"] = previous

    def test_rust_compile_error_is_structured(self) -> None:
        script = self.root / "bad.rs"
        script.write_text(
            "pub fn bad() -> i64 { let x: i64 = \"no\"; x }\n",
            encoding="utf-8",
        )
        spec = NodeSpec(
            name="bad",
            language="rust",
            language_version="1.99",
            script=script,
            exec=ExecSpec(0, 0),
            inputs=(),
            outputs=(PinSpec("out", "int"),),
        )
        with self.assertRaises(NodeCompileError) as caught:
            invoke_script_node(spec, ())
        self.assertIn("failed to compile Rust script", str(caught.exception))


if __name__ == "__main__":
    unittest.main()
