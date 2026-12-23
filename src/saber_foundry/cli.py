"""Command-line entry point for Saber Foundry."""

from __future__ import annotations

import argparse
import sys
from collections.abc import Sequence
from pathlib import Path

from .bind import bind_graph
from .catalog import CatalogError
from .diagnostics import Diagnostic
from .extract import extract_graph
from .resolver import resolve_graph_dependencies
from .runtime import ExecutionError, run_graph
from .scene import SceneError, load_scene


def _format_diagnostic(diagnostic: Diagnostic) -> str:
    location = f" [{diagnostic.element_id}]" if diagnostic.element_id else ""
    return f"{diagnostic.severity}: {diagnostic.code}{location}: {diagnostic.message}"


def _print_diagnostics(diagnostics: Sequence[Diagnostic]) -> None:
    for diagnostic in diagnostics:
        print(_format_diagnostic(diagnostic), file=sys.stderr)


def _run(graph_path: Path, root: Path) -> int:
    try:
        scene = load_scene(graph_path)
    except SceneError as exc:
        print(f"error: {exc}", file=sys.stderr)
        return 1

    extraction = extract_graph(scene)
    if not extraction.ok or extraction.graph is None:
        _print_diagnostics(extraction.diagnostics)
        return 1
    _print_diagnostics(extraction.diagnostics)

    try:
        resolved = resolve_graph_dependencies(extraction.graph, root)
    except CatalogError as exc:
        print(f"error: {exc}", file=sys.stderr)
        return 1

    binding = bind_graph(
        extraction.graph,
        resolved.nodes,
        subgraphs=resolved.subgraphs,
    )
    if not binding.ok or binding.graph is None:
        _print_diagnostics(binding.diagnostics)
        return 1
    _print_diagnostics(binding.diagnostics)

    try:
        run_graph(binding.graph)
    except ExecutionError as exc:
        print(f"error: {exc}", file=sys.stderr)
        return 1
    return 0


def build_parser() -> argparse.ArgumentParser:
    parser = argparse.ArgumentParser(
        prog="saber",
        description="Saber Foundry: compile and run Excalidraw flowcharts.",
    )
    subparsers = parser.add_subparsers(dest="command", required=True)

    run_parser = subparsers.add_parser(
        "run",
        help="compile and execute a graph",
    )
    run_parser.add_argument(
        "graph",
        type=Path,
        help="path to the .excalidraw graph file",
    )
    run_parser.add_argument(
        "--root",
        type=Path,
        default=None,
        help="directory to search recursively for .saber catalogs "
        "(default: the graph file's directory)",
    )
    return parser


def main(argv: Sequence[str] | None = None) -> int:
    parser = build_parser()
    args = parser.parse_args(argv)
    if args.command == "run":
        root = args.root if args.root is not None else args.graph.parent
        return _run(args.graph, root)
    parser.error(f"unknown command: {args.command}")
    return 2
