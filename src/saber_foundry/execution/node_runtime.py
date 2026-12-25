"""Standalone node compilation and invocation for the stateless paradigm.

A script node invocation always crosses a canonical protobuf payload boundary,
including when producer and consumer are written in the same language.  Python
node code is executed in a fresh module namespace on every call; compiled code
objects are cached by source hash, while runtime state is never reused.
"""

from __future__ import annotations

import builtins as _builtins
import hashlib
import itertools
import sys
import threading
import traceback
import types as python_types
from pathlib import Path
from typing import Any

from ..catalog import NodeKind, NodeSpec
from ..rust_runtime import (
    RustCompileError,
    RustInvocationError,
    RustSetupError,
    invoke_rust_node,
)
from ..types import (
    NodePayloadSchema,
    PayloadError,
    TypeParseError,
    build_node_schema,
)

_MODULE_COUNTER = itertools.count()
_PYTHON_CODE_CACHE: dict[tuple[str, str], python_types.CodeType] = {}
_PYTHON_CODE_LOCK = threading.Lock()
_SCHEMA_CACHE: dict[tuple[Any, ...], NodePayloadSchema] = {}


class NodeError(Exception):
    """Base class for structured node invocation failures."""

    def __init__(
        self,
        message: str,
        *,
        node_name: str | None = None,
        language: str | None = None,
    ) -> None:
        super().__init__(message)
        self.message = message
        self.node_name = node_name
        self.language = language


class NodeCompileError(NodeError):
    """The node source could not be compiled."""


class NodeSetupError(NodeError):
    """The node could not be loaded, prepared, or wired to its runtime."""


class NodePayloadError(NodeError):
    """A value failed canonical input/output payload conversion."""

    def __init__(
        self,
        message: str,
        *,
        exception_type: str = "TypeError",
        node_name: str | None = None,
        language: str | None = None,
    ) -> None:
        super().__init__(message, node_name=node_name, language=language)
        self.exception_type = exception_type


class NodeInvocationError(NodeError):
    """User node code raised or returned an invalid execution result."""

    def __init__(
        self,
        exception_type: str,
        message: str,
        *,
        traceback_text: str = "",
        node_name: str | None = None,
        language: str | None = None,
    ) -> None:
        super().__init__(
            f"{exception_type}: {message}",
            node_name=node_name,
            language=language,
        )
        self.exception_type = exception_type
        self.original_message = message
        self.traceback_text = traceback_text or message


def payload_schema_for(spec: NodeSpec) -> NodePayloadSchema:
    """Return the cached canonical protobuf payload schema for a node contract."""
    key = (
        tuple((pin.name, pin.type) for pin in spec.inputs),
        tuple((pin.name, pin.type) for pin in spec.outputs),
    )
    cached = _SCHEMA_CACHE.get(key)
    if cached is not None:
        return cached
    try:
        schema = build_node_schema(key[0], key[1])
    except TypeParseError as exc:
        raise NodeSetupError(
            f"node '{spec.name}' has an unsupported pin type: {exc}",
            node_name=spec.name,
            language=spec.language,
        ) from exc
    _SCHEMA_CACHE[key] = schema
    return schema


def _compile_python_source(
    spec: NodeSpec, script: Path, source: str
) -> python_types.CodeType:
    digest = hashlib.sha256(source.encode("utf-8")).hexdigest()
    key = (str(script.resolve()), digest)
    with _PYTHON_CODE_LOCK:
        cached = _PYTHON_CODE_CACHE.get(key)
    if cached is not None:
        return cached
    try:
        code = compile(source, str(script), "exec", dont_inherit=True)
    except SyntaxError as exc:
        raise NodeCompileError(
            f"node '{spec.name}' failed to compile Python script '{script}': "
            f"{type(exc).__name__}: {exc}",
            node_name=spec.name,
            language=spec.language,
        ) from exc
    except Exception as exc:
        raise NodeCompileError(
            f"node '{spec.name}' failed to compile Python script '{script}': "
            f"{type(exc).__name__}: {exc}",
            node_name=spec.name,
            language=spec.language,
        ) from exc
    with _PYTHON_CODE_LOCK:
        _PYTHON_CODE_CACHE[key] = code
    return code


def compile_python_node(spec: NodeSpec) -> python_types.CodeType:
    """Syntax-compile a Python node script and its declared Python helpers.

    No module top-level code is executed and no imports are performed.
    """
    if spec.script is None:
        raise NodeSetupError(
            f"node '{spec.name}' has no script",
            node_name=spec.name,
            language=spec.language,
        )
    script = Path(spec.script)
    if not script.is_file():
        raise NodeSetupError(
            f"node '{spec.name}': script file not found: {script}",
            node_name=spec.name,
            language=spec.language,
        )
    try:
        source = script.read_text(encoding="utf-8")
    except OSError as exc:
        raise NodeSetupError(
            f"node '{spec.name}': cannot read script '{script}': {exc}",
            node_name=spec.name,
            language=spec.language,
        ) from exc
    code = _compile_python_source(spec, script, source)
    for helper in spec.files:
        helper_path = Path(helper)
        if helper_path.suffix == ".py":
            _compile_python_file(helper_path)
    return code


def _is_python_module_name(name: str) -> bool:
    return bool(name) and all(part.isidentifier() for part in name.split("."))


def _python_helper_map(spec: NodeSpec) -> tuple[dict[str, tuple[Path, bool]], dict[str, tuple[Path, object]]]:
    """Map importable helper module names to declared files.

    Returns ``(file_map, namespace_cache)``-style metadata; files are resolved
    from the node script directory first and then the catalog directory.
    """
    files = tuple(spec.files)
    if not files:
        return {}
    roots: list[Path] = []
    if spec.script is not None:
        roots.append(spec.script.resolve().parent)
    if spec.catalog_dir is not None:
        catalog_root = Path(spec.catalog_dir).resolve()
        if catalog_root not in roots:
            roots.append(catalog_root)
    mapping: dict[str, tuple[Path, bool]] = {}
    for file_path in files:
        resolved = Path(file_path).resolve()
        for root in roots:
            try:
                relative = resolved.relative_to(root)
            except ValueError:
                continue
            parts = relative.parts
            if not parts or parts[-1].endswith((".pyc", ".pyo")):
                continue
            if parts[-1] == "__init__.py":
                if len(parts) < 2:
                    continue
                module = ".".join(parts[:-1])
                is_package = True
            elif parts[-1].endswith(".py"):
                module = ".".join(parts[:-1] + (parts[-1][:-3],))
                is_package = False
            else:
                continue
            if not _is_python_module_name(module):
                continue
            mapping.setdefault(module, (resolved, is_package))
    return mapping


def _compile_python_file(path: Path) -> python_types.CodeType:
    try:
        source = path.read_text(encoding="utf-8")
    except OSError as exc:
        raise NodeSetupError(
            f"cannot read Python helper file '{path}': {exc}"
        ) from exc
    digest = hashlib.sha256(source.encode("utf-8")).hexdigest()
    key = (str(path.resolve()), digest)
    with _PYTHON_CODE_LOCK:
        cached = _PYTHON_CODE_CACHE.get(key)
    if cached is not None:
        return cached
    try:
        code = compile(source, str(path), "exec", dont_inherit=True)
    except Exception as exc:
        raise NodeSetupError(
            f"failed to compile Python helper file '{path}': "
            f"{type(exc).__name__}: {exc}"
        ) from exc
    with _PYTHON_CODE_LOCK:
        _PYTHON_CODE_CACHE[key] = code
    return code


def _make_python_node_builtins(
    spec: NodeSpec,
) -> tuple[dict[str, Any], dict[str, Any]]:
    """Build fresh builtins with a thread-local node-local helper importer.

    Standard library and installed third-party imports delegate to the normal
    interpreter import machinery; declared helper files are compiled and loaded
    into a fresh per-invocation module cache, never into ``sys.modules``.
    """
    helper_map = _python_helper_map(spec)
    helper_cache: dict[str, python_types.ModuleType] = {}
    real_import = _builtins.__import__

    def is_helper_prefix(name: str) -> bool:
        prefix = name + "."
        return name in helper_map or any(
            candidate.startswith(prefix) for candidate in helper_map
        )

    def is_namespace_prefix(name: str) -> bool:
        prefix = name + "."
        return name not in helper_map and any(
            candidate.startswith(prefix) for candidate in helper_map
        )

    def load_helper(name: str) -> python_types.ModuleType:
        cached = helper_cache.get(name)
        if cached is not None:
            return cached
        if is_namespace_prefix(name):
            module = python_types.ModuleType(name)
            module.__package__ = name
            module.__path__ = []
            module.__file__ = None
            module.__dict__["__builtins__"] = custom_builtins
            helper_cache[name] = module
            if "." in name:
                parent_name, attr = name.rsplit(".", 1)
                if is_helper_prefix(parent_name):
                    parent = load_helper(parent_name)
                    setattr(parent, attr, module)
            return module
        entry = helper_map.get(name)
        if entry is None:
            raise ModuleNotFoundError(
                f"No declared Python helper module named '{name}'",
                name=name,
            )
        path, is_package = entry
        module = python_types.ModuleType(name)
        module.__file__ = str(path)
        module.__package__ = name if is_package else name.rpartition(".")[0]
        module.__loader__ = None
        module.__spec__ = None
        if is_package:
            module.__path__ = [str(path.parent)]
        module.__dict__["__builtins__"] = custom_builtins
        helper_cache[name] = module
        try:
            if "." in name:
                parent_name, attr = name.rsplit(".", 1)
                if is_helper_prefix(parent_name):
                    parent = load_helper(parent_name)
                    setattr(parent, attr, module)
            code = _compile_python_file(path)
            exec(code, module.__dict__)
        except Exception:
            helper_cache.pop(name, None)
            raise
        return module

    def custom_import(
        name: str,
        globals: dict[str, Any] | None = None,
        locals: dict[str, Any] | None = None,
        fromlist: tuple[str, ...] | list[str] = (),
        level: int = 0,
    ) -> Any:
        if level:
            package = ""
            if isinstance(globals, dict):
                package = globals.get("__package__") or ""
                if not package:
                    module_name = globals.get("__name__") or ""
                    package = module_name.rpartition(".")[0]
            parts = package.split(".") if package else []
            drop = level - 1
            if drop > 0:
                parts = parts[:-drop] if drop <= len(parts) else []
            resolved = ".".join([part for part in parts if part] + ([name] if name else []))
            if resolved and is_helper_prefix(resolved):
                name = resolved
            elif not resolved and fromlist and all(
                is_helper_prefix(item) for item in fromlist
            ):
                # `from . import helper`
                result_module = load_helper(parts[-1]) if parts else None
                if result_module is None:
                    raise ModuleNotFoundError(name)
                for item in fromlist:
                    sub = load_helper(f"{parts[-1]}.{item}" if parts else item)
                    setattr(result_module, item, sub)
                return result_module
            else:
                return real_import(name, globals, locals, fromlist, level)

        if not is_helper_prefix(name):
            return real_import(name, globals, locals, fromlist, level)

        module = load_helper(name)
        top_name = name.split(".", 1)[0]
        result = load_helper(top_name)
        if fromlist:
            for item in fromlist:
                if item == "*":
                    continue
                subname = f"{name}.{item}"
                if is_helper_prefix(subname):
                    sub = load_helper(subname)
                    setattr(module, item, sub)
        return module if fromlist else result

    custom_builtins = dict(vars(_builtins))
    custom_builtins["__import__"] = custom_import
    return custom_builtins, helper_cache


def _load_fresh_python_function(
    spec: NodeSpec,
    script: Path,
    code: python_types.CodeType,
    custom_builtins: dict[str, Any] | None = None,
) -> tuple[python_types.ModuleType, Any]:
    module_name = f"_saber_stateless_node_{next(_MODULE_COUNTER)}"
    module = python_types.ModuleType(module_name)
    module.__file__ = str(script)
    module.__package__ = ""
    module.__loader__ = None
    module.__spec__ = None
    if custom_builtins is not None:
        module.__dict__["__builtins__"] = custom_builtins
    sys.modules[module_name] = module
    try:
        exec(code, module.__dict__)
    except Exception as exc:
        sys.modules.pop(module_name, None)
        raise NodeSetupError(
            f"node '{spec.name}' failed to load Python script '{script}': "
            f"{type(exc).__name__}: {exc}",
            node_name=spec.name,
            language=spec.language,
        ) from exc
    function = getattr(module, spec.name, None)
    if not callable(function):
        sys.modules.pop(module_name, None)
        raise NodeSetupError(
            f"node '{spec.name}': script '{script}' has no callable '{spec.name}'",
            node_name=spec.name,
            language=spec.language,
        )
    return module, function


def _normalize_script_outputs(spec: NodeSpec, result: object) -> tuple[object, ...]:
    expected = len(spec.outputs)
    if expected == 0:
        if result is not None:
            raise NodeInvocationError(
                "ReturnValueError",
                f"node returned {result!r} but catalog declares no normal data outputs",
                node_name=spec.name,
                language=spec.language,
            )
        return ()
    if expected == 1:
        return (result,)
    if not isinstance(result, tuple):
        raise NodeInvocationError(
            "ReturnValueError",
            f"node must return a tuple of {expected} values, got "
            f"{type(result).__name__}",
            node_name=spec.name,
            language=spec.language,
        )
    if len(result) != expected:
        raise NodeInvocationError(
            "ReturnValueError",
            f"node returned {len(result)} value(s) but catalog declares "
            f"{expected} outputs",
            node_name=spec.name,
            language=spec.language,
        )
    return tuple(result)


def _payload_error(
    exc: PayloadError, spec: NodeSpec
) -> NodePayloadError:
    return NodePayloadError(
        str(exc),
        exception_type=exc.exception_type,
        node_name=spec.name,
        language=spec.language,
    )


def _invoke_python_node(
    spec: NodeSpec, schema: NodePayloadSchema, encoded_inputs: bytes
) -> tuple[object, ...]:
    assert spec.script is not None
    script = spec.script
    if not script.is_file():
        raise NodeSetupError(
            f"node '{spec.name}': script file not found: {script}",
            node_name=spec.name,
            language=spec.language,
        )
    try:
        source = script.read_text(encoding="utf-8")
    except OSError as exc:
        raise NodeSetupError(
            f"node '{spec.name}': cannot read script '{script}': {exc}",
            node_name=spec.name,
            language=spec.language,
        ) from exc
    code = _compile_python_source(spec, script, source)
    custom_builtins, _helper_cache = _make_python_node_builtins(spec)
    module, function = _load_fresh_python_function(
        spec, script, code, custom_builtins
    )
    module_name = module.__name__
    try:
        try:
            inputs = schema.decode_inputs(encoded_inputs)
        except PayloadError as exc:
            raise _payload_error(exc, spec) from exc
        try:
            result = function(*inputs)
        except Exception as exc:
            traceback_text = traceback.format_exc()
            raise NodeInvocationError(
                type(exc).__name__,
                str(exc),
                traceback_text=traceback_text,
                node_name=spec.name,
                language=spec.language,
            ) from exc
        outputs = _normalize_script_outputs(spec, result)
        try:
            encoded_outputs = schema.encode_outputs(outputs)
        except PayloadError as exc:
            raise _payload_error(exc, spec) from exc
        try:
            return schema.decode_outputs(encoded_outputs)
        except PayloadError as exc:
            raise _payload_error(exc, spec) from exc
    finally:
        sys.modules.pop(module_name, None)


def _invoke_rust_node_wrapped(
    spec: NodeSpec, inputs: tuple[object, ...]
) -> tuple[object, ...]:
    try:
        return invoke_rust_node(spec, inputs)
    except RustCompileError as exc:
        raise NodeCompileError(
            str(exc), node_name=spec.name, language=spec.language
        ) from exc
    except RustSetupError as exc:
        raise NodeSetupError(
            str(exc), node_name=spec.name, language=spec.language
        ) from exc
    except RustInvocationError as exc:
        raise NodeInvocationError(
            exc.exception_type,
            exc.message,
            traceback_text=exc.stack,
            node_name=spec.name,
            language=spec.language,
        ) from exc
    except PayloadError as exc:
        raise _payload_error(exc, spec) from exc


def invoke_script_node(
    spec: NodeSpec, inputs: tuple[object, ...]
) -> tuple[object, ...]:
    """Compile/invoke one script node through a canonical protobuf boundary.

    Returns the declared normal output values.  Errors are raised as structured
    ``NodeError`` subclasses.  Each call starts with fresh user-code state.
    """
    if spec.is_graph or spec.kind is not NodeKind.SCRIPT:
        raise NodeSetupError(
            f"node '{spec.name}' is a graph node and cannot be invoked as a script node",
            node_name=spec.name,
            language=spec.language,
        )
    if spec.script is None:
        raise NodeSetupError(
            f"node '{spec.name}' has no script",
            node_name=spec.name,
            language=spec.language,
        )
    if spec.language == "rust":
        return _invoke_rust_node_wrapped(spec, inputs)
    if spec.language != "python":
        raise NodeSetupError(
            f"node '{spec.name}' uses unsupported language '{spec.language}'",
            node_name=spec.name,
            language=spec.language,
        )
    schema = payload_schema_for(spec)
    try:
        encoded_inputs = schema.encode_inputs(inputs)
    except PayloadError as exc:
        raise _payload_error(exc, spec) from exc
    return _invoke_python_node(spec, schema, encoded_inputs)
