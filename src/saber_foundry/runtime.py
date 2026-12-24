"""Graph execution over a validated BoundGraph.

Execution is token based: every exec wire carries an execution token.  Fork
nodes create two logical branch scopes, join nodes wait for one token from each
branch, and all node calls execute on a small worker pool when the graph
contains a fork.  Graphs without fork nodes run through the same scheduler
inline on the current thread.
"""

from __future__ import annotations

import copy
import importlib.util
import itertools
import os
import sys
import threading
import traceback
from collections import deque
from concurrent.futures import Future
from dataclasses import dataclass, field
from pathlib import Path
from types import ModuleType
from typing import Any

from .bind import (
    BindError,
    BoundGraph,
    BoundNode,
    BoundWire,
    DataPinBinding,
    ExecPinBinding,
    parse_literal_value,
)
from .extract import PinKind
from .rust_runtime import (
    RustCompileError,
    RustInvocationError,
    RustSetupError,
    invoke_rust_node,
)
from .types import PayloadError

_MODULE_COUNTER = itertools.count()
_OUTPUT_UNAVAILABLE = object()
_ERROR_OUTPUT_UNSET = object()
_IMMUTABLE_VALUE_TYPES = (type(None), bool, int, float, str, bytes)


class ExecutionError(Exception):
    """Raised when a graph cannot be executed at runtime."""

    def __init__(
        self,
        message: str,
        *,
        node_id: str | None = None,
        node_name: str | None = None,
        traceback_text: str | None = None,
        original_type: str | None = None,
    ) -> None:
        super().__init__(message)
        self.node_id = node_id
        self.node_name = node_name
        self.traceback_text = traceback_text
        self.original_type = original_type
        self.records: tuple[ExecutionRecord, ...] = ()


@dataclass(frozen=True, slots=True)
class ExecutionRecord:
    node_id: str
    node_name: str
    inputs: tuple[object, ...]
    outputs: tuple[object, ...]
    error: str | None = None


@dataclass(frozen=True, slots=True)
class RunResult:
    records: tuple[ExecutionRecord, ...]
    outputs: tuple[object, ...] = ()
    output_names: tuple[str, ...] = ()


@dataclass(frozen=True, slots=True)
class _ExecutionOutcome:
    outputs: tuple[object, ...]
    exec_ports: tuple[int, ...]


class _ReturnSignal(Exception):
    def __init__(self, values: tuple[object, ...]) -> None:
        super().__init__()
        self.values = values


@dataclass(frozen=True, slots=True)
class _Scope:
    id: str
    kind: str  # "root" or "branch"
    parent: _Scope | None = None
    region_id: str | None = None
    branch_index: int | None = None


_ROOT_SCOPE = _Scope(id="root", kind="root")


@dataclass
class _Region:
    id: str
    fork_node_id: str
    fork_node_name: str
    parent: _Scope
    branches: tuple[_Scope, _Scope]
    joined: bool = False


@dataclass
class _JoinState:
    arrivals: dict[int, _Scope] = field(default_factory=dict)


@dataclass(frozen=True, slots=True)
class _Task:
    node_id: str
    scope: _Scope


class _Runtime:
    def __init__(self, graph: BoundGraph) -> None:
        self._graph = graph
        self._nodes: dict[str, BoundNode] = {node.id: node for node in graph.nodes}
        self._data_input_wires: dict[tuple[str, int], BoundWire] = {}
        self._exec_output_wires: dict[tuple[str, int], BoundWire] = {}
        self._records: list[ExecutionRecord] = []
        self._modules: dict[Path, ModuleType] = {}

        self._lock = threading.RLock()
        self._cv = threading.Condition(self._lock)
        self._task_queue: deque[_Task | None] = deque()
        self._active = 0
        self._terminal_kind: str | None = None  # "return" | "error"
        self._terminal_error: ExecutionError | None = None
        self._terminal_return: tuple[object, ...] | None = None
        self._triggered: set[str] = set()

        self._exec_outputs: dict[str, tuple[object, ...]] = {}
        self._exec_owners: dict[str, _Scope] = {}
        self._pure_cache: dict[tuple[str, str], tuple[object, ...]] = {}
        self._pure_pending: dict[tuple[str, str], Future[tuple[object, ...]]] = {}
        self._clone_cache: dict[tuple[str, str, int], object] = {}
        self._join_states: dict[str, _JoinState] = {}
        self._regions: dict[str, _Region] = {}
        self._region_counter = 0
        self._thread_local = threading.local()
        self._module_lock = threading.Lock()
        self._index_wires()

    def _index_wires(self) -> None:
        for wire in self._graph.wires:
            source = self._nodes.get(wire.source_node_id)
            target = self._nodes.get(wire.target_node_id)
            if source is None or target is None:
                raise ExecutionError(
                    f"wire '{wire.id}' references an unknown node"
                )
            if wire.kind is PinKind.DATA:
                if not 0 <= wire.source_port < len(source.data_outputs):
                    raise ExecutionError(
                        f"wire '{wire.id}' references missing data output port "
                        f"{wire.source_port} on node '{source.id}'"
                    )
                if not 0 <= wire.target_port < len(target.data_inputs):
                    raise ExecutionError(
                        f"wire '{wire.id}' references missing data input port "
                        f"{wire.target_port} on node '{target.id}'"
                    )
                key = (target.id, wire.target_port)
                if key in self._data_input_wires:
                    raise ExecutionError(
                        f"data input port {wire.target_port} on node '{target.id}' "
                        "is connected by multiple wires"
                    )
                self._data_input_wires[key] = wire
            elif wire.kind is PinKind.EXEC:
                if not 0 <= wire.source_port < len(source.exec_outputs):
                    raise ExecutionError(
                        f"wire '{wire.id}' references missing exec output port "
                        f"{wire.source_port} on node '{source.id}'"
                    )
                if not 0 <= wire.target_port < len(target.exec_inputs):
                    raise ExecutionError(
                        f"wire '{wire.id}' references missing exec input port "
                        f"{wire.target_port} on node '{target.id}'"
                    )
                key = (source.id, wire.source_port)
                if key in self._exec_output_wires:
                    raise ExecutionError(
                        f"exec output port {wire.source_port} on node '{source.id}' "
                        "is connected by multiple wires"
                    )
                self._exec_output_wires[key] = wire
            else:
                raise ExecutionError(
                    f"wire '{wire.id}' has unsupported kind '{wire.kind}'"
                )

    # ------------------------------------------------------------------
    # Public entry points / scheduling
    # ------------------------------------------------------------------

    def _trigger_start(self) -> None:
        with self._cv:
            try:
                start = self._graph.start_node
            except BindError as exc:
                self._set_failure_locked(ExecutionError(str(exc)))
                return
            for binding in start.exec_outputs:
                wire = self._exec_output_wires.get((start.id, binding.ordinal))
                if wire is not None:
                    try:
                        self._emit_token(wire.target_node_id, wire.target_port, _ROOT_SCOPE)
                    except ExecutionError as exc:
                        self._set_failure_locked(exc)
                        return

    def _seed_start_inputs(self, start_values: tuple[object, ...]) -> None:
        try:
            start = self._graph.start_node
        except BindError as exc:
            raise ExecutionError(str(exc)) from exc
        bindings = sorted(start.data_outputs, key=lambda binding: binding.ordinal)
        if len(start_values) != len(bindings):
            raise ExecutionError(
                f"graph expects {len(bindings)} input(s) but got {len(start_values)}"
            )
        cache: list[object] = [_OUTPUT_UNAVAILABLE] * len(start.data_outputs)
        for value, binding in zip(start_values, bindings):
            if not 0 <= binding.ordinal < len(cache):
                raise ExecutionError(
                    f"start data output pin '{binding.pin_id}' has invalid port ordinal "
                    f"{binding.ordinal}"
                )
            cache[binding.ordinal] = value
        with self._lock:
            self._exec_outputs[start.id] = tuple(cache)
            self._exec_owners[start.id] = _ROOT_SCOPE

    def _return_output_names(self) -> tuple[str, ...]:
        return_nodes = self._graph.return_nodes
        if not return_nodes:
            return ()
        bindings = sorted(return_nodes[0].data_inputs, key=lambda binding: binding.ordinal)
        return tuple(binding.name for binding in bindings)

    def _needs_worker_pool(self) -> bool:
        return any(node.is_fork for node in self._graph.nodes)

    def _worker_count(self) -> int:
        raw = os.environ.get("SABER_THREADS", "").strip()
        if raw:
            try:
                value = int(raw)
            except ValueError:
                value = 0
            if value > 0:
                return value
        return max(2, min(32, (os.cpu_count() or 1) + 4))

    def _run_scheduler(self) -> None:
        if self._needs_worker_pool():
            self._run_scheduler_pooled()
        else:
            self._run_scheduler_inline()

    def _run_scheduler_inline(self) -> None:
        while True:
            with self._cv:
                if self._terminal_kind is not None:
                    self._task_queue.clear()
                    self._active = 0
                    break
                if not self._task_queue:
                    break
                task = self._task_queue.popleft()
            assert task is not None
            self._execute_task(task)
        self._check_incomplete_parallel()

    def _run_scheduler_pooled(self) -> None:
        worker_count = self._worker_count()
        workers = [
            threading.Thread(
                target=self._worker_loop,
                name=f"saber-worker-{index}",
                daemon=True,
            )
            for index in range(worker_count)
        ]
        for worker in workers:
            worker.start()
        with self._cv:
            while self._active > 0:
                self._cv.wait()
            for _ in workers:
                self._task_queue.append(None)
            self._cv.notify_all()
        for worker in workers:
            worker.join(timeout=5)
        self._check_incomplete_parallel()

    def _worker_loop(self) -> None:
        while True:
            with self._cv:
                while not self._task_queue:
                    self._cv.wait()
                item = self._task_queue.popleft()
            if item is None:
                return
            self._execute_task(item)

    def _enqueue_task_locked(self, task: _Task) -> None:
        if self._terminal_kind is not None:
            return
        self._task_queue.append(task)
        self._active += 1
        self._cv.notify_all()

    def _execute_task(self, task: _Task) -> None:
        with self._cv:
            if self._terminal_kind is not None:
                self._active -= 1
                self._cv.notify_all()
                return
        try:
            node = self._nodes.get(task.node_id)
            if node is None:
                raise ExecutionError(
                    f"execution reached unknown node '{task.node_id}'"
                )
            if node.is_start:
                raise ExecutionError(
                    f"built-in start node '{node.id}' cannot be triggered by a wire"
                )
            if node.is_fork:
                self._execute_fork(node, task.scope)
            elif node.is_join:
                self._append_record(
                    ExecutionRecord(
                        node_id=node.id,
                        node_name=node.name,
                        inputs=(),
                        outputs=(),
                    )
                )
                self._dispatch_exec(
                    node,
                    tuple(binding.ordinal for binding in node.exec_outputs),
                    task.scope,
                )
            else:
                if node.is_return:
                    with self._cv:
                        active_regions = any(
                            not region.joined for region in self._regions.values()
                        )
                    if task.scope.kind != "root" or active_regions:
                        raise ExecutionError(
                            "return is not allowed while a parallel branch is active; "
                            "join the parallel branches before returning"
                        )
                try:
                    outcome = self._execute_node(node, task.scope)
                except _ReturnSignal as signal:
                    with self._cv:
                        if self._terminal_kind is None:
                            self._terminal_kind = "return"
                            self._terminal_return = signal.values
                    return
                with self._cv:
                    self._exec_outputs[node.id] = outcome.outputs
                    self._exec_owners[node.id] = task.scope
                self._dispatch_exec(node, outcome.exec_ports, task.scope)
        except ExecutionError as exc:
            with self._cv:
                self._set_failure_locked(exc)
        except Exception as exc:  # defensive: never strand the scheduler
            wrapped = ExecutionError(
                f"{type(exc).__name__}: {exc}",
                traceback_text="".join(
                    traceback.format_exception(type(exc), exc, exc.__traceback__)
                ),
                original_type=type(exc).__name__,
            )
            with self._cv:
                self._set_failure_locked(wrapped)
        finally:
            with self._cv:
                self._active -= 1
                self._cv.notify_all()

    def _set_failure_locked(self, error: ExecutionError) -> None:
        if self._terminal_kind is None:
            self._terminal_kind = "error"
            self._terminal_error = error

    def _execute_fork(self, node: BoundNode, scope: _Scope) -> None:
        self._append_record(
            ExecutionRecord(
                node_id=node.id,
                node_name=node.name,
                inputs=(),
                outputs=(),
            )
        )
        with self._cv:
            if self._terminal_kind is not None:
                return
            try:
                self._emit_fork_branches_locked(node, scope)
            except ExecutionError as exc:
                self._set_failure_locked(exc)

    def _emit_fork_branches_locked(self, node: BoundNode, scope: _Scope) -> None:
        self._region_counter += 1
        region_id = f"parallel-{self._region_counter}"
        branches = (
            _Scope(
                id=f"{region_id}:0",
                kind="branch",
                parent=scope,
                region_id=region_id,
                branch_index=0,
            ),
            _Scope(
                id=f"{region_id}:1",
                kind="branch",
                parent=scope,
                region_id=region_id,
                branch_index=1,
            ),
        )
        self._regions[region_id] = _Region(
            id=region_id,
            fork_node_id=node.id,
            fork_node_name=node.name,
            parent=scope,
            branches=branches,
        )
        for port, branch_scope in enumerate(branches):
            wire = self._exec_output_wires.get((node.id, port))
            if wire is not None:
                self._emit_token(wire.target_node_id, wire.target_port, branch_scope)

    def _dispatch_exec(
        self, node: BoundNode, ports: tuple[int, ...], scope: _Scope
    ) -> None:
        with self._cv:
            if self._terminal_kind is not None:
                return
            try:
                for port in ports:
                    wire = self._exec_output_wires.get((node.id, port))
                    if wire is not None:
                        self._emit_token(
                            wire.target_node_id, wire.target_port, scope
                        )
            except ExecutionError as exc:
                self._set_failure_locked(exc)

    def _emit_token(
        self, target_node_id: str, target_port: int, scope: _Scope
    ) -> None:
        """Deliver an exec token.  Caller must hold ``self._cv``."""
        target = self._nodes.get(target_node_id)
        if target is None:
            raise ExecutionError(
                f"execution reached unknown node '{target_node_id}'"
            )
        if target.is_start:
            raise ExecutionError(
                f"built-in start node '{target.id}' cannot be triggered by a wire"
            )
        if not any(binding.ordinal == target_port for binding in target.exec_inputs):
            raise ExecutionError(
                f"node '{target.id}' ({target.name}) has no exec input port {target_port}"
            )
        if target.is_join:
            state = self._join_states.setdefault(target.id, _JoinState())
            if target_port in state.arrivals:
                raise ExecutionError(
                    f"join node '{target.id}' ({target.name}) received more than one "
                    f"token on exec input port {target_port}"
                )
            state.arrivals[target_port] = scope
            if len(state.arrivals) == len(target.exec_inputs):
                resolved_scope = self._resolve_join_locked(target, state)
                self._join_states.pop(target.id, None)
                if target.id in self._triggered:
                    raise ExecutionError(
                        f"node '{target.id}' ({target.name}) was triggered more than once; "
                        "parallel branches must merge with a join"
                    )
                self._triggered.add(target.id)
                self._enqueue_task_locked(_Task(target.id, resolved_scope))
            return

        if target.id in self._triggered:
            raise ExecutionError(
                f"node '{target.id}' ({target.name}) was triggered more than once; "
                "parallel branches must merge with a join and cycles are not supported"
            )
        self._triggered.add(target.id)
        self._enqueue_task_locked(_Task(target.id, scope))

    def _resolve_join_locked(
        self, node: BoundNode, state: _JoinState
    ) -> _Scope:
        scopes = list(state.arrivals.values())
        if len(scopes) != 2:
            raise ExecutionError(
                f"join node '{node.id}' ({node.name}) must receive two branch tokens"
            )
        first, second = scopes
        if first.kind != "branch" or second.kind != "branch":
            raise ExecutionError(
                f"join node '{node.id}' ({node.name}) must combine tokens from two "
                "parallel branches"
            )
        if first.region_id != second.region_id:
            raise ExecutionError(
                f"join node '{node.id}' ({node.name}) combines tokens from different "
                "forks; use the matching fork and join pair"
            )
        region = self._regions.get(first.region_id or "")
        if region is None:
            raise ExecutionError(
                f"join node '{node.id}' ({node.name}) has no matching parallel region"
            )
        if (
            first.branch_index == second.branch_index
            or {first.id, second.id} != {branch.id for branch in region.branches}
        ):
            raise ExecutionError(
                f"join node '{node.id}' ({node.name}) must receive one token from "
                "each branch of the matching fork"
            )
        if region.joined:
            raise ExecutionError(
                f"parallel region from fork '{region.fork_node_id}' was already joined"
            )
        region.joined = True
        return region.parent

    def _check_incomplete_parallel(self) -> None:
        with self._cv:
            if self._terminal_kind is not None:
                return
            incomplete = [
                region for region in self._regions.values() if not region.joined
            ]
            pending_joins = [
                (node_id, len(state.arrivals))
                for node_id, state in self._join_states.items()
            ]
        if incomplete:
            region = incomplete[0]
            raise ExecutionError(
                f"fork node '{region.fork_node_id}' ({region.fork_node_name}) has "
                "parallel branches that did not all reach a matching join"
            )
        if pending_joins:
            node_id, arrivals = pending_joins[0]
            node = self._nodes.get(node_id)
            expected = len(node.exec_inputs) if node is not None else 2
            name = node.name if node is not None else "join"
            raise ExecutionError(
                f"join node '{node_id}' ({name}) received {arrivals} of {expected} "
                "branch tokens and could not continue"
            )

    def run(self, inputs: tuple[object, ...] = ()) -> RunResult:
        if inputs:
            self._seed_start_inputs(inputs)
        self._trigger_start()
        self._run_scheduler()
        with self._cv:
            kind = self._terminal_kind
            error = self._terminal_error
            values = self._terminal_return
            records = tuple(self._records)
        if kind == "error" and error is not None:
            raise error
        if kind == "return":
            return RunResult(
                records=records,
                outputs=values or (),
                output_names=self._return_output_names(),
            )
        if self._graph.return_nodes:
            raise ExecutionError("graph finished without reaching a return node")
        return RunResult(records=records)

    def run_subgraph(self, start_values: tuple[object, ...]) -> tuple[object, ...]:
        self._seed_start_inputs(start_values)
        self._trigger_start()
        self._run_scheduler()
        with self._cv:
            kind = self._terminal_kind
            error = self._terminal_error
            values = self._terminal_return
        if kind == "error" and error is not None:
            raise error
        if kind == "return":
            return values or ()
        raise ExecutionError("inner graph finished without reaching a return node")

    # ------------------------------------------------------------------
    # Node execution
    # ------------------------------------------------------------------

    def _has_exec_pins(self, node: BoundNode) -> bool:
        return bool(node.exec_inputs or node.exec_outputs)

    def _node_label(self, node: BoundNode) -> str:
        return f"{node.name} ({node.id})"

    def _append_record(self, record: ExecutionRecord) -> None:
        with self._lock:
            self._records.append(record)

    def _execute_node(self, node: BoundNode, scope: _Scope) -> _ExecutionOutcome:
        if node.is_start:
            raise ExecutionError("built-in start node has no implementation")
        if node.is_return:
            bindings = sorted(node.data_inputs, key=lambda binding: binding.ordinal)
            inputs = tuple(
                self._resolve_input(node, binding.ordinal, scope)
                for binding in bindings
            )
            raise _ReturnSignal(inputs)
        if node.is_branch:
            return self._execute_branch(node, scope)
        if node.is_literal:
            if node.literal_value is None:
                raise ExecutionError(
                    f"built-in literal node '{node.id}' has no text value"
                )
            value: object = parse_literal_value(node.literal_value)
            self._append_record(
                ExecutionRecord(
                    node_id=node.id,
                    node_name=node.name,
                    inputs=(),
                    outputs=(value,),
                )
            )
            return _ExecutionOutcome(outputs=(value,), exec_ports=())
        if node.definition is None:
            raise ExecutionError(
                f"node '{node.id}' ({node.name}) has no node definition"
            )
        normal_exec_outputs = node.normal_exec_outputs
        if len(normal_exec_outputs) > 1:
            raise ExecutionError(
                f"node '{node.id}' ({node.name}) has {len(normal_exec_outputs)} exec outputs; "
                "multiple exec outputs are not supported by the runtime for base nodes"
            )
        error_exec = node.error_exec_output
        error_output = node.error_output
        bindings = sorted(node.data_inputs, key=lambda binding: binding.ordinal)

        inputs: tuple[object, ...] = ()
        try:
            inputs = tuple(
                self._resolve_input(node, binding.ordinal, scope)
                for binding in bindings
            )
            if node.is_graph:
                if node.subgraph is None:
                    raise ExecutionError(
                        f"graph node '{node.id}' ({node.name}) has no resolved inner graph"
                    )
                outputs = self._execute_subgraph(node, inputs)
                expected = len(node.normal_data_outputs)
                if len(outputs) != expected:
                    raise ExecutionError(
                        f"graph node '{node.id}' ({node.name}) inner graph returned "
                        f"{len(outputs)} value(s) but the node declares {expected} output(s)"
                    )
            else:
                outputs = self._invoke_script_node(node, inputs)
        except (RustCompileError, RustSetupError) as exc:
            raise ExecutionError(
                f"node '{node.id}' ({node.name}) failed: {exc}",
                node_id=node.id,
                node_name=node.name,
                traceback_text=str(exc),
                original_type=type(exc).__name__,
            ) from exc
        except RustInvocationError as exc:
            message = f"{exc.exception_type}: {exc.message}"
            if error_exec is not None and error_output is not None:
                return self._route_failure(node, inputs, message, error_exec, error_output)
            raise ExecutionError(
                f"node '{node.id}' ({node.name}) raised {message}",
                node_id=node.id,
                node_name=node.name,
                traceback_text=exc.stack,
                original_type=exc.exception_type,
            ) from exc
        except PayloadError as exc:
            message = f"{exc.exception_type}: {exc}"
            if error_exec is not None and error_output is not None:
                return self._route_failure(node, inputs, message, error_exec, error_output)
            raise ExecutionError(
                f"node '{node.id}' ({node.name}) failed: {message}",
                node_id=node.id,
                node_name=node.name,
                traceback_text=str(exc),
                original_type=exc.exception_type,
            ) from exc
        except ExecutionError as exc:
            if error_exec is not None and error_output is not None:
                return self._route_failure(node, inputs, str(exc), error_exec, error_output)
            raise
        except Exception as exc:
            message = f"{type(exc).__name__}: {exc}"
            if error_exec is not None and error_output is not None:
                return self._route_failure(node, inputs, message, error_exec, error_output)
            traceback_text = "".join(
                traceback.format_exception(type(exc), exc, exc.__traceback__)
            )
            raise ExecutionError(
                f"node '{node.id}' ({node.name}) raised {message}",
                node_id=node.id,
                node_name=node.name,
                traceback_text=traceback_text,
                original_type=type(exc).__name__,
            ) from exc

        cached = self._build_output_cache(node, outputs, _ERROR_OUTPUT_UNSET)
        self._append_record(
            ExecutionRecord(
                node_id=node.id,
                node_name=node.name,
                inputs=inputs,
                outputs=outputs,
            )
        )
        exec_ports = tuple(binding.ordinal for binding in normal_exec_outputs)
        return _ExecutionOutcome(outputs=cached, exec_ports=exec_ports)

    def _invoke_script_node(
        self, node: BoundNode, inputs: tuple[object, ...]
    ) -> tuple[object, ...]:
        definition = node.definition
        assert definition is not None
        if definition.language == "rust":
            return invoke_rust_node(definition, inputs, node_id=node.id)
        function = self._load_function(node)
        result = function(*inputs)
        return self._normalize_outputs(node, result)

    def _execute_subgraph(
        self, node: BoundNode, inputs: tuple[object, ...]
    ) -> tuple[object, ...]:
        subgraph = node.subgraph
        if subgraph is None:
            raise ExecutionError(
                f"graph node '{node.id}' ({node.name}) has no resolved inner graph"
            )
        return _Runtime(subgraph).run_subgraph(inputs)

    def _build_output_cache(
        self,
        node: BoundNode,
        normal_outputs: tuple[object, ...] | None,
        error_value: object,
    ) -> tuple[object, ...]:
        cache: list[object] = [_OUTPUT_UNAVAILABLE] * len(node.data_outputs)
        normal_bindings = [binding for binding in node.data_outputs if not binding.is_error]
        if normal_outputs is not None:
            if len(normal_outputs) != len(normal_bindings):
                raise ExecutionError(
                    f"node '{node.id}' ({node.name}) produced {len(normal_outputs)} "
                    f"normal outputs but has {len(normal_bindings)} normal output pins"
                )
            for position, binding in enumerate(normal_bindings):
                cache[binding.ordinal] = normal_outputs[position]
        for binding in node.data_outputs:
            if binding.is_error:
                cache[binding.ordinal] = error_value
        return tuple(cache)

    def _route_failure(
        self,
        node: BoundNode,
        inputs: tuple[object, ...],
        message: str,
        error_exec: ExecPinBinding,
        error_output: DataPinBinding,
    ) -> _ExecutionOutcome:
        cached = self._build_output_cache(node, None, message)
        self._append_record(
            ExecutionRecord(
                node_id=node.id,
                node_name=node.name,
                inputs=inputs,
                outputs=(),
                error=message,
            )
        )
        return _ExecutionOutcome(outputs=cached, exec_ports=(error_exec.ordinal,))

    def _execute_branch(
        self, node: BoundNode, scope: _Scope
    ) -> _ExecutionOutcome:
        if len(node.exec_inputs) != 1 or len(node.exec_outputs) != 2:
            raise ExecutionError(
                f"built-in branch node '{node.id}' has an invalid exec pin layout"
            )
        bindings = sorted(node.data_inputs, key=lambda binding: binding.ordinal)
        if len(bindings) != 1 or bindings[0].name != "condition":
            raise ExecutionError(
                f"built-in branch node '{node.id}' must have a single 'condition' data input"
            )
        value = self._resolve_input(node, bindings[0].ordinal, scope)
        if not isinstance(value, bool):
            raise ExecutionError(
                f"built-in branch node '{node.id}' condition must be bool, "
                f"got {type(value).__name__}"
            )
        self._append_record(
            ExecutionRecord(
                node_id=node.id,
                node_name=node.name,
                inputs=(value,),
                outputs=(),
            )
        )
        # Ordered exec outputs: ordinal 0 = true, ordinal 1 = false.
        selected = (0,) if value else (1,)
        return _ExecutionOutcome(outputs=(), exec_ports=selected)

    # ------------------------------------------------------------------
    # Data resolution and branch isolation
    # ------------------------------------------------------------------

    def _resolve_input(
        self, node: BoundNode, input_port: int, scope: _Scope
    ) -> object:
        wire = self._data_input_wires.get((node.id, input_port))
        if wire is None:
            binding = next(
                (item for item in node.data_inputs if item.ordinal == input_port),
                None,
            )
            name = binding.name if binding is not None else str(input_port)
            raise ExecutionError(
                f"data input '{name}' of node '{node.id}' ({node.name}) is not connected"
            )
        return self._resolve_output(wire.source_node_id, wire.source_port, scope)

    def _resolve_output(
        self, node_id: str, output_port: int, scope: _Scope
    ) -> object:
        node = self._nodes.get(node_id)
        if node is None:
            raise ExecutionError(f"wire reads output of unknown node '{node_id}'")
        if not 0 <= output_port < len(node.data_outputs):
            raise ExecutionError(
                f"node '{node.id}' ({node.name}) has no data output port {output_port}"
            )
        output = node.data_outputs[output_port]
        if self._has_exec_pins(node):
            with self._cv:
                cached = self._exec_outputs.get(node_id)
                owner = self._exec_owners.get(node_id)
                if cached is None:
                    if node.is_start:
                        raise ExecutionError(
                            f"graph input '{output.name}' of built-in start node "
                            f"'{node.id}' was requested but no value was supplied"
                        )
                    raise ExecutionError(
                        f"data output '{output.name}' of node '{node.id}' ({node.name}) "
                        "was requested before the node was triggered"
                    )
                value = cached[output_port]
            if value is _OUTPUT_UNAVAILABLE:
                raise ExecutionError(
                    f"data output '{output.name}' of node '{node.id}' ({node.name}) "
                    "is unavailable because the node failed"
                )
            if value is _ERROR_OUTPUT_UNSET:
                raise ExecutionError(
                    f"error output '{output.name}' of node '{node.id}' ({node.name}) "
                    "was requested but the node did not fail"
                )
            assert owner is not None
            return self._adopt_value(node_id, output_port, value, owner, scope)

        values = self._resolve_pure_outputs(node, scope)
        return values[output_port]

    def _pure_stack(self) -> list[str]:
        stack = getattr(self._thread_local, "pure_stack", None)
        if stack is None:
            stack = []
            self._thread_local.pure_stack = stack
        return stack

    def _resolve_pure_outputs(
        self, node: BoundNode, scope: _Scope
    ) -> tuple[object, ...]:
        key = (scope.id, node.id)
        stack = self._pure_stack()
        if node.id in stack:
            start_index = stack.index(node.id)
            chain = stack[start_index:] + [node.id]
            labels = " -> ".join(
                self._node_label(self._nodes[nid]) for nid in chain
            )
            raise ExecutionError(f"pure data cycle detected: {labels}")

        with self._cv:
            cached = self._pure_cache.get(key)
            if cached is not None:
                return cached
            pending = self._pure_pending.get(key)
            if pending is None:
                future: Future[tuple[object, ...]] = Future()
                self._pure_pending[key] = future
                owner = True
            else:
                future = pending
                owner = False

        if not owner:
            return future.result()

        stack.append(node.id)
        try:
            outcome = self._execute_node(node, scope)
            values = outcome.outputs
        except BaseException as exc:
            with self._cv:
                self._pure_pending.pop(key, None)
            future.set_exception(exc)
            raise
        else:
            with self._cv:
                self._pure_cache[key] = values
                self._pure_pending.pop(key, None)
            future.set_result(values)
            return values
        finally:
            stack.pop()

    def _is_ancestor(self, ancestor: _Scope, descendant: _Scope) -> bool:
        current: _Scope | None = descendant
        while current is not None:
            if current.id == ancestor.id:
                return True
            current = current.parent
        return False

    def _clone_for_scope(
        self,
        scope: _Scope,
        node_id: str,
        output_port: int,
        value: object,
    ) -> object:
        key = (scope.id, node_id, output_port)
        with self._cv:
            if key in self._clone_cache:
                return self._clone_cache[key]
        if isinstance(value, _IMMUTABLE_VALUE_TYPES):
            cloned = value
        else:
            try:
                cloned = copy.deepcopy(value)
            except Exception as exc:
                raise ExecutionError(
                    f"cannot isolate data output {output_port} of node '{node_id}' "
                    f"for parallel branch '{scope.id}': {type(exc).__name__}: {exc}"
                ) from exc
        with self._cv:
            existing = self._clone_cache.get(key, _OUTPUT_UNAVAILABLE)
            if existing is not _OUTPUT_UNAVAILABLE:
                return existing
            self._clone_cache[key] = cloned
            return cloned

    def _adopt_value(
        self,
        node_id: str,
        output_port: int,
        value: object,
        owner: _Scope,
        scope: _Scope,
    ) -> object:
        if owner.id == scope.id:
            return value
        if self._is_ancestor(owner, scope):
            # Data from an enclosing scope is inherited read-only; each branch
            # gets its own private snapshot when it first reads the value.
            return self._clone_for_scope(scope, node_id, output_port, value)
        if self._is_ancestor(scope, owner):
            current: _Scope | None = owner
            while current is not None and current.id != scope.id:
                if current.kind == "branch":
                    region = self._regions.get(current.region_id or "")
                    if region is None or not region.joined:
                        raise ExecutionError(
                            f"data output {output_port} of node '{node_id}' belongs to "
                            "another active parallel branch and cannot be read until "
                            "the branches are joined"
                        )
                current = current.parent
            return self._clone_for_scope(scope, node_id, output_port, value)
        raise ExecutionError(
            f"data output {output_port} of node '{node_id}' belongs to another "
            "active parallel branch and cannot be read outside that branch"
        )

    def _normalize_outputs(
        self, node: BoundNode, result: object
    ) -> tuple[object, ...]:
        expected = len(node.normal_data_outputs)
        if expected == 0:
            if result is not None:
                raise ExecutionError(
                    f"node '{node.id}' ({node.name}) returned {result!r} but the catalog "
                    "declares no normal data outputs"
                )
            return ()
        if expected == 1:
            return (result,)
        if not isinstance(result, tuple):
            raise ExecutionError(
                f"node '{node.id}' ({node.name}) must return a tuple of {expected} "
                f"values, got {type(result).__name__}"
            )
        if len(result) != expected:
            raise ExecutionError(
                f"node '{node.id}' ({node.name}) returned {len(result)} values but "
                f"the catalog declares {expected} normal data outputs"
            )
        return tuple(result)

    def _load_function(self, node: BoundNode):
        definition = node.definition
        assert definition is not None
        script = definition.script
        with self._module_lock:
            module = self._modules.get(script)
            if module is None:
                module = self._import_module(script, node)
                self._modules[script] = module
        function = getattr(module, definition.name, None)
        if not callable(function):
            raise ExecutionError(
                f"node '{node.id}' ({node.name}): script '{script}' has no callable "
                f"'{definition.name}'"
            )
        return function

    def _import_module(self, script: Path, node: BoundNode) -> ModuleType:
        if not script.is_file():
            raise ExecutionError(
                f"node '{node.id}' ({node.name}): script file not found: {script}"
            )
        module_name = f"_saber_node_{next(_MODULE_COUNTER)}"
        spec = importlib.util.spec_from_file_location(module_name, script)
        if spec is None or spec.loader is None:
            raise ExecutionError(
                f"node '{node.id}' ({node.name}): cannot load script '{script}'"
            )
        module = importlib.util.module_from_spec(spec)
        sys.modules[module_name] = module
        try:
            spec.loader.exec_module(module)
        except Exception as exc:
            sys.modules.pop(module_name, None)
            raise ExecutionError(
                f"node '{node.id}' ({node.name}): failed to load script '{script}': "
                f"{type(exc).__name__}: {exc}"
            ) from exc
        return module


def run_graph(graph: BoundGraph, inputs: tuple[object, ...] = ()) -> RunResult:
    """Execute a validated graph with optional start inputs."""
    runtime = _Runtime(graph)
    try:
        return runtime.run(inputs)
    except ExecutionError as exc:
        exc.records = tuple(runtime._records)
        raise


def run_subgraph(graph: BoundGraph, inputs: tuple[object, ...]) -> tuple[object, ...]:
    """Execute a graph node's inner graph with start inputs and return outputs."""
    runtime = _Runtime(graph)
    try:
        return runtime.run_subgraph(inputs)
    except ExecutionError as exc:
        exc.records = tuple(runtime._records)
        raise
