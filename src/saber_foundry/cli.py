"""Command-line entry point for Saber Foundry."""

from __future__ import annotations

import argparse
import io
import json
import sys
import traceback
from collections.abc import Sequence
from contextlib import redirect_stderr, redirect_stdout
from dataclasses import dataclass
from pathlib import Path
from typing import Any

from .bind import parse_literal_value
from .catalog import CatalogError, load_catalog_node
from .diagnostics import Diagnostic
from .graph_loader import GraphLoadError, load_bound_graph
from .node_tests import run_test_suites
from .execution import (
    ExecutionTraceEvent,
    NodeError,
    StatelessExecutionError,
    compile_script_node,
    preflight_bound_graph,
    run_stateless_graph,
)


def _format_diagnostic(diagnostic: Diagnostic) -> str:
    location = f" [{diagnostic.element_id}]" if diagnostic.element_id else ""
    return f"{diagnostic.severity}: {diagnostic.code}{location}: {diagnostic.message}"


def _print_diagnostics(diagnostics: Sequence[Diagnostic]) -> None:
    for diagnostic in diagnostics:
        print(_format_diagnostic(diagnostic), file=sys.stderr)


def _diagnostic_json(diagnostic: Diagnostic) -> dict[str, Any]:
    return {
        "severity": diagnostic.severity,
        "code": diagnostic.code,
        "message": diagnostic.message,
        "elementId": diagnostic.element_id,
    }


def _json_default(value: object) -> object:
    if isinstance(value, set):
        return sorted(value, key=repr)
    if isinstance(value, bytes):
        return value.decode("utf-8", errors="replace")
    return repr(value)


def _trace_event_json(event: ExecutionTraceEvent) -> dict[str, Any]:
    return {
        "sequence": event.sequence,
        "kind": event.kind,
        "elapsedMs": round(event.elapsed_ms, 3),
        "nodeId": event.node_id,
        "nodeName": event.node_name,
        "context": event.context,
        "durationMs": (
            round(event.duration_ms, 3)
            if event.duration_ms is not None
            else None
        ),
        "inputs": event.inputs,
        "outputs": event.outputs,
        "error": event.error,
        "details": event.details,
    }


def _record_json(record: Any) -> dict[str, Any]:
    return {
        "sequence": record.sequence,
        "nodeId": record.node_id,
        "nodeName": record.node_name,
        "context": record.context,
        "durationMs": round(record.duration_ms, 3),
        "inputs": record.inputs,
        "outputs": record.outputs,
        "error": record.error,
    }


def _outputs_object(result: Any) -> dict[str, Any]:
    return dict(zip(result.output_names, result.outputs))


@dataclass(frozen=True)
class _Failure:
    phase: str
    message: str
    diagnostics: tuple[Diagnostic, ...] = ()
    exit_code: int = 1
    node_id: str | None = None
    node_name: str | None = None
    traceback: str | None = None
    original_type: str | None = None
    records: tuple[Any, ...] = ()


def _compile(
    graph_path: Path,
    root: Path,
) -> tuple[Any | None, list[Diagnostic], _Failure | None]:
    try:
        loaded = load_bound_graph(graph_path, root)
    except GraphLoadError as exc:
        diagnostics = list(exc.diagnostics)
        errors = tuple(
            diagnostic
            for diagnostic in diagnostics
            if diagnostic.severity == "error"
        )
        return None, diagnostics, _Failure(
            exc.phase,
            exc.message,
            errors,
        )
    return loaded.graph, list(loaded.diagnostics), None


def _parse_inputs(raw_inputs: Sequence[str]) -> tuple[dict[str, object] | None, str | None]:
    values: dict[str, object] = {}
    for raw in raw_inputs:
        if "=" not in raw:
            return None, f"input must be NAME=VALUE: {raw!r}"
        name, raw_value = raw.split("=", 1)
        name = name.strip()
        if not name:
            return None, f"input name cannot be empty: {raw!r}"
        if name in values:
            return None, f"input '{name}' was supplied more than once"
        values[name] = parse_literal_value(raw_value)
    return values, None


def _ordered_inputs(
    graph: Any, supplied: dict[str, object]
) -> tuple[tuple[object, ...] | None, str | None]:
    try:
        start = graph.start_node
    except Exception as exc:  # BindError
        return None, str(exc)
    bindings = sorted(start.data_outputs, key=lambda binding: binding.ordinal)
    names = [binding.name for binding in bindings]
    unknown = sorted(name for name in supplied if name not in names)
    if unknown:
        return None, (
            f"unknown graph input(s): {', '.join(unknown)}"
            + (f" (declared: {', '.join(names)})" if names else " (graph declares no inputs)")
        )
    missing = [name for name in names if name not in supplied]
    if missing:
        return None, f"missing graph input(s): {', '.join(missing)}"
    return tuple(supplied[name] for name in names), None


def _emit_failure(failure: _Failure, output_json: bool, diagnostics: Sequence[Diagnostic]) -> None:
    if output_json:
        payload = {
            "ok": False,
            "exitCode": failure.exit_code,
            "phase": failure.phase,
            "message": failure.message,
            "outputs": None,
            "stdout": "",
            "stderr": "",
            "diagnostics": [_diagnostic_json(d) for d in diagnostics],
            "error": {
                "phase": failure.phase,
                "message": failure.message,
                "nodeId": failure.node_id,
                "nodeName": failure.node_name,
                "type": failure.original_type,
                "traceback": failure.traceback,
            },
            "records": [_record_json(record) for record in failure.records],
        }
        print(json.dumps(payload, indent=2, default=_json_default))
        return

    if failure.phase == "compile":
        if failure.diagnostics:
            _print_diagnostics(failure.diagnostics)
        else:
            print(f"error: {failure.message}", file=sys.stderr)
        return
    if failure.phase == "load":
        if failure.diagnostics:
            _print_diagnostics(failure.diagnostics)
        else:
            print(f"error: {failure.message}", file=sys.stderr)
        return
    print(f"error: {failure.message}", file=sys.stderr)
    if failure.traceback:
        sys.stderr.write(failure.traceback)
        if not failure.traceback.endswith("\n"):
            sys.stderr.write("\n")


def _run(
    graph_path: Path,
    root: Path,
    raw_inputs: Sequence[str],
    output_json: bool,
    max_steps: int | None = None,
    timeout_seconds: float | None = None,
    preflight: bool = False,
    trace_jsonl: bool = False,
) -> int:
    trace_stream = sys.stderr
    trace_callback = None
    if trace_jsonl:
        def trace_callback(event: ExecutionTraceEvent) -> None:
            trace_stream.write(
                json.dumps(
                    _trace_event_json(event), default=_json_default
                )
                + "\n"
            )
            trace_stream.flush()

    supplied, input_error = _parse_inputs(raw_inputs)
    if input_error is not None or supplied is None:
        failure = _Failure("input", input_error or "invalid inputs")
        _emit_failure(failure, output_json, ())
        return failure.exit_code

    bound, diagnostics, failure = _compile(graph_path, root)
    if failure is not None:
        _emit_failure(failure, output_json, diagnostics)
        return failure.exit_code

    assert bound is not None
    ordered, ordering_error = _ordered_inputs(bound, supplied)
    if ordering_error is not None or ordered is None:
        failure = _Failure("input", ordering_error or "invalid inputs")
        _emit_failure(failure, output_json, diagnostics)
        return failure.exit_code

    if preflight:
        preflight_result = preflight_bound_graph(bound)
        if not preflight_result.ok:
            first_error = preflight_result.errors[0]
            failure = _Failure(
                "compile",
                f"preflight compilation failed: {preflight_result.error_summary()}",
                exit_code=1,
                node_id=first_error.node_id,
                node_name=first_error.node_name,
                original_type=first_error.error_type,
            )
            _emit_failure(failure, output_json, diagnostics)
            return failure.exit_code

    warnings = [d for d in diagnostics if d.severity != "error"]
    captured_stdout = io.StringIO()
    captured_stderr = io.StringIO()

    def emit_runtime_failure(failure: _Failure) -> int:
        if output_json:
            payload = {
                "ok": False,
                "exitCode": failure.exit_code,
                "phase": failure.phase,
                "message": failure.message,
                "outputs": None,
                "stdout": captured_stdout.getvalue(),
                "stderr": captured_stderr.getvalue(),
                "diagnostics": [_diagnostic_json(d) for d in diagnostics],
                "error": {
                    "phase": failure.phase,
                    "message": failure.message,
                    "nodeId": failure.node_id,
                    "nodeName": failure.node_name,
                    "type": failure.original_type,
                    "traceback": failure.traceback,
                },
                "records": [_record_json(record) for record in failure.records],
            }
            print(json.dumps(payload, indent=2, default=_json_default))
        else:
            _emit_failure(failure, False, diagnostics)
        return failure.exit_code

    try:
        if output_json:
            with redirect_stdout(captured_stdout), redirect_stderr(captured_stderr):
                result = run_stateless_graph(
                    bound,
                    ordered,
                    max_steps=max_steps,
                    timeout_seconds=timeout_seconds,
                    trace=trace_callback,
                )
        else:
            _print_diagnostics(warnings)
            result = run_stateless_graph(
                bound,
                ordered,
                max_steps=max_steps,
                timeout_seconds=timeout_seconds,
                trace=trace_callback,
            )
    except StatelessExecutionError as exc:
        compile_phase = exc.original_type == "NodeCompileError"
        return emit_runtime_failure(
            _Failure(
                "compile" if compile_phase else "runtime",
                str(exc),
                exit_code=1 if compile_phase else 2,
                node_id=exc.node_id,
                node_name=exc.node_name,
                traceback=exc.traceback_text,
                original_type=exc.original_type,
                records=exc.records,
            )
        )
    except Exception as exc:  # defensive: unexpected runtime failure
        failure = _Failure(
            "runtime",
            f"{type(exc).__name__}: {exc}",
            exit_code=2,
            traceback=traceback.format_exc(),
            original_type=type(exc).__name__,
        )
        if output_json:
            payload = {
                "ok": False,
                "exitCode": failure.exit_code,
                "phase": "runtime",
                "message": failure.message,
                "outputs": None,
                "stdout": captured_stdout.getvalue(),
                "stderr": captured_stderr.getvalue(),
                "diagnostics": [_diagnostic_json(d) for d in diagnostics],
                "error": {
                    "phase": "runtime",
                    "message": failure.message,
                    "traceback": failure.traceback,
                },
                "records": [],
            }
            print(json.dumps(payload, indent=2, default=_json_default))
        else:
            _emit_failure(failure, False, diagnostics)
        return failure.exit_code

    outputs = _outputs_object(result)
    if output_json:
        payload = {
            "ok": True,
            "exitCode": 0,
            "outputs": outputs,
            "stdout": captured_stdout.getvalue(),
            "stderr": captured_stderr.getvalue(),
            "diagnostics": [_diagnostic_json(d) for d in diagnostics],
            "error": None,
            "records": [_record_json(record) for record in result.records],
        }
        print(json.dumps(payload, indent=2, default=_json_default))
    elif result.output_names:
        print(json.dumps(outputs, indent=2, default=_json_default))
    return 0


def _run_check(
    graph_path: Path,
    root: Path,
    output_json: bool,
) -> int:
    try:
        loaded = load_bound_graph(graph_path, root)
    except GraphLoadError as exc:
        diagnostics = list(exc.diagnostics)
        failure = _Failure(
            exc.phase,
            exc.message,
            tuple(d for d in diagnostics if d.severity == "error"),
        )
        if output_json:
            payload = {
                "ok": False,
                "exitCode": 1,
                "graph": str(graph_path),
                "compiled": 0,
                "failed": 0,
                "nodes": [],
                "diagnostics": [_diagnostic_json(d) for d in diagnostics],
                "error": {
                    "phase": failure.phase,
                    "message": failure.message,
                    "nodeId": None,
                    "nodeName": None,
                    "type": None,
                    "traceback": None,
                },
            }
            print(json.dumps(payload, indent=2, default=_json_default))
        else:
            _emit_failure(failure, False, diagnostics)
        return 1

    diagnostics = list(loaded.diagnostics)
    result = preflight_bound_graph(loaded.graph)
    if output_json:
        errors = result.errors
        payload = {
            "ok": result.ok,
            "exitCode": 0 if result.ok else 1,
            "graph": str(graph_path),
            "compiled": sum(
                1 for report in result.nodes if report.status == "ok"
            ),
            "failed": len(errors),
            "nodes": [report.to_dict() for report in result.nodes],
            "diagnostics": [_diagnostic_json(d) for d in diagnostics],
            "error": None
            if result.ok
            else {
                "phase": "compile",
                "message": result.error_summary(),
                "nodeId": errors[0].node_id,
                "nodeName": errors[0].node_name,
                "type": errors[0].error_type,
                "traceback": None,
            },
        }
        print(json.dumps(payload, indent=2, default=_json_default))
    else:
        _print_diagnostics([d for d in diagnostics if d.severity != "error"])
        for report in result.errors:
            print(
                f"error: node '{report.node_name}' ({report.node_id}) "
                f"[{report.language or '?'}]: {report.message}",
                file=sys.stderr,
            )
        if result.ok:
            print(
                f"Check passed: {graph_path} "
                f"({sum(1 for report in result.nodes if report.status == 'ok')} "
                "node(s) compiled)"
            )
        else:
            print(
                f"Check failed: {len(result.errors)} node(s) failed preflight.",
                file=sys.stderr,
            )
    return 0 if result.ok else 1


def _run_check_node(
    catalog_path: Path,
    node_name: str,
    output_json: bool,
) -> int:
    spec = None
    try:
        spec = load_catalog_node(catalog_path, node_name)
        artifact = compile_script_node(spec)
    except (CatalogError, NodeError) as exc:
        language = (
            spec.language
            if spec is not None
            else getattr(exc, "language", None)
        )
        message = str(exc)
        error_type = type(exc).__name__
        if output_json:
            payload = {
                "ok": False,
                "exitCode": 1,
                "catalog": str(catalog_path),
                "nodeName": node_name,
                "language": language,
                "status": "error",
                "artifactKind": None,
                "cacheKey": None,
                "message": message,
                "errorType": error_type,
            }
            print(json.dumps(payload, indent=2, default=_json_default))
        else:
            print(f"error: {message}", file=sys.stderr)
        return 1

    if output_json:
        payload = {
            "ok": True,
            "exitCode": 0,
            "catalog": str(catalog_path),
            "nodeName": node_name,
            "language": spec.language,
            "status": "ok",
            "artifactKind": artifact.artifact_kind,
            "cacheKey": artifact.cache_key,
            "message": None,
            "errorType": None,
        }
        print(json.dumps(payload, indent=2, default=_json_default))
    else:
        print(
            f"Node check passed: {node_name} ({spec.language}, "
            f"{artifact.artifact_kind})"
        )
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
    run_parser.add_argument(
        "--input",
        action="append",
        default=[],
        metavar="NAME=VALUE",
        help="graph input value; repeat for multiple inputs (Python literal syntax, raw text fallback)",
    )
    run_parser.add_argument(
        "--max-steps",
        type=int,
        default=None,
        help="maximum node/activation steps before failing with a step-limit error",
    )
    run_parser.add_argument(
        "--timeout",
        type=float,
        default=None,
        help="graph execution timeout in seconds (cooperative between nodes)",
    )
    run_parser.add_argument(
        "--preflight",
        action="store_true",
        help="compile all reachable nodes before executing the graph",
    )
    run_parser.add_argument(
        "--trace-jsonl",
        action="store_true",
        help="emit newline-delimited execution trace events to stderr while running",
    )
    run_parser.add_argument(
        "--json",
        action="store_true",
        help="emit a single machine-readable JSON result document on stdout",
    )

    check_parser = subparsers.add_parser(
        "check",
        help="load and preflight-compile all reachable graph nodes without running",
    )
    check_parser.add_argument(
        "graph",
        type=Path,
        help="path to the .excalidraw graph file",
    )
    check_parser.add_argument(
        "--root",
        type=Path,
        default=None,
        help="directory to search recursively for .saber catalogs "
        "(default: the graph file's directory)",
    )
    check_parser.add_argument(
        "--json",
        action="store_true",
        help="emit a single machine-readable JSON check report on stdout",
    )

    node_check_parser = subparsers.add_parser(
        "check-node",
        help="validate and preflight-compile one catalog node without running it",
    )
    node_check_parser.add_argument(
        "catalog",
        type=Path,
        help="path to the .saber catalog or fragment file",
    )
    node_check_parser.add_argument(
        "--node",
        required=True,
        help="node name declared in the catalog",
    )
    node_check_parser.add_argument(
        "--json",
        action="store_true",
        help="emit a machine-readable JSON check report on stdout",
    )

    test_parser = subparsers.add_parser(
        "test",
        help="run nodewise .tests suites",
    )
    test_parser.add_argument(
        "--root",
        type=Path,
        default=Path("."),
        help="project root to scan for .saber catalogs and .tests files (default: cwd)",
    )
    test_parser.add_argument(
        "--node",
        action="append",
        default=[],
        metavar="NAME",
        help="run only the named node's suite; repeat for multiple nodes",
    )
    test_parser.add_argument(
        "--timeout",
        type=float,
        default=30.0,
        help="per-suite timeout in seconds (default: 30)",
    )
    test_parser.add_argument(
        "--json",
        action="store_true",
        help="emit a machine-readable JSON test report on stdout",
    )
    return parser


def _run_tests(
    root: Path,
    nodes: Sequence[str],
    timeout: float,
    output_json: bool,
) -> int:
    if timeout <= 0:
        print("error: --timeout must be positive", file=sys.stderr)
        return 1
    report = run_test_suites(root, node_names=nodes, timeout_seconds=timeout)
    if output_json:
        print(json.dumps(report, indent=2, default=_json_default))
    else:
        for error in report["errors"]:
            print(f"error: {error}", file=sys.stderr)
        for suite in report["nodes"]:
            mark = "PASS" if suite["status"] == "passed" else "FAIL"
            print(f"{mark} {suite['node']} ({suite['durationMs']:.1f} ms)")
            if suite.get("message"):
                print(f"  {suite['message']}")
            for case in suite.get("cases", []):
                case_mark = "ok" if case["status"] == "passed" else "fail"
                print(f"  [{case_mark}] {case['name']}")
                if case.get("message"):
                    print(f"    {case['message']}")
        if not report["nodes"] and not report["errors"]:
            print("No node tests found.")
        print("Tests passed." if report["ok"] else "Tests failed.")
    return 0 if report["ok"] else 1


def main(argv: Sequence[str] | None = None) -> int:
    parser = build_parser()
    args = parser.parse_args(argv)
    if args.command == "run":
        root = args.root if args.root is not None else args.graph.parent
        return _run(
            args.graph,
            root,
            args.input,
            args.json,
            max_steps=args.max_steps,
            timeout_seconds=args.timeout,
            preflight=args.preflight,
            trace_jsonl=args.trace_jsonl,
        )
    if args.command == "check":
        root = args.root if args.root is not None else args.graph.parent
        return _run_check(args.graph, root, args.json)
    if args.command == "check-node":
        return _run_check_node(args.catalog, args.node, args.json)
    if args.command == "test":
        return _run_tests(args.root, args.node, args.timeout, args.json)
    parser.error(f"unknown command: {args.command}")
    return 2
