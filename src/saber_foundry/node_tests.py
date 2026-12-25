"""Discovery, validation, and execution of nodewise ``.tests`` suites."""

from __future__ import annotations

import importlib.util
import itertools
import json
import os
import subprocess
import sys
import tempfile
import time
from collections.abc import Mapping, Sequence
from dataclasses import dataclass
from pathlib import Path
from typing import Any

from .bind import GraphSignature, bind_graph
from .catalog import CatalogError, NodeSpec, load_catalog
from .extract import extract_graph
from .fragments import consume_catalog_fragments
from .resolver import resolve_graph_dependencies
from .runtime import ExecutionError, run_subgraph
from .signals import load_graph_signals, signals_path_for
from .rust_runtime import (
    RustCompileError,
    RustInvocationError,
    RustSetupError,
    invoke_rust_node,
)
from .types import PayloadError
from .scene import SceneError, load_scene

TESTS_FILE = ".tests"
SABER_FILE = ".saber"
_SKIP_DIRS = frozenset(
    {".git", ".obsidian", ".venv", "venv", "__pycache__", "node_modules"}
)
_CASE_KEYS = frozenset({"name", "inputs", "outputs", "raises", "error"})
_MODULE_COUNTER = itertools.count()


class TestsError(Exception):
    """Raised when a ``.tests`` file is malformed."""


@dataclass(frozen=True, slots=True)
class RaiseExpectation:
    type_name: str | None = None
    message_contains: str | None = None


@dataclass(frozen=True, slots=True)
class ErrorExpectation:
    message_contains: str | None = None


@dataclass(frozen=True, slots=True)
class TestCase:
    name: str
    inputs: dict[str, object]
    outputs: dict[str, object] | None = None
    raises: RaiseExpectation | None = None
    error: ErrorExpectation | None = None


@dataclass(frozen=True, slots=True)
class SuiteDescriptor:
    root: Path
    catalog_path: Path
    tests_path: Path
    node_name: str
    cases: tuple[TestCase, ...]


@dataclass(frozen=True, slots=True)
class DiscoveryResult:
    suites: tuple[SuiteDescriptor, ...]
    errors: tuple[str, ...]


def _error(path: Path, message: str) -> TestsError:
    return TestsError(f"{path}: {message}")


def _require_string(value: Any, path: Path, context: str) -> str:
    if not isinstance(value, str) or not value.strip():
        raise _error(path, f"{context} must be a non-empty string")
    return value


def _parse_raises(raw: Any, path: Path, context: str) -> RaiseExpectation:
    if isinstance(raw, str):
        return RaiseExpectation(type_name=_require_string(raw, path, context))
    if not isinstance(raw, dict):
        raise _error(path, f"{context} must be a string or object")
    unknown = set(raw) - {"type", "messageContains"}
    if unknown:
        raise _error(path, f"{context} has unknown field(s): {', '.join(sorted(unknown))}")
    type_name = raw.get("type")
    message = raw.get("messageContains")
    if type_name is None and message is None:
        raise _error(path, f"{context} must specify 'type' and/or 'messageContains'")
    if type_name is not None:
        type_name = _require_string(type_name, path, f"{context}.type")
    if message is not None:
        message = _require_string(message, path, f"{context}.messageContains")
    return RaiseExpectation(type_name=type_name, message_contains=message)


def _parse_error(raw: Any, path: Path, context: str) -> ErrorExpectation:
    if isinstance(raw, str):
        return ErrorExpectation(message_contains=_require_string(raw, path, context))
    if not isinstance(raw, dict):
        raise _error(path, f"{context} must be a string or object")
    unknown = set(raw) - {"messageContains"}
    if unknown:
        raise _error(path, f"{context} has unknown field(s): {', '.join(sorted(unknown))}")
    message = raw.get("messageContains")
    if message is not None:
        message = _require_string(message, path, f"{context}.messageContains")
    return ErrorExpectation(message_contains=message)


def _parse_mapping(raw: Any, path: Path, context: str) -> dict[str, object]:
    if not isinstance(raw, dict):
        raise _error(path, f"{context} must be an object")
    result: dict[str, object] = {}
    for key, value in raw.items():
        if not isinstance(key, str) or not key:
            raise _error(path, f"{context} keys must be non-empty strings")
        result[key] = value
    return result


def _parse_case(raw: Any, path: Path, context: str, index: int) -> TestCase:
    if not isinstance(raw, dict):
        raise _error(path, f"{context} must be an object")
    unknown = set(raw) - _CASE_KEYS
    if unknown:
        raise _error(path, f"{context} has unknown field(s): {', '.join(sorted(unknown))}")
    name_raw = raw.get("name")
    if name_raw is None:
        name = f"Case {index + 1}"
    else:
        name = _require_string(name_raw, path, f"{context}.name")
    if "inputs" not in raw:
        raise _error(path, f"{context}.inputs is required")
    inputs = _parse_mapping(raw["inputs"], path, f"{context}.inputs")
    kinds = [key for key in ("outputs", "raises", "error") if key in raw]
    if len(kinds) != 1:
        raise _error(
            path,
            f"{context} must have exactly one of 'outputs', 'raises', or 'error'",
        )
    outputs: dict[str, object] | None = None
    raises: RaiseExpectation | None = None
    error: ErrorExpectation | None = None
    if "outputs" in raw:
        outputs = _parse_mapping(raw["outputs"], path, f"{context}.outputs")
    elif "raises" in raw:
        raises = _parse_raises(raw["raises"], path, f"{context}.raises")
    else:
        error = _parse_error(raw["error"], path, f"{context}.error")
    return TestCase(name=name, inputs=inputs, outputs=outputs, raises=raises, error=error)


def load_tests_file(path: Path) -> dict[str, tuple[TestCase, ...]]:
    """Load a single ``.tests`` file keyed by node name."""
    path = Path(path)
    try:
        raw_text = path.read_text(encoding="utf-8")
    except OSError as exc:
        raise _error(path, f"cannot read tests: {exc.strerror or exc}") from exc
    try:
        data = json.loads(raw_text)
    except json.JSONDecodeError as exc:
        raise _error(
            path,
            f"invalid JSON at line {exc.lineno}, column {exc.colno}: {exc.msg}",
        ) from exc
    if not isinstance(data, dict):
        raise _error(path, "tests must be a JSON object")
    unknown = set(data) - {"nodes"}
    if unknown:
        raise _error(path, f"tests has unknown field(s): {', '.join(sorted(unknown))}")
    if "nodes" not in data or not isinstance(data["nodes"], dict):
        raise _error(path, "tests.nodes must be an object")
    result: dict[str, tuple[TestCase, ...]] = {}
    for node_name, raw_cases in data["nodes"].items():
        if not isinstance(node_name, str) or not node_name.strip():
            raise _error(path, "node names in tests.nodes must be non-empty strings")
        if not isinstance(raw_cases, list):
            raise _error(path, f"nodes.{node_name} must be an array of test cases")
        cases = tuple(
            _parse_case(raw_case, path, f"nodes.{node_name}[{index}]", index)
            for index, raw_case in enumerate(raw_cases)
        )
        seen_names: set[str] = set()
        for case in cases:
            if case.name in seen_names:
                raise _error(path, f"nodes.{node_name} has duplicate case name '{case.name}'")
            seen_names.add(case.name)
        result[node_name] = cases
    return result


def validate_case_pins(case: TestCase, spec: NodeSpec, path: Path, node_name: str) -> None:
    input_names = [pin.name for pin in spec.inputs]
    output_names = [pin.name for pin in spec.outputs]
    unknown_inputs = sorted(set(case.inputs) - set(input_names))
    if unknown_inputs:
        raise _error(
            path,
            f"nodes.{node_name} case '{case.name}' has unknown input(s): "
            f"{', '.join(unknown_inputs)}",
        )
    missing_inputs = [name for name in input_names if name not in case.inputs]
    if missing_inputs:
        raise _error(
            path,
            f"nodes.{node_name} case '{case.name}' is missing input(s): "
            f"{', '.join(missing_inputs)}",
        )
    if case.outputs is not None:
        unknown_outputs = sorted(set(case.outputs) - set(output_names))
        if unknown_outputs:
            raise _error(
                path,
                f"nodes.{node_name} case '{case.name}' has unknown output(s): "
                f"{', '.join(unknown_outputs)}",
            )
        missing_outputs = [name for name in output_names if name not in case.outputs]
        if missing_outputs:
            raise _error(
                path,
                f"nodes.{node_name} case '{case.name}' is missing output(s): "
                f"{', '.join(missing_outputs)}",
            )
    if case.error is not None and spec.error is None:
        raise _error(
            path,
            f"nodes.{node_name} case '{case.name}' expects an error-pin failure, "
            "but the node declares no error output",
        )


def discover_tests_files(root: Path) -> list[Path]:
    root = Path(root)
    if not root.is_dir():
        raise TestsError(f"{root}: tests search root is not a directory")
    found: list[Path] = []
    for dirpath, dirnames, filenames in os.walk(root):
        dirnames[:] = sorted(name for name in dirnames if name not in _SKIP_DIRS)
        if TESTS_FILE in filenames:
            found.append(Path(dirpath) / TESTS_FILE)
    return sorted(found)


def discover_suites(root: Path) -> DiscoveryResult:
    root = Path(root).resolve()
    try:
        consume_catalog_fragments(root)
    except CatalogError as exc:
        return DiscoveryResult(suites=(), errors=(str(exc),))
    suites: list[SuiteDescriptor] = []
    errors: list[str] = []
    for tests_path in discover_tests_files(root):
        catalog_path = tests_path.with_name(SABER_FILE)
        if not catalog_path.is_file():
            errors.append(f"{tests_path}: no sibling {SABER_FILE} catalog found")
            continue
        try:
            catalog = load_catalog(catalog_path)
        except CatalogError as exc:
            errors.append(str(exc))
            continue
        try:
            tests_by_node = load_tests_file(tests_path)
        except TestsError as exc:
            errors.append(str(exc))
            continue
        for node_name, cases in sorted(tests_by_node.items()):
            spec = catalog.nodes.get(node_name)
            if spec is None:
                errors.append(
                    f"{tests_path}: tests reference unknown node '{node_name}' "
                    f"(not defined in {catalog_path})"
                )
                continue
            try:
                for case in cases:
                    validate_case_pins(case, spec, tests_path, node_name)
            except TestsError as exc:
                errors.append(str(exc))
                continue
            if not cases:
                continue
            suites.append(
                SuiteDescriptor(
                    root=root,
                    catalog_path=catalog_path,
                    tests_path=tests_path,
                    node_name=node_name,
                    cases=cases,
                )
            )
    return DiscoveryResult(suites=tuple(suites), errors=tuple(errors))


class _SetupFailure(Exception):
    """Raised when loading the node implementation itself fails."""


class _InvocationFailure(Exception):
    """Raised when the node function or inner graph raises during a case."""

    def __init__(self, message: str, exception_type: str | None = None) -> None:
        super().__init__(message)
        self.exception_type = exception_type


def _load_script_module(spec: NodeSpec) -> Any:
    if spec.script is None:
        raise _SetupFailure(f"node '{spec.name}' has no script")
    script = spec.script
    if not script.is_file():
        raise _SetupFailure(f"script file not found: {script}")
    module_name = f"_saber_test_node_{next(_MODULE_COUNTER)}"
    module_spec = importlib.util.spec_from_file_location(module_name, script)
    if module_spec is None or module_spec.loader is None:
        raise _SetupFailure(f"cannot load script '{script}'")
    module = importlib.util.module_from_spec(module_spec)
    sys.modules[module_name] = module
    try:
        module_spec.loader.exec_module(module)
    except Exception as exc:
        sys.modules.pop(module_name, None)
        raise _SetupFailure(
            f"failed to load script '{script}': {type(exc).__name__}: {exc}"
        ) from exc
    function = getattr(module, spec.name, None)
    if not callable(function):
        raise _SetupFailure(f"script '{script}' has no callable '{spec.name}'")
    return function


def _normalize_script_outputs(spec: NodeSpec, result: object) -> tuple[object, ...]:
    expected = len(spec.outputs)
    if expected == 0:
        if result is not None:
            raise _InvocationFailure(
                f"node returned {result!r} but catalog declares no normal data outputs"
            )
        return ()
    if expected == 1:
        return (result,)
    if not isinstance(result, tuple):
        raise _InvocationFailure(
            f"node must return a tuple of {expected} values, got {type(result).__name__}"
        )
    if len(result) != expected:
        raise _InvocationFailure(
            f"node returned {len(result)} value(s) but catalog declares {expected} outputs"
        )
    return tuple(result)


def _build_inner_graph(spec: NodeSpec, root: Path):
    if spec.graph is None:
        raise _SetupFailure(f"graph node '{spec.name}' has no graph path")
    try:
        scene = load_scene(spec.graph)
    except SceneError as exc:
        raise _SetupFailure(f"graph node '{spec.name}': {exc}") from exc
    extraction = extract_graph(scene)
    if not extraction.ok or extraction.graph is None:
        details = "; ".join(
            f"{diagnostic.code}: {diagnostic.message}"
            for diagnostic in extraction.diagnostics
            if diagnostic.severity == "error"
        )
        raise _SetupFailure(f"graph node '{spec.name}': {details or 'extraction failed'}")
    signals, signal_diagnostics = load_graph_signals(spec.graph)
    signal_errors = [d for d in signal_diagnostics if d.severity == "error"]
    if signal_errors:
        details = "; ".join(f"{d.code}: {d.message}" for d in signal_errors)
        raise _SetupFailure(f"graph node '{spec.name}': {details}")
    signals_loaded = signals_path_for(spec.graph).is_file()
    try:
        resolved = resolve_graph_dependencies(
            extraction.graph,
            root,
            signals=signals,
            signals_loaded=signals_loaded,
            source_path=spec.graph,
        )
    except CatalogError as exc:
        raise _SetupFailure(f"graph node '{spec.name}': {exc}") from exc
    binding = bind_graph(
        extraction.graph,
        resolved.nodes,
        signature=GraphSignature(inputs=spec.inputs, outputs=spec.outputs),
        subgraphs=resolved.node_subgraphs or resolved.subgraphs,
        signals=signals,
        local_signals=tuple(signals.values()),
        signals_loaded=signals_loaded,
        source_path=spec.graph,
    )
    if not binding.ok or binding.graph is None:
        details = "; ".join(
            f"{diagnostic.code}: {diagnostic.message}"
            for diagnostic in binding.diagnostics
            if diagnostic.severity == "error"
        )
        raise _SetupFailure(f"graph node '{spec.name}': {details or 'binding failed'}")
    return binding.graph


def _invoke_node(spec: NodeSpec, root: Path, inputs: tuple[object, ...]) -> tuple[object, ...]:
    if spec.is_graph:
        try:
            inner = _build_inner_graph(spec, root)
            outputs = run_subgraph(inner, inputs)
        except ExecutionError as exc:
            raise _InvocationFailure(str(exc), "ExecutionError") from exc
        if len(outputs) != len(spec.outputs):
            raise _InvocationFailure(
                f"graph returned {len(outputs)} value(s) but catalog declares "
                f"{len(spec.outputs)} outputs"
            )
        return tuple(outputs)
    if spec.language == "rust":
        try:
            return invoke_rust_node(spec, inputs)
        except (RustCompileError, RustSetupError) as exc:
            raise _SetupFailure(str(exc)) from exc
        except RustInvocationError as exc:
            raise _InvocationFailure(
                f"{exc.exception_type}: {exc.message}",
                exc.exception_type,
            ) from exc
        except PayloadError as exc:
            raise _InvocationFailure(
                f"{exc.exception_type}: {exc}",
                exc.exception_type,
            ) from exc
    function = _load_script_module(spec)
    try:
        result = function(*inputs)
    except Exception as exc:
        raise _InvocationFailure(f"{type(exc).__name__}: {exc}", type(exc).__name__) from exc
    return _normalize_script_outputs(spec, result)


def _strict_equal(actual: object, expected: object) -> bool:
    if isinstance(actual, bool) != isinstance(expected, bool):
        return False
    if type(actual) is not type(expected):
        return False
    if isinstance(actual, dict):
        if set(actual) != set(expected):
            return False
        return all(_strict_equal(actual[key], expected[key]) for key in actual)
    if isinstance(actual, (list, tuple)):
        return len(actual) == len(expected) and all(
            _strict_equal(a, b) for a, b in zip(actual, expected)
        )
    if isinstance(actual, float) and actual != actual and expected != expected:
        return True
    return actual == expected


def _json_safe(value: object) -> object:
    if isinstance(value, (str, int, float, bool)) or value is None:
        return value
    if isinstance(value, dict):
        return {str(key): _json_safe(item) for key, item in value.items()}
    if isinstance(value, (list, tuple)):
        return [_json_safe(item) for item in value]
    if isinstance(value, set):
        return sorted((_json_safe(item) for item in value), key=repr)
    return repr(value)


def _run_case(root: Path, spec: NodeSpec, case: TestCase) -> dict[str, Any]:
    started = time.perf_counter()
    inputs = tuple(case.inputs[pin.name] for pin in spec.inputs)
    expected_outputs = case.outputs
    result: dict[str, Any] = {
        "name": case.name,
        "status": "failed",
        "expected": _json_safe(expected_outputs)
        if expected_outputs is not None
        else None,
        "actual": None,
        "message": None,
    }
    try:
        if expected_outputs is not None:
            outputs = _invoke_node(spec, root, inputs)
            actual = dict(zip((pin.name for pin in spec.outputs), outputs))
            result["actual"] = _json_safe(actual)
            if _strict_equal(actual, expected_outputs):
                result["status"] = "passed"
                result["message"] = None
            else:
                result["message"] = (
                    f"output mismatch: expected {expected_outputs!r}, got {actual!r}"
                )
        else:
            expectation = case.raises or RaiseExpectation()
            expected_error = case.error
            try:
                outputs = _invoke_node(spec, root, inputs)
            except _InvocationFailure as exc:
                actual_type = exc.exception_type
                message = str(exc)
                if case.raises is not None:
                    if expectation.type_name and actual_type != expectation.type_name:
                        result["message"] = (
                            f"expected {expectation.type_name}, got "
                            f"{actual_type or 'error'}: {message}"
                        )
                    elif (
                        expectation.message_contains
                        and expectation.message_contains not in message
                    ):
                        result["message"] = (
                            f"expected error message containing "
                            f"{expectation.message_contains!r}, got {message!r}"
                        )
                    else:
                        result["status"] = "passed"
                        result["actual"] = None
                        result["message"] = None
                else:
                    assert expected_error is not None
                    needle = expected_error.message_contains
                    if needle and needle not in message:
                        result["message"] = (
                            f"expected error-pin message containing {needle!r}, "
                            f"got {message!r}"
                        )
                    else:
                        result["status"] = "passed"
                        result["actual"] = None
                        result["message"] = None
            else:
                actual = dict(zip((pin.name for pin in spec.outputs), outputs))
                result["actual"] = _json_safe(actual)
                if case.raises is not None:
                    result["message"] = (
                        f"expected {expectation.type_name or 'an exception'}, "
                        f"got result {actual!r}"
                    )
                else:
                    result["message"] = (
                        f"expected error-pin failure, got result {actual!r}"
                    )
    except _SetupFailure as exc:
        result["message"] = str(exc)
        result["setupError"] = True
    except _InvocationFailure as exc:
        result["message"] = str(exc)
    finally:
        result["durationMs"] = round((time.perf_counter() - started) * 1000, 3)
    return result


def run_node_suite(
    root: Path,
    catalog_path: Path,
    tests_path: Path,
    node_name: str,
) -> dict[str, Any]:
    """Run one node's test suite in the current process and return its report."""
    started = time.perf_counter()
    report: dict[str, Any] = {
        "node": node_name,
        "catalog": str(catalog_path),
        "testsFile": str(tests_path),
        "status": "failed",
        "cases": [],
        "message": None,
        "durationMs": 0.0,
    }
    try:
        consume_catalog_fragments(root)
        catalog = load_catalog(catalog_path)
        spec = catalog.nodes.get(node_name)
        if spec is None:
            raise TestsError(
                f"{catalog_path}: node '{node_name}' is not defined in this catalog"
            )
        tests_by_node = load_tests_file(tests_path)
        cases = tests_by_node.get(node_name)
        if cases is None:
            raise TestsError(f"{tests_path}: no tests for node '{node_name}'")
        for case in cases:
            validate_case_pins(case, spec, tests_path, node_name)
        case_reports = []
        for case in cases:
            case_reports.append(_run_case(root, spec, case))
        report["cases"] = case_reports
        report["status"] = "passed" if all(
            case.get("status") == "passed" for case in case_reports
        ) else "failed"
    except (TestsError, CatalogError) as exc:
        report["message"] = str(exc)
    except Exception as exc:  # defensive: never leave the worker without a report
        report["message"] = f"{type(exc).__name__}: {exc}"
    report["durationMs"] = round((time.perf_counter() - started) * 1000, 3)
    return report


def _worker_environment() -> dict[str, str]:
    env = os.environ.copy()
    package_root = str(Path(__file__).resolve().parent.parent)
    existing = env.get("PYTHONPATH")
    env["PYTHONPATH"] = (
        package_root + (os.pathsep + existing if existing else "")
    )
    return env


def run_suite_isolated(
    descriptor: SuiteDescriptor, timeout_seconds: float
) -> dict[str, Any]:
    """Run one suite in a fresh worker process with a timeout."""
    with tempfile.TemporaryDirectory(prefix="saber-test-") as tmp:
        result_path = Path(tmp) / "result.json"
        command = [
            sys.executable,
            "-m",
            "saber_foundry.test_worker",
            "--root",
            str(descriptor.root),
            "--catalog",
            str(descriptor.catalog_path),
            "--tests",
            str(descriptor.tests_path),
            "--node",
            descriptor.node_name,
            "--result-file",
            str(result_path),
        ]
        started = time.perf_counter()
        try:
            completed = subprocess.run(
                command,
                capture_output=True,
                text=True,
                timeout=timeout_seconds,
                env=_worker_environment(),
            )
        except subprocess.TimeoutExpired as exc:
            stdout = exc.stdout.decode() if isinstance(exc.stdout, bytes) else (exc.stdout or "")
            stderr = exc.stderr.decode() if isinstance(exc.stderr, bytes) else (exc.stderr or "")
            return {
                "node": descriptor.node_name,
                "catalog": str(descriptor.catalog_path),
                "testsFile": str(descriptor.tests_path),
                "status": "failed",
                "cases": [],
                "message": f"test suite timed out after {timeout_seconds:g}s",
                "durationMs": round((time.perf_counter() - started) * 1000, 3),
                "stdout": stdout,
                "stderr": stderr,
            }
        except OSError as exc:
            return {
                "node": descriptor.node_name,
                "catalog": str(descriptor.catalog_path),
                "testsFile": str(descriptor.tests_path),
                "status": "failed",
                "cases": [],
                "message": f"failed to start test worker: {exc}",
                "durationMs": round((time.perf_counter() - started) * 1000, 3),
                "stdout": "",
                "stderr": "",
            }
        if result_path.is_file():
            try:
                report = json.loads(result_path.read_text(encoding="utf-8"))
            except (OSError, json.JSONDecodeError) as exc:
                report = None
                parse_error = str(exc)
            if isinstance(report, dict):
                report.setdefault("stdout", completed.stdout)
                report.setdefault("stderr", completed.stderr)
                return report
            message = f"invalid test worker result: {parse_error}"
        else:
            message = (
                f"test worker exited with code {completed.returncode} without a result"
            )
        return {
            "node": descriptor.node_name,
            "catalog": str(descriptor.catalog_path),
            "testsFile": str(descriptor.tests_path),
            "status": "failed",
            "cases": [],
            "message": message,
            "durationMs": round((time.perf_counter() - started) * 1000, 3),
            "stdout": completed.stdout,
            "stderr": completed.stderr,
        }


def run_test_suites(
    root: Path,
    *,
    node_names: Sequence[str] | None = None,
    timeout_seconds: float = 30.0,
) -> dict[str, Any]:
    root = Path(root).resolve()
    try:
        discovered = discover_suites(root)
    except TestsError as exc:
        return {"ok": False, "root": str(root), "nodes": [], "errors": [str(exc)]}
    errors = list(discovered.errors)
    suites = list(discovered.suites)
    if node_names:
        requested = set(node_names)
        selected = [suite for suite in suites if suite.node_name in requested]
        found = {suite.node_name for suite in selected}
        for name in sorted(requested - found):
            if not any(name in error for error in errors):
                errors.append(f"no tests found for node '{name}'")
        suites = selected
    results = [
        run_suite_isolated(descriptor, timeout_seconds) for descriptor in suites
    ]
    ok = not errors and all(result.get("status") == "passed" for result in results)
    return {
        "ok": ok,
        "root": str(root),
        "nodes": results,
        "errors": errors,
    }
