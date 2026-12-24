from __future__ import annotations

import io
import json
import os
import tempfile
import unittest
from contextlib import redirect_stderr, redirect_stdout
from pathlib import Path

from saber_foundry.cli import main
from saber_foundry.fragments import consume_catalog_fragments, discover_fragments

from tests.graph_builder import BNode, BPin, build_excalidraw


def run_cli(args: list[str]) -> tuple[int, str, str]:
    stdout = io.StringIO()
    stderr = io.StringIO()
    with redirect_stdout(stdout), redirect_stderr(stderr):
        code = main(args)
    return code, stdout.getvalue(), stderr.getvalue()


def graph_document() -> dict:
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
        ("s-exec", "a-exi"),
        ("s-x", "a-x"),
        ("s-y", "a-y"),
        ("a-exo", "r-ex"),
        ("a-out", "r-out"),
    ]
    return build_excalidraw(nodes, wires)


def add_metadata(*, name: str = "add", script: str = "add.py") -> dict:
    return {
        "language": "python",
        "languageVersion": "3.14",
        "script": script,
        "exec": {"in": 1, "out": 1},
        "inputs": [
            {"name": "x", "type": "int"},
            {"name": "y", "type": "int"},
        ],
        "outputs": [{"name": "sum", "type": "int"}],
    }


class FragmentConsumptionTest(unittest.TestCase):
    def setUp(self) -> None:
        self._tmp = tempfile.TemporaryDirectory()
        self.root = Path(self._tmp.name)
        self._old_cache = os.environ.get("SABER_RUST_CACHE")
        os.environ["SABER_RUST_CACHE"] = str(self.root / "rust-cache")
        (self.root / "add.py").write_text(
            "def add(x, y):\n    return x + y\n\ndef existing():\n    return 1\n",
            encoding="utf-8",
        )
        (self.root / "g.excalidraw").write_text(
            json.dumps(graph_document()), encoding="utf-8"
        )
        (self.root / ".saber").write_text(
            json.dumps(
                {
                    "nodes": {
                        "existing": {
                            "language": "python",
                            "languageVersion": "3.14",
                            "script": "add.py",
                            "exec": {"in": 0, "out": 0},
                            "inputs": [],
                            "outputs": [{"name": "out", "type": "any"}],
                        }
                    }
                },
                indent=2,
            )
            + "\n",
            encoding="utf-8",
        )
        (self.root / "add.saber").write_text(
            json.dumps({"nodes": {"add": add_metadata()}}, indent=2) + "\n",
            encoding="utf-8",
        )

    def tearDown(self) -> None:
        if self._old_cache is None:
            os.environ.pop("SABER_RUST_CACHE", None)
        else:
            os.environ["SABER_RUST_CACHE"] = self._old_cache
        self._tmp.cleanup()

    def test_run_consumes_fragment_on_first_compile(self) -> None:
        code, stdout, stderr = run_cli(
            [
                "run",
                str(self.root / "g.excalidraw"),
                "--input",
                "x=20",
                "--input",
                "y=22",
                "--json",
            ]
        )
        self.assertEqual(code, 0, stderr + stdout)
        payload = json.loads(stdout)
        self.assertEqual(payload["outputs"], {"value": 42})
        self.assertFalse((self.root / "add.saber").exists())
        catalog = json.loads((self.root / ".saber").read_text(encoding="utf-8"))
        self.assertEqual(set(catalog["nodes"]), {"existing", "add"})
        self.assertEqual(catalog["nodes"]["add"]["script"], "add.py")

        # Second compile uses the merged catalog directly.
        code, stdout, _ = run_cli(
            ["run", str(self.root / "g.excalidraw"), "--input", "x=1", "--input", "y=2", "--json"]
        )
        self.assertEqual(code, 0)
        self.assertEqual(json.loads(stdout)["outputs"], {"value": 3})

    def test_test_command_consumes_fragment_and_runs_its_tests(self) -> None:
        (self.root / ".tests").write_text(
            json.dumps(
                {
                    "nodes": {
                        "add": [
                            {
                                "name": "adds",
                                "inputs": {"x": 2, "y": 3},
                                "outputs": {"sum": 5},
                            }
                        ]
                    }
                }
            ),
            encoding="utf-8",
        )
        code, stdout, stderr = run_cli(
            ["test", "--root", str(self.root), "--json"]
        )
        self.assertEqual(code, 0, stderr + stdout)
        report = json.loads(stdout)
        self.assertTrue(report["ok"], report)
        self.assertEqual([suite["node"] for suite in report["nodes"]], ["add"])
        self.assertFalse((self.root / "add.saber").exists())
        catalog = json.loads((self.root / ".saber").read_text(encoding="utf-8"))
        self.assertIn("add", catalog["nodes"])

    def test_fragment_creates_catalog_when_missing(self) -> None:
        (self.root / ".saber").unlink()
        code, stdout, stderr = run_cli(
            ["run", str(self.root / "g.excalidraw"), "--input", "x=2", "--input", "y=3", "--json"]
        )
        self.assertEqual(code, 0, stderr + stdout)
        self.assertEqual(json.loads(stdout)["outputs"], {"value": 5})
        self.assertFalse((self.root / "add.saber").exists())
        catalog = json.loads((self.root / ".saber").read_text(encoding="utf-8"))
        self.assertEqual(set(catalog["nodes"]), {"add"})

    def test_invalid_fragments_fail_without_modifying_anything(self) -> None:
        orig_catalog = (self.root / ".saber").read_text(encoding="utf-8")
        # Validated all-or-nothing: one valid fragment plus one invalid fragment.
        (self.root / "other.saber").write_text(
            json.dumps(
                {
                    "nodes": {
                        "other": {
                            **add_metadata(name="other"),
                            "inputs": [],
                        }
                    }
                }
            ),
            encoding="utf-8",
        )
        (self.root / "bad.saber").write_text("{not valid json", encoding="utf-8")
        code, stdout, _ = run_cli(
            ["run", str(self.root / "g.excalidraw"), "--input", "x=1", "--input", "y=2", "--json"]
        )
        self.assertEqual(code, 1)
        self.assertEqual(json.loads(stdout)["phase"], "compile")
        self.assertEqual((self.root / ".saber").read_text(encoding="utf-8"), orig_catalog)
        self.assertTrue((self.root / "add.saber").exists())
        self.assertTrue((self.root / "other.saber").exists())
        self.assertTrue((self.root / "bad.saber").exists())

    def test_conflicts_and_name_mismatches_are_reported(self) -> None:
        catalog_path = self.root / ".saber"
        catalog = json.loads(catalog_path.read_text(encoding="utf-8"))
        catalog["nodes"]["add"] = {
            **add_metadata(),
            "outputs": [{"name": "sum", "type": "float"}],
        }
        catalog_path.write_text(json.dumps(catalog, indent=2) + "\n", encoding="utf-8")
        with self.assertRaisesRegex(Exception, "already exists"):
            consume_catalog_fragments(self.root)
        self.assertTrue((self.root / "add.saber").exists())

        # Reset and try file name / node key mismatch.
        catalog_path.write_text(
            json.dumps({"nodes": {"existing": catalog["nodes"]["existing"]}}, indent=2) + "\n",
            encoding="utf-8",
        )
        (self.root / "wrong.saber").write_text(
            json.dumps({"nodes": {"add": add_metadata()}}), encoding="utf-8"
        )
        with self.assertRaisesRegex(Exception, "must match file name"):
            consume_catalog_fragments(self.root)
        self.assertTrue((self.root / "wrong.saber").exists())

        # Multiple nodes in one fragment are rejected.
        (self.root / "wrong.saber").unlink()
        (self.root / "add.saber").write_text(
            json.dumps(
                {"nodes": {"add": add_metadata(), "add2": {**add_metadata(), "script": "add.py"}}}
            ),
            encoding="utf-8",
        )
        with self.assertRaisesRegex(Exception, "exactly one node"):
            consume_catalog_fragments(self.root)

    def test_identical_already_merged_fragment_is_cleaned_up_idempotently(self) -> None:
        catalog_path = self.root / ".saber"
        catalog = json.loads(catalog_path.read_text(encoding="utf-8"))
        catalog["nodes"]["add"] = add_metadata()
        catalog_path.write_text(json.dumps(catalog, indent=2) + "\n", encoding="utf-8")
        consumed = consume_catalog_fragments(self.root)
        self.assertEqual([path.name for path in consumed], ["add.saber"])
        self.assertFalse((self.root / "add.saber").exists())

    def test_rust_fragment_is_consumed_and_runs(self) -> None:
        (self.root / "add.rs").write_text(
            "pub fn add(x: i64, y: i64) -> i64 { x + y }\n", encoding="utf-8"
        )
        (self.root / "add.saber").write_text(
            json.dumps(
                {
                    "nodes": {
                        "add": {
                            "language": "rust",
                            "languageVersion": "1.99",
                            "script": "add.rs",
                            "exec": {"in": 1, "out": 1},
                            "inputs": [
                                {"name": "x", "type": "int"},
                                {"name": "y", "type": "int"},
                            ],
                            "outputs": [{"name": "sum", "type": "int"}],
                        }
                    }
                }
            ),
            encoding="utf-8",
        )
        code, stdout, stderr = run_cli(
            ["run", str(self.root / "g.excalidraw"), "--input", "x=7", "--input", "y=8", "--json"]
        )
        self.assertEqual(code, 0, stderr + stdout)
        self.assertEqual(json.loads(stdout)["outputs"], {"value": 15})
        self.assertFalse((self.root / "add.saber").exists())
        catalog = json.loads((self.root / ".saber").read_text(encoding="utf-8"))
        self.assertEqual(catalog["nodes"]["add"]["language"], "rust")

    def test_discover_fragments_ignores_catalogs_and_skipped_dirs(self) -> None:
        (self.root / "sub").mkdir()
        (self.root / "sub" / "new.saber").write_text("{}", encoding="utf-8")
        (self.root / "__pycache__").mkdir()
        (self.root / "__pycache__" / "ignored.saber").write_text("{}", encoding="utf-8")
        found = discover_fragments(self.root)
        self.assertEqual(
            {path.name for path in found},
            {"add.saber", "new.saber"},
        )


if __name__ == "__main__":
    unittest.main()
