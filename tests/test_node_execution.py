from __future__ import annotations

import tempfile
import unittest
from pathlib import Path

from saber_foundry.catalog import ExecSpec, NodeSpec, PinSpec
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
