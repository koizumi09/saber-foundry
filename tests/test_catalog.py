from __future__ import annotations

import json
import tempfile
import unittest
from pathlib import Path

from saber_foundry.catalog import (
    CatalogError,
    ExecSpec,
    PinSpec,
    discover_catalogs,
    load_catalog,
    load_workspace,
)

REPO_ROOT = Path(__file__).resolve().parent.parent
EXAMPLES = REPO_ROOT / "tests" / "fixtures" / "project"


def node_metadata(
    *,
    script: str = "lib.py",
    language: str = "python",
    language_version: str = "3.14",
    exec_in: int = 0,
    exec_out: int = 0,
    inputs: list[dict[str, str]] | None = None,
    outputs: list[dict[str, str]] | None = None,
    error: dict[str, str] | None = None,
) -> dict:
    data = {
        "language": language,
        "languageVersion": language_version,
        "script": script,
        "exec": {"in": exec_in, "out": exec_out},
        "inputs": inputs or [],
        "outputs": outputs or [],
    }
    if error is not None:
        data["error"] = error
    return data


class ReferenceFixturesTest(unittest.TestCase):
    def test_reference_catalog_loads(self) -> None:
        catalog = load_catalog(EXAMPLES / ".saber")

        self.assertEqual(
            set(catalog.nodes),
            {"source", "increment", "print", "is_positive", "is_negative"},
        )
        increment = catalog.nodes["increment"]
        self.assertEqual(increment.script, (EXAMPLES / "scripts" / "math.py").resolve())
        self.assertEqual(increment.exec, ExecSpec(inputs=1, outputs=1))
        self.assertEqual(increment.inputs, (PinSpec(name="x", type="int"),))
        self.assertEqual(increment.outputs, (PinSpec(name="result", type="int"),))

        self.assertEqual(catalog.nodes["source"].exec, ExecSpec(inputs=0, outputs=0))
        self.assertEqual(
            catalog.nodes["source"].outputs, (PinSpec(name="value", type="int"),)
        )
        self.assertEqual(catalog.nodes["source"].script, increment.script)

    def test_reference_workspace_discovers_catalog(self) -> None:
        nodes = load_workspace(EXAMPLES)
        self.assertEqual(
            set(nodes),
            {"source", "increment", "print", "is_positive", "is_negative"},
        )

    def test_start_is_not_in_catalog(self) -> None:
        catalog = load_catalog(EXAMPLES / ".saber")
        self.assertNotIn("start", catalog.nodes)


class CatalogValidationTest(unittest.TestCase):
    def setUp(self) -> None:
        self._tmp = tempfile.TemporaryDirectory()
        self.root = Path(self._tmp.name)

    def tearDown(self) -> None:
        self._tmp.cleanup()

    def write_catalog(self, data: dict, path: Path | None = None) -> Path:
        catalog_path = path or (self.root / ".saber")
        catalog_path.parent.mkdir(parents=True, exist_ok=True)
        catalog_path.write_text(json.dumps(data), encoding="utf-8")
        return catalog_path

    def write_script(self, relative: str, source: str) -> Path:
        script_path = self.root / relative
        script_path.parent.mkdir(parents=True, exist_ok=True)
        script_path.write_text(source, encoding="utf-8")
        return script_path

    def test_relative_paths_and_multiple_functions_in_one_script(self) -> None:
        self.write_script(
            "pkg/ops.py",
            "def add(a, b):\n    return a + b\n\n"
            "def sub(a, b):\n    return a - b\n",
        )
        catalog_path = self.write_catalog(
            {
                "nodes": {
                    "add": node_metadata(script="pkg/ops.py"),
                    "sub": node_metadata(script="pkg/ops.py"),
                }
            }
        )

        catalog = load_catalog(catalog_path)

        self.assertEqual(set(catalog.nodes), {"add", "sub"})
        expected = (self.root / "pkg" / "ops.py").resolve()
        self.assertEqual(catalog.nodes["add"].script, expected)
        self.assertEqual(catalog.nodes["sub"].script, expected)

    def test_missing_script_is_reported(self) -> None:
        catalog_path = self.write_catalog(
            {"nodes": {"add": node_metadata(script="missing.py")}}
        )

        with self.assertRaisesRegex(CatalogError, "script file not found"):
            load_catalog(catalog_path)

    def test_missing_function_is_reported(self) -> None:
        self.write_script("lib.py", "def other():\n    pass\n")
        catalog_path = self.write_catalog({"nodes": {"add": node_metadata()}})

        with self.assertRaisesRegex(CatalogError, "no top-level function named 'add'"):
            load_catalog(catalog_path)

    def test_absolute_script_path_is_rejected(self) -> None:
        self.write_script("lib.py", "def add():\n    pass\n")
        catalog_path = self.write_catalog(
            {"nodes": {"add": node_metadata(script=str((self.root / "lib.py").resolve()))}}
        )

        with self.assertRaisesRegex(CatalogError, "must be a relative path"):
            load_catalog(catalog_path)

    def test_start_is_reserved(self) -> None:
        self.write_script("lib.py", "def start():\n    pass\n")
        catalog_path = self.write_catalog({"nodes": {"start": node_metadata()}})

        with self.assertRaisesRegex(CatalogError, "reserved for a built-in node"):
            load_catalog(catalog_path)

    def test_branch_is_reserved(self) -> None:
        self.write_script("lib.py", "def branch():\n    pass\n")
        catalog_path = self.write_catalog({"nodes": {"branch": node_metadata()}})

        with self.assertRaisesRegex(CatalogError, "reserved for a built-in node"):
            load_catalog(catalog_path)

    def test_duplicate_pin_names_are_rejected(self) -> None:
        self.write_script("lib.py", "def add(a, a):\n    pass\n")
        catalog_path = self.write_catalog(
            {
                "nodes": {
                    "add": node_metadata(
                        inputs=[
                            {"name": "a", "type": "int"},
                            {"name": "a", "type": "int"},
                        ]
                    )
                }
            }
        )

        with self.assertRaisesRegex(CatalogError, "duplicate pin name 'a'"):
            load_catalog(catalog_path)

    def test_unknown_field_is_rejected(self) -> None:
        self.write_script("lib.py", "def add():\n    pass\n")
        metadata = node_metadata()
        metadata["typo"] = True
        catalog_path = self.write_catalog({"nodes": {"add": metadata}})

        with self.assertRaisesRegex(CatalogError, "unknown field.*typo"):
            load_catalog(catalog_path)

    def test_discovery_finds_nested_catalogs(self) -> None:
        self.write_script("lib.py", "def add():\n    pass\n")
        self.write_catalog(
            {"nodes": {"add": node_metadata(script="../lib.py")}},
            self.root / "nested" / ".saber",
        )

        self.assertEqual(
            discover_catalogs(self.root),
            [(self.root / "nested" / ".saber").resolve()],
        )

    def test_error_pins_metadata_loads(self) -> None:
        self.write_script("lib.py", "def foo():\n    pass\n")
        catalog_path = self.write_catalog(
            {
                "nodes": {
                    "foo": node_metadata(
                        exec_in=1,
                        exec_out=1,
                        outputs=[{"name": "value", "type": "int"}],
                        error={"name": "error", "type": "string"},
                    )
                }
            }
        )
        catalog = load_catalog(catalog_path)
        self.assertEqual(
            catalog.nodes["foo"].error,
            PinSpec(name="error", type="string"),
        )

    def test_error_name_cannot_conflict_with_output_pin(self) -> None:
        self.write_script("lib.py", "def foo():\n    pass\n")
        catalog_path = self.write_catalog(
            {
                "nodes": {
                    "foo": node_metadata(
                        exec_in=1,
                        exec_out=1,
                        outputs=[{"name": "error", "type": "string"}],
                        error={"name": "error", "type": "string"},
                    )
                }
            }
        )
        with self.assertRaisesRegex(CatalogError, "conflicts with an output pin name"):
            load_catalog(catalog_path)

    def test_error_pins_require_a_normal_exec_pin(self) -> None:
        self.write_script("lib.py", "def foo():\n    pass\n")
        catalog_path = self.write_catalog(
            {
                "nodes": {
                    "foo": node_metadata(
                        exec_in=0,
                        exec_out=0,
                        error={"name": "error", "type": "string"},
                    )
                }
            }
        )
        with self.assertRaisesRegex(CatalogError, "requires at least one normal exec pin"):
            load_catalog(catalog_path)

    def test_error_block_must_be_a_valid_pin_spec(self) -> None:
        self.write_script("lib.py", "def foo():\n    pass\n")
        catalog_path = self.write_catalog(
            {
                "nodes": {
                    "foo": node_metadata(
                        exec_in=1,
                        exec_out=1,
                        error={"name": "error"},
                    )
                }
            }
        )
        with self.assertRaisesRegex(CatalogError, "missing required field.*type"):
            load_catalog(catalog_path)

    def test_duplicate_nodes_across_catalogs_are_rejected(self) -> None:
        self.write_script("shared.py", "def add():\n    pass\n")
        self.write_catalog(
            {"nodes": {"add": node_metadata(script="../shared.py")}},
            self.root / "one" / ".saber",
        )
        self.write_catalog(
            {"nodes": {"add": node_metadata(script="../shared.py")}},
            self.root / "two" / ".saber",
        )

        with self.assertRaisesRegex(CatalogError, "duplicate node 'add'"):
            load_workspace(self.root)


if __name__ == "__main__":
    unittest.main()
