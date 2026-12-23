"""Worker process for running a single nodewise test suite in isolation."""

from __future__ import annotations

import argparse
import json
from pathlib import Path

from .node_tests import _json_safe, run_node_suite


def main(argv: list[str] | None = None) -> int:
    parser = argparse.ArgumentParser(prog="saber-test-worker")
    parser.add_argument("--root", type=Path, required=True)
    parser.add_argument("--catalog", type=Path, required=True)
    parser.add_argument("--tests", type=Path, required=True)
    parser.add_argument("--node", required=True)
    parser.add_argument("--result-file", type=Path, required=True)
    args = parser.parse_args(argv)

    report = run_node_suite(args.root, args.catalog, args.tests, args.node)
    args.result_file.write_text(
        json.dumps(_json_safe(report), indent=2) + "\n",
        encoding="utf-8",
    )
    return 0 if report.get("status") == "passed" else 1


if __name__ == "__main__":
    raise SystemExit(main())
