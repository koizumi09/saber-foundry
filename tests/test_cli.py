from __future__ import annotations

import io
import json
import tempfile
import unittest
from contextlib import redirect_stderr, redirect_stdout
from pathlib import Path

from saber_foundry.cli import main

REPO_ROOT = Path(__file__).resolve().parent.parent
EXAMPLES = REPO_ROOT / "tests" / "fixtures" / "project"
REFERENCE = EXAMPLES / "reference.excalidraw"
BRANCH = EXAMPLES / "branch.excalidraw"


class CliTest(unittest.TestCase):
    def run_cli(self, args: list[str]) -> tuple[int, str, str]:
        stdout = io.StringIO()
        stderr = io.StringIO()
        with redirect_stdout(stdout), redirect_stderr(stderr):
            code = main(args)
        return code, stdout.getvalue(), stderr.getvalue()

    def test_reference_graph_prints_42(self) -> None:
        code, stdout, stderr = self.run_cli(["run", str(REFERENCE)])
        self.assertEqual(code, 0)
        self.assertEqual(stdout, "42\n")
        self.assertEqual(stderr, "")

    def test_branch_graph_true_path_prints_42(self) -> None:
        code, stdout, stderr = self.run_cli(["run", str(BRANCH)])
        self.assertEqual(code, 0)
        self.assertEqual(stdout, "42\n")
        self.assertEqual(stderr, "")

    def test_branch_graph_false_path_prints_41(self) -> None:
        raw = json.loads(BRANCH.read_text(encoding="utf-8"))
        title = next(
            element
            for element in raw["elements"]
            if element.get("id") == "text-is-positive"
        )
        title["text"] = "is_negative"
        title["originalText"] = "is_negative"
        with tempfile.TemporaryDirectory() as tmp:
            path = Path(tmp) / "branch-false.excalidraw"
            path.write_text(json.dumps(raw), encoding="utf-8")
            code, stdout, stderr = self.run_cli(
                ["run", str(path), "--root", str(EXAMPLES)]
            )
        self.assertEqual(code, 0)
        self.assertEqual(stdout, "41\n")
        self.assertEqual(stderr, "")

    def test_dangling_wire_warns_but_graph_still_runs(self) -> None:
        raw = json.loads(REFERENCE.read_text(encoding="utf-8"))
        raw["elements"].append(
            {
                "id": "stray-dangling-wire",
                "type": "arrow",
                "x": 2000,
                "y": 2000,
                "angle": 0,
                "points": [[0, 0], [40, 0]],
                "startBinding": {
                    "elementId": "pin-start-exec-out",
                    "focus": 0,
                    "gap": 0,
                },
                "endBinding": None,
                "startArrowhead": None,
                "endArrowhead": "arrow",
            }
        )
        with tempfile.TemporaryDirectory() as tmp:
            path = Path(tmp) / "dangling.excalidraw"
            path.write_text(json.dumps(raw), encoding="utf-8")
            code, stdout, stderr = self.run_cli(
                ["run", str(path), "--root", str(EXAMPLES)]
            )
        self.assertEqual(code, 0)
        self.assertEqual(stdout, "42\n")
        self.assertIn("warning: dangling-wire [stray-dangling-wire]", stderr)

    def test_missing_graph_file_reports_error(self) -> None:
        with tempfile.TemporaryDirectory() as tmp:
            path = Path(tmp) / "missing.excalidraw"
            code, stdout, stderr = self.run_cli(["run", str(path)])
        self.assertEqual(code, 1)
        self.assertEqual(stdout, "")
        self.assertIn("error:", stderr)

    def test_invalid_graph_prints_diagnostics(self) -> None:
        with tempfile.TemporaryDirectory() as tmp:
            path = Path(tmp) / "bad.excalidraw"
            path.write_text(
                json.dumps(
                    {
                        "type": "excalidraw",
                        "elements": [
                            {
                                "id": "node",
                                "type": "rectangle",
                                "x": 0,
                                "y": 0,
                                "width": 100,
                                "height": 100,
                                "angle": 0,
                            }
                        ],
                    }
                ),
                encoding="utf-8",
            )
            code, stdout, stderr = self.run_cli(["run", str(path)])
        self.assertEqual(code, 1)
        self.assertEqual(stdout, "")
        self.assertIn("node-title-missing", stderr)
        self.assertIn("node-missing-direction", stderr)


if __name__ == "__main__":
    unittest.main()
