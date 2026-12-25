#!/usr/bin/env python3
"""Standalone stateless Python worker for Saber Foundry.

Speaks worker protocol v2 over dedicated request/response file descriptors
(`SABER_REQUEST_FD`/`SABER_RESPONSE_FD` on Unix) or stdin/stdout fallback on
non-Unix platforms.  Each request executes user code in a fresh module
namespace with fresh helper-module state; only compiled bytecode is cached.
"""

from __future__ import annotations

import builtins as _builtins
import hashlib
import itertools
import os
import sys
import traceback
import types as python_types
from pathlib import Path
from typing import Any

sys.path.insert(0, os.path.dirname(os.path.abspath(__file__)))
import saber_wire  # noqa: E402

_MODULE_COUNTER = itertools.count()
_CODE_CACHE: dict[tuple[str, str], python_types.CodeType] = {}


class WorkerFailure(Exception):
    def __init__(self, error_type: str, message: str, stack: str = "") -> None:
        super().__init__(message)
        self.error_type = error_type
        self.message = message
        self.stack = stack


def _compile_file(path: Path, kind: str, node_name: str = "") -> python_types.CodeType:
    try:
        source = path.read_text(encoding="utf-8")
    except OSError as exc:
        if kind == "helper":
            raise WorkerFailure(
                "NodeSetupError", f"cannot read Python helper file '{path}': {exc}"
            ) from exc
        raise WorkerFailure(
            "NodeSetupError",
            f"node '{node_name}': cannot read script '{path}': {exc}",
        ) from exc
    digest = hashlib.sha256(source.encode("utf-8")).hexdigest()
    key = (str(path.resolve()), digest)
    cached = _CODE_CACHE.get(key)
    if cached is not None:
        return cached
    try:
        code = compile(source, str(path), "exec", dont_inherit=True)
    except Exception as exc:
        if kind == "helper":
            raise WorkerFailure(
                "NodeSetupError",
                f"failed to compile Python helper file '{path}': "
                f"{type(exc).__name__}: {exc}",
            ) from exc
        raise WorkerFailure(
            "NodeCompileError",
            f"node '{node_name}' failed to compile Python script '{path}': "
            f"{type(exc).__name__}: {exc}",
        ) from exc
    _CODE_CACHE[key] = code
    return code


def _is_python_module_name(name: str) -> bool:
    return bool(name) and all(part.isidentifier() for part in name.split("."))


def _python_helper_map(
    script: Path, files: list[str], catalog_root: str
) -> dict[str, tuple[Path, bool]]:
    roots: list[Path] = [script.resolve().parent]
    if catalog_root:
        root = Path(catalog_root).resolve()
        if root not in roots:
            roots.append(root)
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


def _make_builtins(
    script: Path, files: list[str], catalog_root: str
) -> dict[str, Any]:
    helper_map = _python_helper_map(script, files, catalog_root)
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
                f"No declared Python helper module named '{name}'", name=name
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
            code = _compile_file(path, "helper")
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
            resolved = ".".join(
                [part for part in parts if part] + ([name] if name else [])
            )
            if resolved and is_helper_prefix(resolved):
                name = resolved
            elif (
                not resolved
                and fromlist
                and all(is_helper_prefix(item) for item in fromlist)
            ):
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
    return custom_builtins


def _normalize_outputs(node_name: str, output_count: int, result: object) -> tuple[object, ...]:
    if output_count == 0:
        if result is not None:
            raise WorkerFailure(
                "ReturnValueError",
                f"node returned {result!r} but catalog declares no normal data outputs",
            )
        return ()
    if output_count == 1:
        return (result,)
    if not isinstance(result, tuple):
        raise WorkerFailure(
            "ReturnValueError",
            f"node must return a tuple of {output_count} values, got "
            f"{type(result).__name__}",
        )
    if len(result) != output_count:
        raise WorkerFailure(
            "ReturnValueError",
            f"node returned {len(result)} value(s) but catalog declares "
            f"{output_count} outputs",
        )
    return tuple(result)


def _invoke(request: saber_wire.WorkerRequest) -> bytes:
    node_name = request.node_name
    script = Path(request.script_path)
    if not script.is_file():
        raise WorkerFailure(
            "NodeSetupError",
            f"node '{node_name}': script file not found: {script}",
        )
    code = _compile_file(script, "script", node_name)
    custom_builtins = _make_builtins(script, request.files, request.catalog_root)
    module_name = f"_saber_stateless_node_{next(_MODULE_COUNTER)}"
    module = python_types.ModuleType(module_name)
    module.__file__ = str(script)
    module.__package__ = ""
    module.__loader__ = None
    module.__spec__ = None
    module.__dict__["__builtins__"] = custom_builtins
    sys.modules[module_name] = module
    try:
        try:
            exec(code, module.__dict__)
        except Exception as exc:
            raise WorkerFailure(
                "NodeSetupError",
                f"node '{node_name}' failed to load Python script '{script}': "
                f"{type(exc).__name__}: {exc}",
            ) from exc
        function = getattr(module, node_name, None)
        if not callable(function):
            raise WorkerFailure(
                "NodeSetupError",
                f"node '{node_name}': script '{script}' has no callable '{node_name}'",
            )
        try:
            inputs = saber_wire.decode_pins(
                request.inputs_pins, request.input_bytes, "input"
            )
        except saber_wire.PayloadError as exc:
            raise WorkerFailure("DecodeError", str(exc)) from exc
        try:
            result = function(*inputs)
        except Exception as exc:
            raise WorkerFailure(
                type(exc).__name__, str(exc), traceback.format_exc()
            ) from exc
        outputs = _normalize_outputs(node_name, len(request.output_pins), result)
        try:
            return saber_wire.encode_pins(request.output_pins, outputs, "output")
        except saber_wire.PayloadError as exc:
            # The stack slot carries the underlying exception type for payload
            # errors (which have no user traceback), matching the host's
            # NodePayloadError.exception_type contract.
            raise WorkerFailure(
                "NodePayloadError", str(exc), str(exc.exception_type)
            ) from exc
    finally:
        sys.modules.pop(module_name, None)


def _read_exact(stream: Any, size: int) -> bytes | None:
    chunks = bytearray()
    while len(chunks) < size:
        if isinstance(stream, int):
            try:
                chunk = os.read(stream, size - len(chunks))
            except InterruptedError:
                continue
            except OSError:
                return None
        else:
            try:
                chunk = stream.read(size - len(chunks))
            except InterruptedError:
                continue
        if not chunk:
            return None
        chunks.extend(chunk)
    return bytes(chunks)


def _write_all(stream: Any, data: bytes) -> bool:
    view = memoryview(data)
    written = 0
    while written < len(view):
        try:
            if isinstance(stream, int):
                count = os.write(stream, view[written:])
            else:
                count = stream.write(view[written:])
                if hasattr(stream, "flush"):
                    stream.flush()
        except InterruptedError:
            continue
        except (OSError, ValueError):
            return False
        if count is None:
            return False
        if count <= 0:
            return False
        written += count
    return True


def _send(stream: Any, response: bytes) -> bool:
    frame = len(response).to_bytes(4, "big") + response
    return _write_all(stream, frame)


def main() -> int:
    request_fd = os.environ.get("SABER_REQUEST_FD")
    response_fd = os.environ.get("SABER_RESPONSE_FD")
    if os.name == "posix" and request_fd and response_fd:
        try:
            in_stream: Any = int(request_fd)
            out_stream: Any = int(response_fd)
        except ValueError:
            sys.stderr.write("saber python worker: invalid transport file descriptor\n")
            return 2
    else:
        in_stream = sys.stdin.buffer
        out_stream = sys.stdout.buffer
        # On the stdin/stdout fallback keep user stdout off the protocol stream.
        sys.stdout = sys.stderr

    while True:
        header = _read_exact(in_stream, 4)
        if header is None:
            return 0
        length = int.from_bytes(header, "big")
        if length > saber_wire.MAX_FRAME_BYTES:
            sys.stderr.write("saber python worker: request frame is too large\n")
            return 1
        body = _read_exact(in_stream, length)
        if body is None:
            sys.stderr.write("saber python worker: truncated request frame\n")
            return 1
        try:
            request = saber_wire.decode_worker_request(body)
        except Exception as exc:
            message = str(exc)
            response = saber_wire.encode_worker_response(
                0, 2, error_type="ProtocolError", error_message=message, error_stack=message
            )
            if not _send(out_stream, response):
                return 1
            continue
        request_id = request.request_id
        if request.protocol_version != saber_wire.PROTOCOL_VERSION:
            message = (
                f"unsupported worker protocol version {request.protocol_version}; "
                f"expected {saber_wire.PROTOCOL_VERSION}"
            )
            response = saber_wire.encode_worker_response(
                request_id,
                2,
                error_type="ProtocolError",
                error_message=message,
                error_stack=message,
            )
        elif request.language and request.language != "python":
            message = f"python worker cannot execute language '{request.language}'"
            response = saber_wire.encode_worker_response(
                request_id,
                2,
                error_type="ProtocolError",
                error_message=message,
                error_stack=message,
            )
        else:
            try:
                outputs = _invoke(request)
                response = saber_wire.encode_worker_response(
                    request_id, 0, outputs=outputs
                )
            except WorkerFailure as exc:
                status = 2 if exc.error_type in {
                    "NodeSetupError",
                    "NodeCompileError",
                    "DecodeError",
                    "ProtocolError",
                } else 1
                response = saber_wire.encode_worker_response(
                    request_id,
                    status,
                    error_type=exc.error_type,
                    error_message=exc.message,
                    error_stack=exc.stack or exc.message,
                )
            except Exception as exc:
                message = str(exc)
                response = saber_wire.encode_worker_response(
                    request_id,
                    2,
                    error_type=type(exc).__name__,
                    error_message=message,
                    error_stack=traceback.format_exc(),
                )
        try:
            sys.stdout.flush()
            sys.stderr.flush()
        except Exception:
            pass
        if not _send(out_stream, response):
            return 1


if __name__ == "__main__":
    raise SystemExit(main())
