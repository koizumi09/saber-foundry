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
import time
import traceback
from collections import deque
from concurrent.futures import Future
from dataclasses import dataclass, field
from pathlib import Path
from types import ModuleType
from typing import Any, Callable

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
from .signals import SignalDef
from .rust_runtime import (
    RustCompileError,
    RustInvocationError,
    RustSetupError,
    invoke_rust_node,
)
from .types import PayloadError
from .variables import coerce_value_for_type

_MODULE_COUNTER = itertools.count()
_WAITER_COUNTER = itertools.count()
_OUTPUT_UNAVAILABLE = object()
_ERROR_OUTPUT_UNSET = object()
_IMMUTABLE_VALUE_TYPES = (type(None), bool, int, float, str, bytes)


_NO_DEFAULT = object()


class _Job:
    def __init__(self) -> None:
        self._cv = threading.Condition()
        self.done = False
        self.value: object = None
        self.error: str | None = None
        self._consumed = False
        self._waiters: dict[int, Callable[[], None]] = {}

    def register_waiter(
        self, waiter_id: int, callback: Callable[[], None]
    ) -> bool:
        with self._cv:
            if self.done:
                return False
            self._waiters[waiter_id] = callback
            return True

    def remove_waiter(self, waiter_id: int) -> None:
        with self._cv:
            self._waiters.pop(waiter_id, None)

    def _take_waiters_locked(self) -> list[Callable[[], None]]:
        callbacks = list(self._waiters.values())
        self._waiters.clear()
        return callbacks

    @staticmethod
    def _notify_callbacks(callbacks: list[Callable[[], None]]) -> None:
        for callback in callbacks:
            callback()

    def finish_value(self, value: object) -> None:
        with self._cv:
            if self.done:
                return
            self.done = True
            self.value = value
            callbacks = self._take_waiters_locked()
            self._cv.notify_all()
        self._notify_callbacks(callbacks)

    def finish_error(self, message: str) -> None:
        with self._cv:
            if self.done:
                return
            self.done = True
            self.error = message
            callbacks = self._take_waiters_locked()
            self._cv.notify_all()
        self._notify_callbacks(callbacks)

    def snapshot(self) -> tuple[bool, object, str | None]:
        with self._cv:
            return self.done, self.value, self.error

    def consume(self) -> bool:
        with self._cv:
            if self._consumed:
                return False
            self._consumed = True
            return True

    def wait(self) -> None:
        with self._cv:
            while not self.done:
                self._cv.wait()


@dataclass
class _CallableTemplate:
    node_id: str
    frozen: bool
    runtime: "_Runtime"
    scope: "_Scope"


@dataclass
class _QueuedCallable:
    template: _CallableTemplate
    snapshot: tuple[object, ...] | None
    job: _Job

    def owner_alive(self) -> bool:
        return self.template.runtime.alive


@dataclass(frozen=True, slots=True)
class _QueueSnapshot:
    state: str
    length: int
    revision: int
    closed: bool


class _Queue:
    def __init__(self, capacity: int = 64, *, on_full: str = "error") -> None:
        self.capacity = max(1, capacity)
        self.on_full = on_full
        self._lock = threading.Condition()
        self._items: deque[_QueuedCallable] = deque()
        self.closed = False
        self.revision = 0
        self._waiters: dict[int, Callable[[], None]] = {}

    def _prune_dead_locked(self) -> list[Callable[[], None]]:
        if not self._items:
            return []
        live = [item for item in self._items if item.owner_alive()]
        if len(live) == len(self._items):
            return []
        self._items = deque(live)
        return self._bump_locked()

    def _take_waiters_locked(self) -> list[Callable[[], None]]:
        callbacks = list(self._waiters.values())
        self._waiters.clear()
        return callbacks

    def _bump_locked(self) -> list[Callable[[], None]]:
        self.revision += 1
        callbacks = self._take_waiters_locked()
        self._lock.notify_all()
        return callbacks

    @staticmethod
    def _notify_callbacks(callbacks: list[Callable[[], None]]) -> None:
        for callback in callbacks:
            callback()

    def _state_locked(self) -> str:
        if self.closed:
            return "closed"
        if not self._items:
            return "empty"
        if len(self._items) >= self.capacity:
            return "full"
        return "partial"

    def _snapshot_locked(self) -> _QueueSnapshot:
        return _QueueSnapshot(
            state=self._state_locked(),
            length=len(self._items),
            revision=self.revision,
            closed=self.closed,
        )

    def add(self, item: _QueuedCallable) -> str | None:
        callbacks: list[Callable[[], None]] = []
        with self._lock:
            callbacks.extend(self._prune_dead_locked())
            if self.closed:
                error: str | None = "queue is closed"
            elif len(self._items) >= self.capacity:
                error = "queue is full"
            else:
                self._items.append(item)
                callbacks.extend(self._bump_locked())
                error = None
        self._notify_callbacks(callbacks)
        return error

    def pop(self) -> _QueuedCallable | None:
        callbacks: list[Callable[[], None]] = []
        with self._lock:
            callbacks.extend(self._prune_dead_locked())
            if self._items:
                item = self._items.popleft()
                callbacks.extend(self._bump_locked())
            else:
                item = None
        self._notify_callbacks(callbacks)
        return item

    def close(self) -> None:
        callbacks: list[Callable[[], None]] = []
        with self._lock:
            callbacks.extend(self._prune_dead_locked())
            if not self.closed:
                self.closed = True
                callbacks.extend(self._bump_locked())
        self._notify_callbacks(callbacks)

    def register_waiter(
        self,
        waiter_id: int,
        callback: Callable[[], None],
        *,
        for_space: bool = False,
    ) -> bool:
        callbacks: list[Callable[[], None]] = []
        with self._lock:
            callbacks.extend(self._prune_dead_locked())
            if for_space:
                ready = len(self._items) < self.capacity or self.closed
            else:
                ready = bool(self._items) or self.closed
            if ready:
                registered = False
            else:
                self._waiters[waiter_id] = callback
                registered = True
        self._notify_callbacks(callbacks)
        return registered

    def remove_waiter(self, waiter_id: int) -> None:
        with self._lock:
            self._waiters.pop(waiter_id, None)

    def snapshot(self) -> _QueueSnapshot:
        with self._lock:
            callbacks = self._prune_dead_locked()
            snapshot = self._snapshot_locked()
        self._notify_callbacks(callbacks)
        return snapshot

    def has_live_items(self) -> bool:
        return self.snapshot().length > 0

    def is_closed(self) -> bool:
        with self._lock:
            return self.closed

    def ready(self) -> bool:
        snapshot = self.snapshot()
        return snapshot.length > 0 or snapshot.closed

    def wait_ready(self) -> None:
        with self._lock:
            while True:
                callbacks = self._prune_dead_locked()
                if self._items or self.closed:
                    break
                self._lock.wait()
        self._notify_callbacks(callbacks)


class _ValueVariable:
    """Thread-safe mutable value slot for one graph activation."""

    def __init__(self, value: object, type_name: str) -> None:
        self.type_name = type_name
        self._lock = threading.Lock()
        self._value = copy.deepcopy(value)

    def get(self) -> object:
        with self._lock:
            return copy.deepcopy(self._value)

    def set(self, value: object) -> None:
        coerced = coerce_value_for_type(value, self.type_name)
        with self._lock:
            self._value = copy.deepcopy(coerced)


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
class _Suspension:
    kind: str  # "queue_wait", "queue_add", or "await"
    node_id: str
    scope: "_Scope"
    queue: "_Queue | None" = None
    job: "_Job | None" = None
    queued: "_QueuedCallable | None" = None


@dataclass(slots=True)
class _Waiter:
    id: int
    runtime: "_Runtime"
    suspension: _Suspension
    target: "_Queue | _Job"

    def notify(self) -> None:
        self.runtime._resume_waiter(self.id)

    def cancel(self) -> None:
        self.target.remove_waiter(self.id)


@dataclass(frozen=True, slots=True)
class _ExecutionOutcome:
    outputs: tuple[object, ...]
    exec_ports: tuple[int, ...]
    suspension: _Suspension | None = None


class _ReturnSignal(Exception):
    def __init__(self, values: tuple[object, ...]) -> None:
        super().__init__()
        self.values = values


@dataclass(slots=True)
class _IterationState:
    executed: set[str] = field(default_factory=set)


@dataclass(slots=True)
class _Scope:
    id: str
    kind: str  # "root", "branch", "sequence", or "iteration"
    parent: _Scope | None = None
    region_id: str | None = None
    branch_index: int | None = None
    iter_state: _IterationState = field(default_factory=_IterationState)
    values: dict[str, tuple[object, ...]] = field(default_factory=dict)
    versions: dict[str, int] = field(default_factory=dict)
    written: set[str] = field(default_factory=set)
    copy_memo: dict[int, tuple[object, object]] = field(default_factory=dict)
    pure_cache: dict[
        str, tuple[tuple[tuple[str, int], ...], tuple[object, ...]]
    ] = field(default_factory=dict)
    sealed: bool = False
    closed: bool = False


@dataclass
class _Region:
    id: str
    fork_node_id: str
    fork_node_name: str
    parent: _Scope
    branches: tuple[_Scope, ...]
    joined: bool = False


@dataclass
class _SequenceState:
    id: str
    node_id: str
    node_name: str
    parent: _Scope
    branches: tuple[_Scope, ...]
    current_index: int = 0
    done: bool = False


@dataclass
class _JoinState:
    arrivals: dict[int, _Scope] = field(default_factory=dict)


@dataclass(frozen=True, slots=True)
class _Task:
    node_id: str
    scope: _Scope
    suspension: _Suspension | None = None


class _RunBudget:
    """Shared execution limits/cancellation across a runtime and child graphs."""

    def __init__(
        self,
        *,
        max_steps: int | None = None,
        timeout_seconds: float | None = None,
        cancel_event: threading.Event | None = None,
    ) -> None:
        if max_steps is not None and max_steps < 1:
            raise ExecutionError("max_steps must be a positive integer")
        if timeout_seconds is not None and timeout_seconds <= 0:
            raise ExecutionError("timeout_seconds must be positive")
        self.max_steps = max_steps
        self.timeout_seconds = timeout_seconds
        self.cancel_event = cancel_event
        self.deadline = (
            time.monotonic() + timeout_seconds
            if timeout_seconds is not None
            else None
        )
        self._lock = threading.Lock()
        self.steps = 0

    def _check_locked(self) -> str | None:
        if self.cancel_event is not None and self.cancel_event.is_set():
            return "graph execution cancelled"
        if self.deadline is not None and time.monotonic() > self.deadline:
            return (
                "timeout: graph execution exceeded "
                f"{self.timeout_seconds:g} second(s)"
            )
        return None

    def start_task(self) -> str | None:
        with self._lock:
            error = self._check_locked()
            if error is not None:
                return error
            if self.max_steps is not None:
                self.steps += 1
                if self.steps > self.max_steps:
                    return (
                        "step limit exceeded: graph executed more than "
                        f"{self.max_steps} step(s)"
                    )
            return None

    def check_active(self) -> str | None:
        with self._lock:
            return self._check_locked()


@dataclass(frozen=True, slots=True)
class _ListenerTarget:
    graph: BoundGraph
    listener_id: str
    instance_path: str


class _SignalChannel:
    def __init__(self, signal_def: SignalDef) -> None:
        self.key = signal_def.key
        self.signal_def = signal_def
        self.name = signal_def.name
        self._lock = threading.Lock()
        self._listeners: dict[tuple[str, str], _ListenerTarget] = {}

    def register_listener(
        self, target: _ListenerTarget
    ) -> tuple[str, str]:
        slot = (target.instance_path, target.listener_id)
        with self._lock:
            self._listeners[slot] = target
        return slot

    def unregister_listener(self, slot: tuple[str, str], target: _ListenerTarget) -> None:
        with self._lock:
            if self._listeners.get(slot) is target:
                self._listeners.pop(slot, None)

    def snapshot_listeners(self) -> tuple[_ListenerTarget, ...]:
        with self._lock:
            return tuple(self._listeners.values())


class _SignalHub:
    def __init__(self) -> None:
        self._lock = threading.Lock()
        self._channels: dict[str, _SignalChannel] = {}

    def ensure_channel(self, signal_def: SignalDef) -> _SignalChannel:
        key = signal_def.key
        with self._lock:
            channel = self._channels.get(key)
            if channel is None:
                channel = _SignalChannel(signal_def)
                self._channels[key] = channel
            return channel

    def get_channel(self, key: str) -> _SignalChannel | None:
        with self._lock:
            return self._channels.get(key)


class _Runtime:
    def __init__(
        self,
        graph: BoundGraph,
        *,
        signal_hub: _SignalHub | None = None,
        instance_path: str = "root",
        entrypoint: str = "start",
        register_signals: bool = True,
        budget: _RunBudget | None = None,
        max_steps: int | None = None,
        timeout_seconds: float | None = None,
        cancel_event: threading.Event | None = None,
    ) -> None:
        self._graph = graph
        self._budget = budget if budget is not None else _RunBudget(
            max_steps=max_steps,
            timeout_seconds=timeout_seconds,
            cancel_event=cancel_event,
        )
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

        self._root_scope = _Scope(id="root", kind="root")
        self._join_states: dict[tuple[str, str | None], _JoinState] = {}
        self._regions: dict[str, _Region] = {}
        self._region_counter = 0
        self._sequences: dict[str, _SequenceState] = {}
        self._sequence_counter = 0
        self._context_counter = 0
        self._version_counter = 0
        self._branch_tails: dict[str, _Scope] = {}
        self._pending_by_scope: dict[str, int] = {}
        self._waiters: dict[int, _Waiter] = {}
        self._thread_local = threading.local()
        self._module_lock = threading.Lock()
        self.alive = True
        self._signal_hub = signal_hub if signal_hub is not None else _SignalHub()
        self._instance_path = instance_path
        self._entrypoint = entrypoint
        self._register_signals = register_signals
        self._registered_listeners: list[
            tuple[str, tuple[str, str], _ListenerTarget]
        ] = []
        self._child_counter = 0
        for signal_def in graph.local_signals:
            self._signal_hub.ensure_channel(signal_def)
        self._variables: dict[str, _Queue | _ValueVariable] = {}
        for variable in graph.variables:
            if variable.is_queue:
                self._variables[variable.name] = _Queue(
                    variable.capacity, on_full=variable.on_full
                )
            else:
                self._variables[variable.name] = _ValueVariable(
                    variable.initial_value, variable.type
                )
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
    # Execution contexts and value frames
    # ------------------------------------------------------------------

    def _prepare_execution_scope(self, node: BoundNode, scope: _Scope) -> _Scope:
        if self._was_executed_in_lineage(scope, node.id):
            scope = self._new_context("iteration", scope)
        with self._cv:
            scope.iter_state.executed.add(node.id)
        self._update_branch_tails(scope)
        return scope

    def _new_context(
        self,
        kind: str,
        parent: _Scope,
        *,
        region_id: str | None = None,
        branch_index: int | None = None,
    ) -> _Scope:
        with self._lock:
            self._context_counter += 1
            if kind == "iteration":
                parent.sealed = True
                iter_state = _IterationState()
            else:
                iter_state = parent.iter_state
            return _Scope(
                id=f"{kind}-{self._context_counter}",
                kind=kind,
                parent=parent,
                region_id=region_id,
                branch_index=branch_index,
                iter_state=iter_state,
            )

    @staticmethod
    def _is_opaque_handle(value: object) -> bool:
        return isinstance(
            value, (_Queue, _Job, _CallableTemplate, _QueuedCallable)
        )

    def _is_shareable_value(self, value: object) -> bool:
        return (
            isinstance(value, _IMMUTABLE_VALUE_TYPES)
            or value is _OUTPUT_UNAVAILABLE
            or value is _ERROR_OUTPUT_UNSET
            or self._is_opaque_handle(value)
        )

    def _copy_value_for_context_locked(self, scope: _Scope, value: object) -> object:
        if self._is_shareable_value(value):
            return value
        key = id(value)
        cached = scope.copy_memo.get(key)
        if cached is not None and cached[0] is value:
            return cached[1]
        try:
            cloned = copy.deepcopy(value)
        except Exception as exc:
            raise ExecutionError(
                f"cannot snapshot value for context '{scope.id}': "
                f"{type(exc).__name__}: {exc}"
            ) from exc
        scope.copy_memo[key] = (value, cloned)
        return cloned

    def _copy_outputs_for_context_locked(
        self, scope: _Scope, outputs: tuple[object, ...]
    ) -> tuple[object, ...]:
        return tuple(
            self._copy_value_for_context_locked(scope, value)
            for value in outputs
        )

    def _set_scope_values_locked(
        self,
        scope: _Scope,
        node_id: str,
        outputs: tuple[object, ...],
        *,
        written: bool,
    ) -> None:
        self._version_counter += 1
        scope.values[node_id] = outputs
        scope.versions[node_id] = self._version_counter
        if written:
            scope.written.add(node_id)

    def _find_owner_locked(
        self, node_id: str, scope: _Scope
    ) -> tuple[_Scope, tuple[object, ...]] | None:
        current: _Scope | None = scope
        while current is not None:
            if node_id in current.values:
                return current, current.values[node_id]
            current = current.parent
        return None

    @staticmethod
    def _is_ancestor_context(ancestor: _Scope, descendant: _Scope) -> bool:
        current: _Scope | None = descendant
        while current is not None:
            if current.id == ancestor.id:
                return True
            current = current.parent
        return False

    def _has_unclosed_branch_between(self, ancestor: _Scope, descendant: _Scope) -> bool:
        current: _Scope | None = descendant
        while current is not None and current.id != ancestor.id:
            if current.kind in ("branch", "sequence", "iteration") and not current.closed:
                return True
            current = current.parent
        return False

    def _materialize_read_locked(
        self,
        node_id: str,
        output_port: int,
        value: object,
        owner: _Scope,
        scope: _Scope,
    ) -> object:
        if owner.id == scope.id:
            return value
        if self._is_ancestor_context(owner, scope):
            outputs = owner.values[node_id]
            copied = self._copy_outputs_for_context_locked(scope, outputs)
            self._set_scope_values_locked(scope, node_id, copied, written=False)
            return copied[output_port]
        if self._is_ancestor_context(scope, owner):
            if self._has_unclosed_branch_between(scope, owner):
                raise ExecutionError(
                    f"data output {output_port} of node '{node_id}' belongs to "
                    "another active parallel branch and cannot be read until "
                    "the branches are joined"
                )
            outputs = owner.values[node_id]
            copied = self._copy_outputs_for_context_locked(scope, outputs)
            self._set_scope_values_locked(scope, node_id, copied, written=False)
            return copied[output_port]
        raise ExecutionError(
            f"data output {output_port} of node '{node_id}' belongs to another "
            "active parallel branch and cannot be read outside that branch"
        )

    def _nearest_branch_context(self, scope: _Scope) -> _Scope | None:
        current: _Scope | None = scope
        while current is not None:
            if current.kind == "branch":
                return current
            current = current.parent
        return None

    def _was_executed_in_lineage(self, scope: _Scope, node_id: str) -> bool:
        # Iteration state is shared by fork/sequence child contexts within one
        # iteration and replaced when a new iteration context is created.
        return node_id in scope.iter_state.executed

    def _update_branch_tails(self, scope: _Scope) -> None:
        current: _Scope | None = scope
        with self._cv:
            while current is not None:
                if current.kind in ("branch", "sequence"):
                    self._branch_tails[current.id] = scope
                current = current.parent

    def _effective_frames(
        self, root: _Scope, tail: _Scope, *, written_only: bool
    ) -> dict[str, tuple[object, ...]]:
        chain: list[_Scope] = []
        current: _Scope | None = tail
        while current is not None:
            chain.append(current)
            if current.id == root.id:
                break
            current = current.parent
        effective: dict[str, tuple[object, ...]] = {}
        for ctx in reversed(chain):
            node_ids = ctx.written if written_only else ctx.values.keys()
            for node_id in node_ids:
                effective[node_id] = ctx.values[node_id]
        return effective

    def _merge_written_into_parent_locked(
        self,
        parent: _Scope,
        branch_roots: list[_Scope],
        arrivals: list[_Scope],
        *,
        collision: bool,
    ) -> None:
        per_branch: list[dict[str, tuple[object, ...]]] = []
        seen: dict[str, _Scope] = {}
        for branch_root, arrival_ctx in zip(branch_roots, arrivals):
            writes = self._effective_frames(branch_root, arrival_ctx, written_only=True)
            if collision:
                for node_id in writes:
                    if node_id in seen and seen[node_id].id != branch_root.id:
                        raise ExecutionError(
                            f"node '{node_id}' was written in multiple parallel "
                            f"branches of fork node '{branch_root.region_id}'"
                        )
                    seen[node_id] = branch_root
            per_branch.append(writes)
        for writes in per_branch:
            for node_id, outputs in writes.items():
                copied = self._copy_outputs_for_context_locked(parent, outputs)
                self._set_scope_values_locked(parent, node_id, copied, written=True)

    def _push_read_tracker(self) -> set[tuple[str, str]]:
        stack = getattr(self._thread_local, "read_stack", None)
        if stack is None:
            stack = []
            self._thread_local.read_stack = stack
        tracker: set[tuple[str, str]] = set()
        stack.append(tracker)
        return tracker

    def _pop_read_tracker(self) -> set[tuple[str, str]]:
        stack = getattr(self._thread_local, "read_stack", None)
        if not stack:
            return set()
        return stack.pop()

    def _record_read(self, scope: _Scope, node_id: str) -> None:
        stack = getattr(self._thread_local, "read_stack", None)
        if not stack:
            return
        key = (scope.id, node_id)
        for tracker in stack:
            tracker.add(key)

    def _bump_read_dependencies(self, exec_scope: _Scope, reads: set[tuple[str, str]]) -> None:
        if not reads:
            return
        with self._cv:
            for scope_id, node_id in reads:
                if scope_id != exec_scope.id:
                    continue
                outputs = exec_scope.values.get(node_id)
                if outputs is None:
                    continue
                if any(not self._is_shareable_value(value) for value in outputs):
                    self._version_counter += 1
                    exec_scope.versions[node_id] = self._version_counter

    def _resolve_pure_outputs(
        self, node: BoundNode, scope: _Scope
    ) -> tuple[object, ...]:
        with self._cv:
            cached = scope.pure_cache.get(node.id)
            if cached is not None:
                deps, outputs = cached
                if all(scope.versions.get(dep_id, 0) == version for dep_id, version in deps):
                    for dep_id, _version in deps:
                        self._record_read(scope, dep_id)
                    return outputs
        stack = self._pure_stack()
        if node.id in stack:
            start_index = stack.index(node.id)
            chain = stack[start_index:] + [node.id]
            labels = " -> ".join(self._node_label(self._nodes[nid]) for nid in chain)
            raise ExecutionError(f"pure data cycle detected: {labels}")
        stack.append(node.id)
        tracker = self._push_read_tracker()
        try:
            outcome = self._execute_node(node, scope)
        finally:
            self._pop_read_tracker()
            stack.pop()
        if all(self._is_shareable_value(value) for value in outcome.outputs):
            deps = tuple(
                sorted(
                    (dep_id, scope.versions.get(dep_id, 0))
                    for scope_id, dep_id in tracker
                    if scope_id == scope.id
                )
            )
            with self._cv:
                scope.pure_cache[node.id] = (deps, outcome.outputs)
        return outcome.outputs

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
                        self._emit_token(wire.target_node_id, wire.target_port, self._root_scope)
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
            self._set_scope_values_locked(self._root_scope, start.id, tuple(cache), written=False)

    def _return_output_names(self) -> tuple[str, ...]:
        return_nodes = self._graph.return_nodes
        if not return_nodes:
            return ()
        bindings = sorted(return_nodes[0].data_inputs, key=lambda binding: binding.ordinal)
        return tuple(binding.name for binding in bindings)

    def _needs_worker_pool(self) -> bool:
        if not any(node.is_fork for node in self._graph.nodes):
            return False
        # Builtin-only fork branches can run on the cooperative inline
        # scheduler; script and graph nodes may block or need real parallelism.
        return any(node.definition is not None for node in self._graph.nodes)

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

    def _deadlock_message_locked(self) -> str:
        waiting: list[str] = []
        for waiter in self._waiters.values():
            node = self._nodes.get(waiter.suspension.node_id)
            if node is not None:
                waiting.append(self._node_label(node))
            else:
                waiting.append(waiter.suspension.node_id)
        detail = ", ".join(sorted(waiting)) if waiting else "unknown activation"
        return (
            f"deadlock: {len(self._waiters)} activation(s) suspended waiting "
            f"with no runnable work ({detail})"
        )

    def _run_scheduler_inline(self) -> None:
        while True:
            with self._cv:
                if self._terminal_kind is not None:
                    self._task_queue.clear()
                    self._active = 0
                    break
                if not self._task_queue:
                    if self._waiters:
                        self._set_failure_locked(
                            ExecutionError(self._deadlock_message_locked())
                        )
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
                self._cv.wait(timeout=0.05)
                if self._terminal_kind is None:
                    budget_error = self._budget.check_active()
                    if budget_error is not None:
                        self._set_failure_locked(ExecutionError(budget_error))
            if self._terminal_kind is None and self._waiters:
                self._set_failure_locked(
                    ExecutionError(self._deadlock_message_locked())
                )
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

    def _resume_waiter(self, waiter_id: int) -> None:
        with self._cv:
            waiter = self._waiters.pop(waiter_id, None)
            if waiter is None or self._terminal_kind is not None:
                return
            suspension = waiter.suspension
            self._task_queue.append(
                _Task(suspension.node_id, suspension.scope, suspension)
            )
            self._active += 1
            self._cv.notify_all()

    def _park_suspension(self, suspension: _Suspension) -> str:
        """Register a waiter; returns 'parked', 'ready', or 'cancelled'."""
        with self._cv:
            if self._terminal_kind is not None:
                return "cancelled"
            waiter_id = next(_WAITER_COUNTER)
            if suspension.queue is not None:
                target: _Queue | _Job = suspension.queue
            elif suspension.job is not None:
                target = suspension.job
            else:
                raise ExecutionError("suspension has no wait target")
            waiter = _Waiter(waiter_id, self, suspension, target)
            if isinstance(target, _Queue):
                registered = target.register_waiter(
                    waiter_id,
                    waiter.notify,
                    for_space=suspension.kind == "queue_add",
                )
            else:
                registered = target.register_waiter(waiter_id, waiter.notify)
            if not registered:
                return "ready"
            self._waiters[waiter_id] = waiter
            return "parked"

    def _shutdown_waiters(self) -> None:
        with self._cv:
            waiters = list(self._waiters.values())
            self._waiters.clear()
        for waiter in waiters:
            waiter.cancel()
        self.alive = False

    def _enqueue_task_locked(self, task: _Task) -> None:
        if self._terminal_kind is not None:
            return
        self._task_queue.append(task)
        self._add_pending_scope_locked(task.scope)
        self._active += 1
        self._cv.notify_all()

    @staticmethod
    def _scope_chain(scope: _Scope):
        current: _Scope | None = scope
        while current is not None:
            yield current
            current = current.parent

    def _add_pending_scope_locked(self, scope: _Scope) -> None:
        for item in self._scope_chain(scope):
            self._pending_by_scope[item.id] = self._pending_by_scope.get(item.id, 0) + 1

    def _release_task_scope_locked(self, scope: _Scope) -> None:
        for item in self._scope_chain(scope):
            current = self._pending_by_scope.get(item.id, 0)
            if current <= 0:
                continue
            count = current - 1
            if count <= 0:
                self._pending_by_scope[item.id] = 0
                if item.kind == "sequence" and item.region_id in self._sequences:
                    sequence = self._sequences.get(item.region_id)
                    assert sequence is not None
                    if (
                        not sequence.done
                        and sequence.current_index == item.branch_index
                    ):
                        self._finish_sequence_branch_locked(sequence, item.branch_index)
            else:
                self._pending_by_scope[item.id] = count

    def _launch_sequence_branch_locked(self, sequence: _SequenceState, index: int) -> None:
        if self._terminal_kind is not None or sequence.done:
            return
        if index >= len(sequence.branches):
            sequence.done = True
            self._sequences.pop(sequence.id, None)
            return
        sequence.current_index = index
        branch_scope = sequence.branches[index]
        wire = self._exec_output_wires.get((sequence.node_id, index))
        if wire is None:
            self._finish_sequence_branch_locked(sequence, index)
            return
        self._emit_token(wire.target_node_id, wire.target_port, branch_scope)

    def _finish_sequence_branch_locked(self, sequence: _SequenceState, index: int) -> None:
        if sequence.done or sequence.current_index != index:
            return
        branch_root = sequence.branches[index]
        tail = self._branch_tails.get(branch_root.id, branch_root)
        values = self._effective_frames(branch_root, tail, written_only=False)
        for node_id, outputs in values.items():
            copied = self._copy_outputs_for_context_locked(sequence.parent, outputs)
            self._set_scope_values_locked(
                sequence.parent, node_id, copied, written=True
            )
        self._branch_tails.pop(branch_root.id, None)
        branch_root.closed = True
        next_index = index + 1
        if next_index >= len(sequence.branches):
            sequence.done = True
            self._sequences.pop(sequence.id, None)
            return
        self._launch_sequence_branch_locked(sequence, next_index)

    def _execute_sequence(self, node: BoundNode, scope: _Scope) -> None:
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
                self._sequence_counter += 1
                sequence_id = f"sequence-{self._sequence_counter}"
                branches = tuple(
                    _Scope(
                        id=f"{sequence_id}:{index}",
                        kind="sequence",
                        parent=scope,
                        region_id=sequence_id,
                        branch_index=index,
                        iter_state=scope.iter_state,
                    )
                    for index in range(len(node.exec_outputs))
                )
                sequence = _SequenceState(
                    id=sequence_id,
                    node_id=node.id,
                    node_name=node.name,
                    parent=scope,
                    branches=branches,
                )
                self._sequences[sequence_id] = sequence
                self._launch_sequence_branch_locked(sequence, 0)
            except ExecutionError as exc:
                self._set_failure_locked(exc)

    def _resume_suspension(self, suspension: _Suspension) -> _ExecutionOutcome:
        node = self._nodes.get(suspension.node_id)
        if node is None:
            raise ExecutionError(
                f"resumed activation references unknown node '{suspension.node_id}'"
            )
        if suspension.kind == "queue_wait":
            queue = suspension.queue
            if queue is None:
                raise ExecutionError("queue_wait suspension has no queue")
            snapshot = queue.snapshot()
            if snapshot.length == 0 and not snapshot.closed:
                return _ExecutionOutcome(
                    outputs=(), exec_ports=(), suspension=suspension
                )
            outputs = (snapshot.state, snapshot.length, snapshot.revision)
            self._append_record(
                ExecutionRecord(
                    node_id=node.id,
                    node_name=node.name,
                    inputs=(),
                    outputs=outputs,
                )
            )
            return _ExecutionOutcome(outputs=outputs, exec_ports=(0,))
        if suspension.kind == "queue_add":
            queue = suspension.queue
            queued = suspension.queued
            if queue is None or queued is None:
                raise ExecutionError("queue_add suspension is missing queue/item")
            snapshot = queue.snapshot()
            if snapshot.closed:
                return self._queue_add_failure(node, queued.job, "queue is closed")
            if snapshot.length >= queue.capacity:
                if queue.on_full == "wait":
                    return _ExecutionOutcome(
                        outputs=(), exec_ports=(), suspension=suspension
                    )
                return self._queue_add_failure(node, queued.job, "queue is full")
            error = queue.add(queued)
            if error is not None:
                if error == "queue is full" and queue.on_full == "wait":
                    return _ExecutionOutcome(
                        outputs=(), exec_ports=(), suspension=suspension
                    )
                return self._queue_add_failure(node, queued.job, error)
            outputs = self._build_output_cache(
                node, (queued.job,), _ERROR_OUTPUT_UNSET
            )
            self._append_record(
                ExecutionRecord(
                    node_id=node.id,
                    node_name=node.name,
                    inputs=(),
                    outputs=(queued.job,),
                )
            )
            return _ExecutionOutcome(outputs=outputs, exec_ports=(0,))
        if suspension.kind == "await":
            job = suspension.job
            if job is None:
                raise ExecutionError("await suspension has no job")
            done, value, error = job.snapshot()
            if not done:
                return _ExecutionOutcome(
                    outputs=(), exec_ports=(), suspension=suspension
                )
            if error is not None:
                self._append_record(
                    ExecutionRecord(
                        node_id=node.id,
                        node_name=node.name,
                        inputs=(),
                        outputs=(),
                        error=error,
                    )
                )
                return _ExecutionOutcome(
                    outputs=(None, error),
                    exec_ports=(1,),
                )
            self._append_record(
                ExecutionRecord(
                    node_id=node.id,
                    node_name=node.name,
                    inputs=(),
                    outputs=(value,),
                )
            )
            return _ExecutionOutcome(
                outputs=(value, None),
                exec_ports=(0,),
            )
        raise ExecutionError(f"unknown suspension kind '{suspension.kind}'")

    def _execute_task(self, task: _Task) -> None:
        with self._cv:
            budget_error = self._budget.start_task()
            if budget_error is not None:
                self._set_failure_locked(ExecutionError(budget_error))
            if self._terminal_kind is not None:
                self._active -= 1
                try:
                    self._release_task_scope_locked(task.scope)
                except ExecutionError as exc:
                    self._set_failure_locked(exc)
                self._cv.notify_all()
                return
        parked = False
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
            if task.suspension is None:
                exec_scope = self._prepare_execution_scope(node, task.scope)
            else:
                exec_scope = task.suspension.scope
            if task.suspension is None and node.is_fork:
                self._execute_fork(node, exec_scope)
            elif task.suspension is None and node.is_sequence:
                self._execute_sequence(node, exec_scope)
            elif task.suspension is None and node.is_join:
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
                    exec_scope,
                )
            else:
                if node.is_return and task.suspension is None:
                    with self._cv:
                        active_regions = any(
                            not region.joined for region in self._regions.values()
                        )
                    if active_regions:
                        raise ExecutionError(
                            "return is not allowed while a parallel branch is active; "
                            "join the parallel branches before returning"
                        )
                current_suspension = task.suspension
                outcome: _ExecutionOutcome | None = None
                while True:
                    tracker = self._push_read_tracker()
                    try:
                        if current_suspension is not None:
                            outcome = self._resume_suspension(current_suspension)
                        else:
                            outcome = self._execute_node(node, exec_scope)
                    except _ReturnSignal as signal:
                        with self._cv:
                            if self._terminal_kind is None:
                                self._terminal_kind = "return"
                                self._terminal_return = signal.values
                        return
                    finally:
                        reads = self._pop_read_tracker()
                    self._bump_read_dependencies(exec_scope, reads)
                    if outcome.suspension is None:
                        break
                    state = self._park_suspension(outcome.suspension)
                    if state == "parked":
                        parked = True
                        return
                    if state == "cancelled":
                        return
                    current_suspension = outcome.suspension
                assert outcome is not None
                with self._cv:
                    budget_error = self._budget.check_active()
                    if budget_error is not None:
                        self._set_failure_locked(ExecutionError(budget_error))
                    if self._terminal_kind is not None:
                        return
                    self._set_scope_values_locked(
                        exec_scope, node.id, outcome.outputs, written=True
                    )
                self._dispatch_exec(node, outcome.exec_ports, exec_scope)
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
                if not parked:
                    try:
                        self._release_task_scope_locked(task.scope)
                    except ExecutionError as exc:
                        self._set_failure_locked(exc)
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
        branch_count = len(node.exec_outputs)
        branches = tuple(
            _Scope(
                id=f"{region_id}:{index}",
                kind="branch",
                parent=scope,
                region_id=region_id,
                branch_index=index,
                iter_state=scope.iter_state,
            )
            for index in range(branch_count)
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
            branch_scope = self._nearest_branch_context(scope)
            region_id = (
                branch_scope.region_id
                if branch_scope is not None and branch_scope.kind == "branch"
                else None
            )
            key = (target.id, region_id)
            state = self._join_states.setdefault(key, _JoinState())
            if target_port in state.arrivals:
                raise ExecutionError(
                    f"join node '{target.id}' ({target.name}) received more than one "
                    f"token on exec input port {target_port}"
                )
            state.arrivals[target_port] = scope
            if len(state.arrivals) == len(target.exec_inputs):
                resolved_scope = self._resolve_join_locked(target, state, region_id)
                self._join_states.pop(key, None)
                self._enqueue_task_locked(_Task(target.id, resolved_scope))
            return

        self._enqueue_task_locked(_Task(target.id, scope))

    def _resolve_join_locked(
        self, node: BoundNode, state: _JoinState, region_id: str | None
    ) -> _Scope:
        expected = len(node.exec_inputs)
        arrival_contexts = list(state.arrivals.values())
        if len(arrival_contexts) != expected:
            raise ExecutionError(
                f"join node '{node.id}' ({node.name}) must receive {expected} "
                "branch tokens"
            )
        branch_contexts = [self._nearest_branch_context(ctx) for ctx in arrival_contexts]
        if any(ctx is None or ctx.kind != "branch" for ctx in branch_contexts):
            raise ExecutionError(
                f"join node '{node.id}' ({node.name}) must combine tokens from "
                "parallel branches"
            )
        branch_map: dict[str, _Scope] = {}
        for branch_ctx, arrival_ctx in zip(branch_contexts, arrival_contexts):
            assert branch_ctx is not None
            if branch_ctx.region_id != region_id:
                raise ExecutionError(
                    f"join node '{node.id}' ({node.name}) combines tokens from different "
                    "forks; use the matching fork and join pair"
                )
            branch_map[branch_ctx.id] = arrival_ctx
        region = self._regions.get(region_id)
        if region is None:
            raise ExecutionError(
                f"join node '{node.id}' ({node.name}) has no matching parallel region"
            )
        if region.joined:
            raise ExecutionError(
                f"parallel region from fork '{region.fork_node_id}' was already joined"
            )
        expected_ids = {branch.id for branch in region.branches}
        if set(branch_map) != expected_ids:
            raise ExecutionError(
                f"join node '{node.id}' ({node.name}) must receive one token from "
                "each branch of the matching fork"
            )
        branch_indices = {branch.branch_index for branch in region.branches}
        if None in branch_indices or len(branch_indices) != len(region.branches):
            raise ExecutionError(
                f"parallel region from fork '{region.fork_node_id}' has invalid "
                "branch scopes"
            )
        region.joined = True
        arrivals = [branch_map[branch.id] for branch in region.branches]
        self._merge_written_into_parent_locked(
            region.parent, list(region.branches), arrivals, collision=True
        )
        for branch in region.branches:
            branch.closed = True
            self._branch_tails.pop(branch.id, None)
        self._regions.pop(region_id, None)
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
                for (node_id, _region_id), state in self._join_states.items()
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

    def _enter_signal_activation(self) -> None:
        if not self._register_signals:
            return
        for node in self._graph.nodes:
            if (
                node.is_listener
                and node.signal_key
                and not node.signal_unresolved
            ):
                channel = self._signal_hub.get_channel(node.signal_key)
                if channel is None:
                    continue
                target = _ListenerTarget(
                    graph=self._graph,
                    listener_id=node.id,
                    instance_path=self._instance_path,
                )
                slot = channel.register_listener(target)
                self._registered_listeners.append(
                    (node.signal_key, slot, target)
                )

    def _exit_signal_activation(self) -> None:
        for key, slot, target in self._registered_listeners:
            channel = self._signal_hub.get_channel(key)
            if channel is not None:
                channel.unregister_listener(slot, target)
        self._registered_listeners.clear()

    def _child_instance_path(self, node_id: str) -> str:
        with self._lock:
            self._child_counter += 1
            serial = self._child_counter
        return f"{self._instance_path}/{node_id}:{serial}"

    def run(self, inputs: tuple[object, ...] = ()) -> RunResult:
        self._enter_signal_activation()
        try:
            if inputs:
                self._seed_start_inputs(inputs)
            self._trigger_start()
            self._run_scheduler()
        finally:
            self._exit_signal_activation()
            self._shutdown_waiters()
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
        self._enter_signal_activation()
        try:
            self._seed_start_inputs(start_values)
            self._trigger_start()
            self._run_scheduler()
        finally:
            self._exit_signal_activation()
            self._shutdown_waiters()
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

    def _execute_listener(self, node: BoundNode, scope: _Scope) -> _ExecutionOutcome:
        with self._cv:
            found = self._find_owner_locked(node.id, scope)
            values = tuple(found[1]) if found is not None else ()
        self._append_record(
            ExecutionRecord(
                node_id=node.id,
                node_name=node.name,
                inputs=values,
                outputs=values,
            )
        )
        return _ExecutionOutcome(
            outputs=values,
            exec_ports=tuple(binding.ordinal for binding in node.normal_exec_outputs),
        )

    def _snapshot_event_payload(self, payload: object) -> object:
        return self._snapshot_value(payload)

    def _run_event_listener(
        self, listener_id: str, payload: object
    ) -> tuple[ExecutionRecord, ...]:
        return self._run_event_instance(
            self._graph, listener_id, (payload,), self._instance_path + f"/legacy:{listener_id}"
        )

    def _run_event_instance(
        self,
        graph: BoundGraph,
        listener_id: str,
        values: tuple[object, ...],
        instance_path: str,
    ) -> tuple[ExecutionRecord, ...]:
        runtime = _Runtime(
            graph,
            signal_hub=self._signal_hub,
            instance_path=instance_path,
            entrypoint="listener",
            register_signals=False,
            budget=self._budget,
        )
        try:
            return runtime.run_event(listener_id, values)
        except ExecutionError as exc:
            exc.records = tuple(runtime._records) + tuple(exc.records)
            raise

    def _run_listener_target(
        self,
        target: _ListenerTarget,
        values: tuple[object, ...],
    ) -> tuple[ExecutionRecord, ...]:
        return self._run_event_instance(
            target.graph,
            target.listener_id,
            values,
            target.instance_path,
        )

    def _dispatch_listener_targets(
        self,
        node: BoundNode,
        targets: list[tuple[str, object]],
    ) -> None:
        if not targets:
            return
        if node.event_mode == "parallel" and len(targets) > 1:
            from concurrent.futures import ThreadPoolExecutor

            records_by_listener: list[tuple[ExecutionRecord, ...]] = []
            first_error: ExecutionError | None = None
            with ThreadPoolExecutor(max_workers=len(targets)) as pool:
                futures = [
                    pool.submit(self._run_event_listener, listener_id, payload)
                    for listener_id, payload in targets
                ]
                for future in futures:
                    try:
                        records_by_listener.append(future.result())
                    except ExecutionError as exc:
                        if first_error is None:
                            first_error = exc
                        records_by_listener.append(tuple(exc.records))
            for records in records_by_listener:
                with self._lock:
                    self._records.extend(records)
            if first_error is not None:
                raise first_error
            return
        for listener_id, payload in targets:
            records = self._run_event_listener(listener_id, payload)
            with self._lock:
                self._records.extend(records)

    def _resolve_signal_values(
        self, node: BoundNode, scope: _Scope
    ) -> tuple[object, ...]:
        bindings = sorted(node.data_inputs, key=lambda binding: binding.ordinal)
        values: list[object] = []
        for binding in bindings:
            if (node.id, binding.ordinal) in self._data_input_wires:
                values.append(self._resolve_input(node, binding.ordinal, scope))
                continue
            if (
                len(bindings) == 1
                and binding.name == "payload"
                and binding.type.strip() == "any"
            ):
                values.append(None)
                continue
            raise ExecutionError(
                f"signal output '{binding.name}' of node '{node.id}' "
                f"({node.name}) is required on firing"
            )
        return tuple(values)

    def _dispatch_signal_values(
        self,
        node: BoundNode,
        targets: tuple[_ListenerTarget, ...],
        values: tuple[object, ...],
    ) -> None:
        if not targets:
            return
        snapshots = [
            tuple(self._snapshot_value(value) for value in values)
            for _ in targets
        ]
        if node.event_mode == "parallel" and len(targets) > 1:
            from concurrent.futures import ThreadPoolExecutor

            records_by_listener: list[tuple[ExecutionRecord, ...]] = []
            first_error: ExecutionError | None = None
            with ThreadPoolExecutor(max_workers=len(targets)) as pool:
                futures = [
                    pool.submit(self._run_listener_target, target, snapshot)
                    for target, snapshot in zip(targets, snapshots)
                ]
                for future in futures:
                    try:
                        records_by_listener.append(future.result())
                    except ExecutionError as exc:
                        if first_error is None:
                            first_error = exc
                        records_by_listener.append(tuple(exc.records))
            for records in records_by_listener:
                with self._lock:
                    self._records.extend(records)
            if first_error is not None:
                raise first_error
            return
        for target, snapshot in zip(targets, snapshots):
            records = self._run_listener_target(target, snapshot)
            with self._lock:
                self._records.extend(records)

    def _execute_emit(
        self, node: BoundNode, scope: _Scope
    ) -> _ExecutionOutcome:
        values = self._resolve_signal_values(node, scope)
        if node.signal_unresolved or (
            node.signal_key is None and node.signal_id is not None
        ):
            raise ExecutionError(
                f"unresolved signal '{node.event_name or node.signal_id}' on emit "
                f"node '{node.id}' ({node.name}) cannot be fired in this activation"
            )
        if node.signal_key is not None:
            self._append_record(
                ExecutionRecord(
                    node_id=node.id,
                    node_name=node.name,
                    inputs=values,
                    outputs=(),
                )
            )
            channel = self._signal_hub.get_channel(node.signal_key)
            if channel is None:
                raise ExecutionError(
                    f"signal '{node.event_name or node.signal_key}' on emit node "
                    f"'{node.id}' ({node.name}) is not registered in this activation scope"
                )
            targets = channel.snapshot_listeners()
            self._dispatch_signal_values(node, targets, values)
            return _ExecutionOutcome(outputs=(), exec_ports=(0,))
        # Legacy manually-built BoundGraph fallback: dispatch to same-graph listener ids.
        payload = values[0] if values else None
        self._append_record(
            ExecutionRecord(
                node_id=node.id,
                node_name=node.name,
                inputs=values,
                outputs=(),
            )
        )
        legacy_targets: list[tuple[str, object]] = [
            (listener_id, self._snapshot_event_payload(payload))
            for listener_id in node.event_listeners
        ]
        if legacy_targets:
            self._dispatch_listener_targets(node, legacy_targets)
        return _ExecutionOutcome(outputs=(), exec_ports=(0,))

    def run_event(
        self, listener_id: str, values: tuple[object, ...] | object = ()
    ) -> tuple[ExecutionRecord, ...]:
        listener = self._nodes.get(listener_id)
        if listener is None or not listener.is_listener:
            raise ExecutionError(f"unknown event listener node '{listener_id}'")
        if not isinstance(values, tuple):
            values = (values,)
        if len(values) != len(listener.data_outputs):
            raise ExecutionError(
                f"signal listener node '{listener_id}' expects "
                f"{len(listener.data_outputs)} output value(s) but got {len(values)}"
            )
        with self._cv:
            self._set_scope_values_locked(
                self._root_scope, listener_id, tuple(values), written=False
            )
            self._enqueue_task_locked(_Task(listener_id, self._root_scope))
        try:
            self._run_scheduler()
        finally:
            self._shutdown_waiters()
        with self._cv:
            kind = self._terminal_kind
            error = self._terminal_error
            records = tuple(self._records)
        if kind == "error" and error is not None:
            raise error
        return records

    def _execute_node(self, node: BoundNode, scope: _Scope) -> _ExecutionOutcome:
        if node.is_start:
            raise ExecutionError("built-in start node has no implementation")
        if node.is_listener:
            return self._execute_listener(node, scope)
        if node.is_emit:
            return self._execute_emit(node, scope)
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
        if node.is_var:
            variable = self._variables.get(node.variable_name or "")
            if variable is None:
                raise ExecutionError(
                    f"graph variable '{node.variable_name or ''}' is not available"
                )
            value = variable if isinstance(variable, _Queue) else variable.get()
            self._append_record(ExecutionRecord(node.id, node.name, inputs=(), outputs=(value,)))
            return _ExecutionOutcome(outputs=(value,), exec_ports=())
        if node.is_var_set:
            return self._execute_var_set(node, scope)
        if node.is_break_tuple:
            tuple_binding = next((b for b in node.data_inputs if b.name == "tuple"), None)
            if tuple_binding is None:
                raise ExecutionError(f"break_tuple node '{node.id}' needs a 'tuple' input")
            value = self._resolve_input(node, tuple_binding.ordinal, scope)
            if not isinstance(value, (list, tuple)):
                raise ExecutionError(
                    f"break_tuple node '{node.id}' expected a tuple/list, got {type(value).__name__}"
                )
            expected = len(node.data_outputs)
            if len(value) < expected:
                raise ExecutionError(
                    f"break_tuple node '{node.id}' expected at least {expected} values, got {len(value)}"
                )
            outputs = tuple(value[index] for index in range(expected))
            self._append_record(ExecutionRecord(node.id, node.name, inputs=(value,), outputs=outputs))
            return _ExecutionOutcome(outputs=outputs, exec_ports=())
        if node.is_queue_add:
            return self._execute_queue_add(node, scope)
        if node.is_queue_pop:
            return self._execute_queue_pop(node, scope)
        if node.is_queue_close:
            return self._execute_queue_close(node, scope)
        if node.is_queue_wait:
            return self._execute_queue_wait(node, scope)
        if node.is_activation:
            return self._execute_activation(node, scope)
        if node.is_callable_runner:
            return self._execute_callable_runner(node, scope)
        if node.is_await:
            return self._execute_await(node, scope)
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

    def _named_input_binding(self, node: BoundNode, name: str) -> DataPinBinding:
        binding = next((b for b in node.data_inputs if b.name == name), None)
        if binding is None:
            raise ExecutionError(
                f"node '{node.id}' ({node.name}) is missing required input '{name}'"
            )
        return binding

    def _resolve_named(self, node: BoundNode, name: str, scope: _Scope) -> object:
        binding = self._named_input_binding(node, name)
        return self._resolve_input(node, binding.ordinal, scope)

    def _require_queue(self, node: BoundNode, scope: _Scope) -> _Queue:
        queue = self._resolve_named(node, "queue", scope)
        if not isinstance(queue, _Queue):
            raise ExecutionError(
                f"node '{node.id}' ({node.name}) expected a queue reference"
            )
        return queue

    def _snapshot_value(self, value: object) -> object:
        if self._is_shareable_value(value):
            return value
        try:
            return copy.deepcopy(value)
        except Exception as exc:
            raise ExecutionError(
                f"cannot snapshot value: {type(exc).__name__}: {exc}"
            ) from exc

    def _snapshot_callable_inputs(self, template: _CallableTemplate) -> tuple[object, ...]:
        target = self._nodes.get(template.node_id)
        if target is None:
            raise ExecutionError(f"callable target node '{template.node_id}' is missing")
        bindings = sorted(target.data_inputs, key=lambda b: b.ordinal)
        values: list[object] = []
        for binding in bindings:
            if (target.id, binding.ordinal) in self._data_input_wires:
                value = self._resolve_input(target, binding.ordinal, template.scope)
            elif binding.has_default:
                value = binding.default
            else:
                raise ExecutionError(
                    f"callable input '{binding.name}' of node '{target.id}' is not connected and has no default"
                )
            values.append(self._snapshot_value(value))
        return tuple(values)

    def _invoke_callable_target(self, target_id: str, values: tuple[object, ...]) -> tuple[object, ...]:
        target = self._nodes.get(target_id)
        if target is None:
            raise ExecutionError(f"callable target node '{target_id}' is missing")
        if target.definition is None or target.definition.kind.value == "builtin":
            raise ExecutionError(f"node '{target_id}' ({target.name}) is not callable")
        if target.is_graph:
            if target.subgraph is None:
                raise ExecutionError(f"graph callable node '{target.id}' has no resolved inner graph")
            outputs = _Runtime(
                target.subgraph,
                signal_hub=self._signal_hub,
                instance_path=self._child_instance_path(target.id),
                entrypoint=self._entrypoint,
                budget=self._budget,
            ).run_subgraph(values)
        else:
            outputs = self._invoke_script_node(target, values)
        self._append_record(ExecutionRecord(target.id, target.name, inputs=values, outputs=outputs))
        return outputs

    def _queue_error_exec_port(self, node: BoundNode, default: int = 1) -> int:
        error_binding = node.error_exec_output
        if error_binding is not None:
            return error_binding.ordinal
        exec_ports = [binding.ordinal for binding in node.exec_outputs]
        return default if default in exec_ports else (exec_ports[-1] if exec_ports else default)

    def _queue_add_failure(
        self, node: BoundNode, job: _Job | None, message: str
    ) -> _ExecutionOutcome:
        if job is not None:
            job.finish_error(message)
        cached = self._build_output_cache(node, None, message)
        self._append_record(
            ExecutionRecord(node.id, node.name, inputs=(), outputs=(), error=message)
        )
        return _ExecutionOutcome(
            outputs=cached,
            exec_ports=(self._queue_error_exec_port(node),),
        )

    def _execute_var_set(self, node: BoundNode, scope: _Scope) -> _ExecutionOutcome:
        variable = self._variables.get(node.variable_name or "")
        if variable is None:
            raise ExecutionError(
                f"graph variable '{node.variable_name or ''}' is not available"
            )
        if not isinstance(variable, _ValueVariable):
            raise ExecutionError(
                f"var_set node '{node.id}' cannot set queue variable "
                f"'{node.variable_name or ''}'; use queue nodes instead"
            )
        value = self._resolve_named(node, "value", scope)
        try:
            variable.set(value)
        except Exception as exc:
            raise ExecutionError(
                f"var_set node '{node.id}' cannot set variable "
                f"'{node.variable_name or ''}': {exc}"
            ) from exc
        self._append_record(
            ExecutionRecord(node.id, node.name, inputs=(value,), outputs=())
        )
        return _ExecutionOutcome(outputs=(), exec_ports=(0,))

    def _execute_queue_add(self, node: BoundNode, scope: _Scope) -> _ExecutionOutcome:
        queue = self._require_queue(node, scope)
        callable_value = self._resolve_named(node, "callable", scope)
        if not isinstance(callable_value, _CallableTemplate):
            raise ExecutionError(f"queue_add node '{node.id}' expected a callable reference")
        job = _Job()
        snapshot: tuple[object, ...] | None = None
        try:
            if callable_value.frozen:
                snapshot = callable_value.runtime._snapshot_callable_inputs(callable_value)
        except ExecutionError as exc:
            return self._queue_add_failure(node, job, str(exc))
        queued = _QueuedCallable(template=callable_value, snapshot=snapshot, job=job)
        error = queue.add(queued)
        if error == "queue is full" and queue.on_full == "wait":
            return _ExecutionOutcome(
                outputs=(),
                exec_ports=(),
                suspension=_Suspension(
                    "queue_add", node.id, scope, queue=queue, job=job, queued=queued
                ),
            )
        if error is not None:
            return self._queue_add_failure(node, job, error)
        outputs = self._build_output_cache(node, (job,), _ERROR_OUTPUT_UNSET)
        self._append_record(ExecutionRecord(node.id, node.name, inputs=(), outputs=(job,)))
        return _ExecutionOutcome(outputs=outputs, exec_ports=(0,))

    def _execute_queue_pop(self, node: BoundNode, scope: _Scope) -> _ExecutionOutcome:
        queue = self._require_queue(node, scope)
        item = queue.pop()
        if item is None:
            message = "queue is empty"
            cached = self._build_output_cache(node, None, message)
            self._append_record(ExecutionRecord(node.id, node.name, inputs=(), outputs=(), error=message))
            return _ExecutionOutcome(
                outputs=cached,
                exec_ports=(self._queue_error_exec_port(node),),
            )
        outputs = self._build_output_cache(node, (item,), _ERROR_OUTPUT_UNSET)
        self._append_record(ExecutionRecord(node.id, node.name, inputs=(), outputs=(item,)))
        return _ExecutionOutcome(outputs=outputs, exec_ports=(0,))

    def _execute_queue_close(self, node: BoundNode, scope: _Scope) -> _ExecutionOutcome:
        queue = self._require_queue(node, scope)
        queue.close()
        self._append_record(ExecutionRecord(node.id, node.name, inputs=(), outputs=()))
        return _ExecutionOutcome(outputs=(), exec_ports=(0,))

    def _execute_queue_wait(self, node: BoundNode, scope: _Scope) -> _ExecutionOutcome:
        queue = self._require_queue(node, scope)
        snapshot = queue.snapshot()
        if snapshot.length == 0 and not snapshot.closed:
            return _ExecutionOutcome(
                outputs=(),
                exec_ports=(),
                suspension=_Suspension(
                    "queue_wait", node.id, scope, queue=queue
                ),
            )
        outputs = (snapshot.state, snapshot.length, snapshot.revision)
        self._append_record(
            ExecutionRecord(node.id, node.name, inputs=(), outputs=outputs)
        )
        return _ExecutionOutcome(outputs=outputs, exec_ports=(0,))

    def _execute_activation(self, node: BoundNode, scope: _Scope) -> _ExecutionOutcome:
        queue = self._require_queue(node, scope)
        snapshot = queue.snapshot()
        if snapshot.length > 0:
            port = 0
        elif snapshot.closed:
            port = 2
        else:
            port = 1
        outputs = (snapshot.state, snapshot.length, snapshot.revision)
        self._append_record(
            ExecutionRecord(node.id, node.name, inputs=(), outputs=outputs)
        )
        return _ExecutionOutcome(outputs=outputs, exec_ports=(port,))

    def _execute_callable_runner(self, node: BoundNode, scope: _Scope) -> _ExecutionOutcome:
        item = self._resolve_named(node, "callable", scope)
        if not isinstance(item, _QueuedCallable):
            raise ExecutionError(f"callable_runner node '{node.id}' expected a queued callable")
        if not item.owner_alive():
            item.job.finish_error("owner graph is no longer alive")
            self._append_record(ExecutionRecord(node.id, node.name, inputs=(), outputs=(), error="owner graph is dead"))
            return _ExecutionOutcome(outputs=(), exec_ports=(0,))
        try:
            values = item.snapshot if item.snapshot is not None else item.template.runtime._snapshot_callable_inputs(item.template)
            assert values is not None
            outputs = item.template.runtime._invoke_callable_target(item.template.node_id, values)
            result = [self._snapshot_value(value) for value in outputs]
            item.job.finish_value(result)
            self._append_record(ExecutionRecord(node.id, node.name, inputs=(), outputs=(tuple(result),)))
        except Exception as exc:
            message = f"{type(exc).__name__}: {exc}"
            item.job.finish_error(message)
            self._append_record(ExecutionRecord(node.id, node.name, inputs=(), outputs=(), error=message))
        return _ExecutionOutcome(outputs=(), exec_ports=(0,))

    def _execute_await(self, node: BoundNode, scope: _Scope) -> _ExecutionOutcome:
        job = self._resolve_named(node, "job", scope)
        if not isinstance(job, _Job):
            raise ExecutionError(f"await node '{node.id}' expected a job handle")
        if not job.consume():
            raise ExecutionError(
                f"await node '{node.id}' cannot consume a job handle that was "
                "already awaited; a job may be awaited at most once"
            )
        done, value, error = job.snapshot()
        if not done:
            return _ExecutionOutcome(
                outputs=(),
                exec_ports=(),
                suspension=_Suspension("await", node.id, scope, job=job),
            )
        if error is not None:
            self._append_record(ExecutionRecord(node.id, node.name, inputs=(), outputs=(), error=error))
            return _ExecutionOutcome(outputs=(None, error), exec_ports=(1,))
        self._append_record(ExecutionRecord(node.id, node.name, inputs=(), outputs=(value,)))
        return _ExecutionOutcome(outputs=(value, None), exec_ports=(0,))

    def _invoke_script_node(
        self, node: BoundNode, inputs: tuple[object, ...]
    ) -> tuple[object, ...]:
        definition = node.definition
        assert definition is not None
        if any(self._is_opaque_handle(value) for value in inputs):
            raise ExecutionError(
                f"node '{node.id}' ({node.name}) cannot receive resource handle "
                "values across a script boundary"
            )
        if definition.language == "rust":
            outputs = invoke_rust_node(definition, inputs, node_id=node.id)
        else:
            function = self._load_function(node)
            result = function(*inputs)
            outputs = self._normalize_outputs(node, result)
        if any(self._is_opaque_handle(value) for value in outputs):
            raise ExecutionError(
                f"node '{node.id}' ({node.name}) cannot return resource handle "
                "values across a script boundary"
            )
        return outputs

    def _execute_subgraph(
        self, node: BoundNode, inputs: tuple[object, ...]
    ) -> tuple[object, ...]:
        subgraph = node.subgraph
        if subgraph is None:
            raise ExecutionError(
                f"graph node '{node.id}' ({node.name}) has no resolved inner graph"
            )
        return _Runtime(
            subgraph,
            signal_hub=self._signal_hub,
            instance_path=self._child_instance_path(node.id),
            entrypoint=self._entrypoint,
            budget=self._budget,
        ).run_subgraph(inputs)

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
            if binding is not None and binding.has_default:
                return self._snapshot_value(binding.default)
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
        if output.is_callable_ref:
            return _CallableTemplate(
                node_id=node.id,
                frozen=node.callable_frozen,
                runtime=self,
                scope=scope,
            )
        if self._has_exec_pins(node):
            with self._cv:
                found = self._find_owner_locked(node_id, scope)
                if found is None:
                    if node.is_listener and self._entrypoint == "start":
                        raise ExecutionError(
                            f"dependency error: start activation cannot read signal "
                            f"output '{output.name}' of listen node '{node.id}' "
                            f"({node.name}) from the listener entrypoint"
                        )
                    if node.is_start and self._entrypoint == "listener":
                        raise ExecutionError(
                            f"dependency error: listener activation cannot read graph "
                            f"input '{output.name}' of start node '{node.id}' "
                            f"({node.name}) from the start entrypoint"
                        )
                    if node.is_start:
                        raise ExecutionError(
                            f"graph input '{output.name}' of built-in start node "
                            f"'{node.id}' was requested but no value was supplied"
                        )
                    raise ExecutionError(
                        f"data output '{output.name}' of node '{node.id}' ({node.name}) "
                        "was requested before the node was triggered"
                    )
                owner, cached = found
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
                value = self._materialize_read_locked(
                    node_id, output_port, value, owner, scope
                )
                self._record_read(scope, node_id)
                return value

        values = self._resolve_pure_outputs(node, scope)
        return values[output_port]

    def _pure_stack(self) -> list[str]:
        stack = getattr(self._thread_local, "pure_stack", None)
        if stack is None:
            stack = []
            self._thread_local.pure_stack = stack
        return stack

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


def run_graph(
    graph: BoundGraph,
    inputs: tuple[object, ...] = (),
    *,
    max_steps: int | None = None,
    timeout_seconds: float | None = None,
    cancel_event: threading.Event | None = None,
) -> RunResult:
    """Execute a validated graph with optional start inputs and run limits."""
    runtime = _Runtime(
        graph,
        max_steps=max_steps,
        timeout_seconds=timeout_seconds,
        cancel_event=cancel_event,
    )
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
