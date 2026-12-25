"""Stateless graph interpreter and orchestrator state.

Node code is invoked only through :mod:`saber_foundry.execution.node_runtime`.
The interpreter owns control-flow tokens, explicit graph variables, queues,
jobs, queues' callable targets, signal channels, budgets, and records.  Node
outputs are latest-value slots for one activation; graph cycles re-trigger
nodes against those slots rather than maintaining historical node frames.
"""

from __future__ import annotations

import copy
import itertools
import threading
import time
from collections import deque
from concurrent.futures import ThreadPoolExecutor
from contextlib import contextmanager
from dataclasses import dataclass, field, replace
from typing import Any, Callable

from ..bind import BindError, BoundGraph, BoundNode, BoundWire, parse_literal_value
from ..canonical import CanonicalError, coerce_canonical_value
from ..extract import PinKind
from ..signals import SignalDef
from ..types import TypeParseError, parse_type
from ..variables import GraphVariable, coerce_value_for_type
from .node_runtime import (
    NodeCompileError,
    NodeInvocationError,
    NodePayloadError,
    NodeSetupError,
    invoke_script_node,
)


class StatelessExecutionError(Exception):
    """Graph-level stateless execution failure."""

    def __init__(
        self,
        message: str,
        *,
        node_id: str | None = None,
        node_name: str | None = None,
        original_type: str | None = None,
        traceback_text: str | None = None,
        records: tuple["StatelessExecutionRecord", ...] = (),
    ) -> None:
        super().__init__(message)
        self.message = message
        self.node_id = node_id
        self.node_name = node_name
        self.original_type = original_type
        self.traceback_text = traceback_text
        self.records = records


@dataclass(frozen=True, slots=True)
class StatelessExecutionRecord:
    node_id: str
    node_name: str
    inputs: tuple[object, ...]
    outputs: tuple[object, ...]
    error: str | None = None
    sequence: int = 0
    duration_ms: float = 0.0
    context: str = ""


@dataclass(frozen=True, slots=True)
class ExecutionTraceEvent:
    sequence: int
    kind: str
    elapsed_ms: float
    node_id: str | None = None
    node_name: str | None = None
    context: str | None = None
    duration_ms: float | None = None
    inputs: tuple[object, ...] = ()
    outputs: tuple[object, ...] = ()
    error: str | None = None
    details: dict[str, object] = field(default_factory=dict)


TraceCallback = Callable[[ExecutionTraceEvent], None]


@dataclass(frozen=True, slots=True)
class StatelessRunResult:
    output_names: tuple[str, ...]
    outputs: tuple[object, ...]
    records: tuple[StatelessExecutionRecord, ...]


class _Unavailable:
    pass


_UNAVAILABLE = _Unavailable()


class _ReturnTriggered(Exception):
    def __init__(self, names: tuple[str, ...], values: tuple[object, ...]) -> None:
        super().__init__("return")
        self.names = names
        self.values = values


class _ExecutionContext:
    """Budgets shared by one activation tree and all worker threads."""

    def __init__(
        self,
        *,
        max_steps: int | None = None,
        timeout_seconds: float | None = None,
        cancel_event: threading.Event | None = None,
    ) -> None:
        self._lock = threading.Lock()
        self._max_steps = max_steps
        self._timeout_seconds = timeout_seconds
        self._deadline = (
            time.monotonic() + timeout_seconds
            if timeout_seconds is not None
            else None
        )
        self._cancel = cancel_event or threading.Event()
        self._steps = 0

    def _check_cancel_and_timeout(self) -> None:
        if self._cancel.is_set():
            raise StatelessExecutionError("graph execution cancelled")
        if self._deadline is not None and time.monotonic() > self._deadline:
            raise StatelessExecutionError(
                f"graph execution timed out after {self._timeout_seconds:g}s"
            )

    def check_active(self) -> None:
        with self._lock:
            self._check_cancel_and_timeout()

    def step(self) -> None:
        with self._lock:
            self._check_cancel_and_timeout()
            self._steps += 1
            if self._max_steps is not None and self._steps > self._max_steps:
                raise StatelessExecutionError(
                    "step limit exceeded: graph executed more than "
                    f"{self._max_steps} step(s)"
                )

    def wait_slice(self) -> float:
        with self._lock:
            if self._deadline is None:
                return 0.05
            remaining = self._deadline - time.monotonic()
            return max(0.001, min(remaining, 0.05))


class _TraceSession:
    """Run-wide record sequencing, node spans, and optional trace callback."""

    def __init__(self, callback: TraceCallback | None = None) -> None:
        self._callback = callback
        self._lock = threading.Lock()
        self._record_sequence = 0
        self._event_sequence = 0
        self._started = time.perf_counter()
        self._local = threading.local()

    def next_record_sequence(self) -> int:
        with self._lock:
            self._record_sequence += 1
            return self._record_sequence

    def elapsed_ms(self) -> float:
        return max(0.0, (time.perf_counter() - self._started) * 1000.0)

    def emit(
        self,
        kind: str,
        *,
        context: str,
        node_id: str | None = None,
        node_name: str | None = None,
        duration_ms: float | None = None,
        inputs: tuple[object, ...] = (),
        outputs: tuple[object, ...] = (),
        error: str | None = None,
        details: dict[str, object] | None = None,
    ) -> None:
        callback = self._callback
        if callback is None:
            return
        with self._lock:
            self._event_sequence += 1
            event = ExecutionTraceEvent(
                sequence=self._event_sequence,
                kind=kind,
                elapsed_ms=max(
                    0.0, (time.perf_counter() - self._started) * 1000.0
                ),
                node_id=node_id,
                node_name=node_name,
                context=context,
                duration_ms=duration_ms,
                inputs=inputs,
                outputs=outputs,
                error=error,
                details=dict(details) if details else {},
            )
            try:
                callback(event)
            except Exception:
                # Observers are diagnostics; they must never break graph runs.
                pass

    def _spans(self) -> list[dict[str, Any]]:
        stack = getattr(self._local, "spans", None)
        if stack is None:
            stack = []
            self._local.spans = stack
        return stack

    def push_span(
        self, activation_id: int, node_id: str, node_name: str
    ) -> dict[str, Any]:
        span = {
            "activation_id": activation_id,
            "node_id": node_id,
            "node_name": node_name,
            "started": time.perf_counter(),
            "recorded": False,
        }
        self._spans().append(span)
        return span

    def active_span(
        self, activation_id: int, node_id: str
    ) -> dict[str, Any] | None:
        for span in reversed(self._spans()):
            if (
                span["activation_id"] == activation_id
                and span["node_id"] == node_id
            ):
                return span
        return None

    def pop_span(self, span: dict[str, Any]) -> None:
        stack = self._spans()
        for index in range(len(stack) - 1, -1, -1):
            if stack[index] is span:
                del stack[index]
                return


@dataclass(frozen=True, slots=True)
class _QueueSnapshot:
    state: str
    length: int
    revision: int
    closed: bool


class _Job:
    def __init__(self) -> None:
        self._cv = threading.Condition()
        self.done = False
        self.value: object = None
        self.error: str | None = None
        self._consumed = False

    def consume(self) -> bool:
        with self._cv:
            if self._consumed:
                return False
            self._consumed = True
            return True

    def finish_value(self, value: object) -> None:
        with self._cv:
            if self.done:
                return
            self.done = True
            self.value = value
            self._cv.notify_all()

    def finish_error(self, message: str) -> None:
        with self._cv:
            if self.done:
                return
            self.done = True
            self.error = message
            self._cv.notify_all()

    def is_done(self) -> bool:
        with self._cv:
            return self.done

    def wait(self, context: _ExecutionContext) -> tuple[bool, object, str | None]:
        while True:
            with self._cv:
                if self.done:
                    return True, self.value, self.error
            context.check_active()
            with self._cv:
                self._cv.wait(timeout=context.wait_slice())


class _CallableRef:
    def __init__(self, target_id: str, activation: "_GraphActivation") -> None:
        self.target_id = target_id
        self.activation = activation


class _QueuedCallable:
    def __init__(
        self,
        target_id: str,
        inputs: tuple[object, ...],
        job: _Job,
        activation: "_GraphActivation",
    ) -> None:
        self.target_id = target_id
        self.inputs = inputs
        self.job = job
        self.activation = activation


class _Queue:
    def __init__(self, capacity: int = 64, *, on_full: str = "error") -> None:
        self.capacity = max(1, capacity)
        self.on_full = on_full
        self._cv = threading.Condition()
        self._items: deque[_QueuedCallable] = deque()
        self.closed = False
        self.revision = 0

    def _state_locked(self) -> str:
        if self.closed:
            return "closed"
        if not self._items:
            return "empty"
        if len(self._items) >= self.capacity:
            return "full"
        return "partial"

    def snapshot(self) -> _QueueSnapshot:
        with self._cv:
            return _QueueSnapshot(
                state=self._state_locked(),
                length=len(self._items),
                revision=self.revision,
                closed=self.closed,
            )

    def add(
        self, item: _QueuedCallable, context: _ExecutionContext
    ) -> str | None:
        while True:
            with self._cv:
                if self.closed:
                    return "queue is closed"
                if len(self._items) < self.capacity:
                    self._items.append(item)
                    self.revision += 1
                    self._cv.notify_all()
                    return None
                if self.on_full != "wait":
                    return "queue is full"
            context.check_active()
            with self._cv:
                self._cv.wait(timeout=context.wait_slice())

    def pop(self) -> _QueuedCallable | None:
        with self._cv:
            if not self._items:
                return None
            item = self._items.popleft()
            self.revision += 1
            self._cv.notify_all()
            return item

    def close(self) -> None:
        with self._cv:
            if not self.closed:
                self.closed = True
                self.revision += 1
                self._cv.notify_all()

    def wait_nonempty(self, context: _ExecutionContext) -> _QueueSnapshot:
        while True:
            snapshot = self.snapshot()
            if snapshot.length > 0 or snapshot.closed:
                return snapshot
            context.check_active()
            with self._cv:
                if self.closed or self._items:
                    continue
                self._cv.wait(timeout=context.wait_slice())


class _ValueVariable:
    def __init__(self, variable: GraphVariable) -> None:
        self.type_name = variable.type
        self._lock = threading.Lock()
        self._value = copy.deepcopy(variable.initial_value)

    def get(self) -> object:
        with self._lock:
            return copy.deepcopy(self._value)

    def set(self, value: object) -> None:
        coerced = coerce_value_for_type(value, self.type_name)
        with self._lock:
            self._value = copy.deepcopy(coerced)


@dataclass(frozen=True, slots=True)
class _ListenerTarget:
    graph: BoundGraph
    listener_id: str
    instance_path: str


class _SignalChannel:
    def __init__(self, signal_def: SignalDef) -> None:
        self.signal_def = signal_def
        self.key = signal_def.key
        self._lock = threading.Lock()
        self._listeners: dict[tuple[str, str], _ListenerTarget] = {}

    def register(self, target: _ListenerTarget) -> tuple[str, str]:
        slot = (target.instance_path, target.listener_id)
        with self._lock:
            self._listeners[slot] = target
        return slot

    def unregister(self, slot: tuple[str, str], target: _ListenerTarget) -> None:
        with self._lock:
            if self._listeners.get(slot) is target:
                self._listeners.pop(slot, None)

    def snapshot(self) -> tuple[_ListenerTarget, ...]:
        with self._lock:
            return tuple(self._listeners.values())


class _SignalHub:
    def __init__(self) -> None:
        self._lock = threading.Lock()
        self._channels: dict[str, _SignalChannel] = {}

    def ensure(self, signal_def: SignalDef) -> _SignalChannel:
        with self._lock:
            channel = self._channels.get(signal_def.key)
            if channel is None:
                channel = _SignalChannel(signal_def)
                self._channels[signal_def.key] = channel
            return channel

    def get(self, key: str) -> _SignalChannel | None:
        with self._lock:
            return self._channels.get(key)


@dataclass(frozen=True, slots=True)
class _Token:
    node_id: str
    input_port: int


@dataclass(frozen=True, slots=True)
class _TokenContext:
    region_id: str | None = None


class _ForkRegion:
    def __init__(
        self,
        region_id: str,
        fork_node: BoundNode,
        parent_context: _TokenContext,
        expected_branches: int,
    ) -> None:
        self.id = region_id
        self.fork_node = fork_node
        self.parent_context = parent_context
        self.expected_branches = expected_branches
        self.lock = threading.Lock()
        self.arrivals: dict[str, dict[int, _TokenContext]] = {}
        self.errors: list[StatelessExecutionError] = []
        self.terminal_return: _ReturnTriggered | None = None

    def arrive(self, join_id: str, port: int, ctx: _TokenContext) -> None:
        with self.lock:
            ports = self.arrivals.setdefault(join_id, {})
            if port in ports:
                raise StatelessExecutionError(
                    f"join node '{join_id}' received more than one token on exec "
                    f"input port {port}"
                )
            ports[port] = ctx


class _GraphActivation:
    def __init__(
        self,
        graph: BoundGraph,
        *,
        context: _ExecutionContext,
        signal_hub: _SignalHub,
        session: _TraceSession,
        instance_path: str = "root",
        entrypoint: str = "start",
        register_signals: bool = True,
    ) -> None:
        self.graph = graph
        self.context = context
        self.signal_hub = signal_hub
        self._session = session
        self.instance_path = instance_path
        self.entrypoint = entrypoint
        self.register_signals = register_signals
        self._nodes: dict[str, BoundNode] = {node.id: node for node in graph.nodes}
        self._data_input_wires: dict[tuple[str, int], BoundWire] = {}
        self._exec_output_wires: dict[tuple[str, int], BoundWire] = {}
        self._outputs: dict[str, tuple[object, ...]] = {}
        self._state_lock = threading.RLock()
        self._records: list[StatelessExecutionRecord] = []
        self._records_lock = threading.Lock()
        self._node_invocations: dict[str, int] = {}
        self._node_invocations_lock = threading.Lock()
        self._variables: dict[str, _ValueVariable | _Queue] = {}
        for variable in graph.variables:
            if variable.is_queue:
                self._variables[variable.name] = _Queue(
                    variable.capacity, on_full=variable.on_full
                )
            else:
                self._variables[variable.name] = _ValueVariable(variable)
        self._listener_registrations: list[
            tuple[str, tuple[str, str], _ListenerTarget]
        ] = []
        self._region_counter = itertools.count(1)
        self._child_counter = itertools.count(1)
        self._terminal_return: _ReturnTriggered | None = None
        self._terminal_lock = threading.Lock()
        self._index_wires()

    def _index_wires(self) -> None:
        for wire in self.graph.wires:
            source = self._nodes.get(wire.source_node_id)
            target = self._nodes.get(wire.target_node_id)
            if source is None or target is None:
                raise StatelessExecutionError(
                    f"wire '{wire.id}' references an unknown node"
                )
            if wire.kind is PinKind.DATA:
                if not 0 <= wire.source_port < len(source.data_outputs):
                    raise StatelessExecutionError(
                        f"wire '{wire.id}' references missing data output port "
                        f"{wire.source_port} on node '{source.id}'"
                    )
                if not 0 <= wire.target_port < len(target.data_inputs):
                    raise StatelessExecutionError(
                        f"wire '{wire.id}' references missing data input port "
                        f"{wire.target_port} on node '{target.id}'"
                    )
                key = (target.id, wire.target_port)
                if key in self._data_input_wires:
                    raise StatelessExecutionError(
                        f"data input port {wire.target_port} on node '{target.id}' "
                        "is connected by multiple wires"
                    )
                self._data_input_wires[key] = wire
            elif wire.kind is PinKind.EXEC:
                if not 0 <= wire.source_port < len(source.exec_outputs):
                    raise StatelessExecutionError(
                        f"wire '{wire.id}' references missing exec output port "
                        f"{wire.source_port} on node '{source.id}'"
                    )
                if not 0 <= wire.target_port < len(target.exec_inputs):
                    raise StatelessExecutionError(
                        f"wire '{wire.id}' references missing exec input port "
                        f"{wire.target_port} on node '{target.id}'"
                    )
                key = (source.id, wire.source_port)
                if key in self._exec_output_wires:
                    raise StatelessExecutionError(
                        f"exec output port {wire.source_port} on node '{source.id}' "
                        "is connected by multiple wires"
                    )
                self._exec_output_wires[key] = wire
            else:
                raise StatelessExecutionError(
                    f"wire '{wire.id}' has unsupported kind '{wire.kind}'"
                )

    # ------------------------------------------------------------------
    # Records / values / variables
    # ------------------------------------------------------------------

    def _next_node_invocation(self, node_id: str) -> int:
        with self._node_invocations_lock:
            count = self._node_invocations.get(node_id, 0) + 1
            self._node_invocations[node_id] = count
            return count

    def _emit_edge_event(
        self,
        node: BoundNode,
        wire: BoundWire,
        token_context: _TokenContext | None = None,
    ) -> None:
        self._session.emit(
            "edge_fired",
            context=self.instance_path,
            node_id=node.id,
            node_name=node.name,
            details={
                "wireId": wire.id,
                "sourceNodeId": wire.source_node_id,
                "sourcePort": wire.source_port,
                "targetNodeId": wire.target_node_id,
                "targetPort": wire.target_port,
                "regionId": token_context.region_id if token_context else None,
            },
        )

    def _queue_name(self, queue: "_Queue") -> str | None:
        for name, variable in self._variables.items():
            if variable is queue:
                return name
        return None

    def _queue_details(
        self, queue: "_Queue", action: str, *, error: str | None = None
    ) -> dict[str, object]:
        snapshot = queue.snapshot()
        return {
            "queueName": self._queue_name(queue),
            "action": action,
            "state": snapshot.state,
            "length": snapshot.length,
            "revision": snapshot.revision,
            "capacity": queue.capacity,
            "onFull": queue.on_full,
            "closed": snapshot.closed,
            "error": error,
        }

    def _record(self, record: StatelessExecutionRecord) -> None:
        span = self._session.active_span(id(self), record.node_id)
        if span is None:
            invocation = self._next_node_invocation(record.node_id)
            details: dict[str, object] = {"invocation": invocation}
            self._session.emit(
                "node_started",
                context=self.instance_path,
                node_id=record.node_id,
                node_name=record.node_name,
                details=details,
            )
            duration_ms = 0.0
        else:
            invocation = int(span["invocation"])
            details = {"invocation": invocation}
            duration_ms = max(
                0.0, (time.perf_counter() - span["started"]) * 1000.0
            )
            span["recorded"] = True
        stamped = replace(
            record,
            sequence=self._session.next_record_sequence(),
            duration_ms=duration_ms,
            context=self.instance_path,
        )
        with self._records_lock:
            self._records.append(stamped)
        self._session.emit(
            "node_failed" if stamped.error else "node_finished",
            context=self.instance_path,
            node_id=stamped.node_id,
            node_name=stamped.node_name,
            duration_ms=duration_ms,
            inputs=stamped.inputs,
            outputs=stamped.outputs,
            error=stamped.error,
            details=details,
        )

    @contextmanager
    def _trace_node(self, node: BoundNode):
        invocation = self._next_node_invocation(node.id)
        if invocation > 1:
            self._session.emit(
                "loop_iteration",
                context=self.instance_path,
                node_id=node.id,
                node_name=node.name,
                details={"invocation": invocation},
            )
        span = self._session.push_span(id(self), node.id, node.name)
        span["invocation"] = invocation
        details: dict[str, object] = {"invocation": invocation}
        self._session.emit(
            "node_started",
            context=self.instance_path,
            node_id=node.id,
            node_name=node.name,
            details=details,
        )
        try:
            yield
        except _ReturnTriggered as returned:
            if not span["recorded"]:
                span["recorded"] = True
                self._session.emit(
                    "node_finished",
                    context=self.instance_path,
                    node_id=node.id,
                    node_name=node.name,
                    duration_ms=max(
                        0.0, (time.perf_counter() - span["started"]) * 1000.0
                    ),
                    outputs=tuple(returned.values),
                    details=details,
                )
            raise
        except Exception as exc:
            if not span["recorded"]:
                span["recorded"] = True
                self._session.emit(
                    "node_failed",
                    context=self.instance_path,
                    node_id=node.id,
                    node_name=node.name,
                    duration_ms=max(
                        0.0, (time.perf_counter() - span["started"]) * 1000.0
                    ),
                    error=str(exc),
                    details=details,
                )
            raise
        finally:
            self._session.pop_span(span)

    def _records_snapshot(self) -> tuple[StatelessExecutionRecord, ...]:
        with self._records_lock:
            return tuple(self._records)

    def _append_records(self, records: tuple[StatelessExecutionRecord, ...]) -> None:
        with self._records_lock:
            self._records.extend(records)

    def _outputs_snapshot(self) -> dict[str, tuple[object, ...]]:
        with self._state_lock:
            return dict(self._outputs)

    def _stored_output(self, node_id: str, port: int) -> object | None:
        with self._state_lock:
            outputs = self._outputs.get(node_id)
            if outputs is None:
                return None
            if port >= len(outputs) or outputs[port] is _UNAVAILABLE:
                return None
            return outputs[port]

    def _has_output(self, node_id: str) -> bool:
        with self._state_lock:
            return node_id in self._outputs

    def _store_outputs(
        self,
        node: BoundNode,
        normal_outputs: tuple[object, ...] | None,
        error_value: object = _UNAVAILABLE,
    ) -> None:
        cache: list[object] = [_UNAVAILABLE] * len(node.data_outputs)
        normal_bindings = sorted(node.normal_data_outputs, key=lambda b: b.ordinal)
        if normal_outputs is not None:
            if len(normal_outputs) != len(normal_bindings):
                raise StatelessExecutionError(
                    f"node '{node.id}' ({node.name}) produced {len(normal_outputs)} "
                    f"normal output(s) but has {len(normal_bindings)} normal output pin(s)",
                    node_id=node.id,
                    node_name=node.name,
                )
            for binding, value in zip(normal_bindings, normal_outputs):
                if not 0 <= binding.ordinal < len(cache):
                    raise StatelessExecutionError(
                        f"data output pin '{binding.pin_id}' on node '{node.id}' has "
                        f"invalid port ordinal {binding.ordinal}",
                        node_id=node.id,
                        node_name=node.name,
                    )
                cache[binding.ordinal] = value
        error_binding = node.error_output
        if error_binding is not None:
            if not 0 <= error_binding.ordinal < len(cache):
                raise StatelessExecutionError(
                    f"error output pin '{error_binding.pin_id}' on node '{node.id}' "
                    f"has invalid port ordinal {error_binding.ordinal}",
                    node_id=node.id,
                    node_name=node.name,
                )
            cache[error_binding.ordinal] = error_value
        with self._state_lock:
            self._outputs[node.id] = tuple(cache)

    def _store_direct_outputs(self, node_id: str, values: tuple[object, ...]) -> None:
        with self._state_lock:
            self._outputs[node_id] = values

    def _find_binding(self, bindings: tuple[Any, ...], ordinal: int) -> Any | None:
        for binding in bindings:
            if getattr(binding, "ordinal", None) == ordinal:
                return binding
        return None

    def _coerce_boundary_value(
        self,
        value: object,
        type_name: str,
        *,
        node: BoundNode,
        path: str,
    ) -> object:
        try:
            parsed = parse_type(type_name.strip() or "any")
        except TypeParseError as exc:
            raise StatelessExecutionError(
                f"{path} has invalid canonical type '{type_name}': {exc}",
                node_id=node.id,
                node_name=node.name,
            ) from exc
        if parsed.is_resource or parsed.contains_resource:
            return value
        try:
            return coerce_canonical_value(
                value, parsed, source="python", path=path
            )
        except CanonicalError as exc:
            raise StatelessExecutionError(
                str(exc),
                node_id=node.id,
                node_name=node.name,
                original_type=exc.exception_type,
            ) from exc

    def _default_for_binding(self, node: BoundNode, binding: Any) -> object:
        type_name = getattr(binding, "type", "any")
        try:
            parsed = parse_type(type_name.strip() or "any")
        except TypeParseError as exc:
            raise StatelessExecutionError(
                f"input '{binding.name}' of node '{node.id}' ({node.name}) has "
                f"invalid canonical type '{type_name}': {exc}",
                node_id=node.id,
                node_name=node.name,
            ) from exc
        if parsed.is_resource or parsed.contains_resource:
            raise StatelessExecutionError(
                f"default for input '{binding.name}' of node '{node.id}' "
                f"({node.name}) is not allowed on resource-typed pins",
                node_id=node.id,
                node_name=node.name,
            )
        return self._coerce_boundary_value(
            getattr(binding, "default", None),
            type_name,
            node=node,
            path=f"default for input '{binding.name}' of node '{node.id}'",
        )

    def _resolve_input(self, node: BoundNode, port: int) -> object:
        wire = self._data_input_wires.get((node.id, port))
        if wire is None:
            binding = self._find_binding(node.data_inputs, port)
            if binding is not None and getattr(binding, "has_default", False):
                return self._default_for_binding(node, binding)
            name = (
                getattr(binding, "name", None)
                if binding is not None
                else str(port)
            )
            raise StatelessExecutionError(
                f"data input '{name}' of node '{node.id}' ({node.name}) is not connected",
                node_id=node.id,
                node_name=node.name,
            )
        value = self._resolve_output(wire.source_node_id, wire.source_port)
        self._session.emit(
            "data_delivered",
            context=self.instance_path,
            node_id=node.id,
            node_name=node.name,
            inputs=(value,),
            details={
                "wireId": wire.id,
                "sourceNodeId": wire.source_node_id,
                "sourcePort": wire.source_port,
                "targetNodeId": node.id,
                "targetPort": port,
            },
        )
        return value

    def _resolve_named(self, node: BoundNode, name: str) -> object:
        binding = next((b for b in node.data_inputs if b.name == name), None)
        if binding is None:
            raise StatelessExecutionError(
                f"node '{node.id}' ({node.name}) is missing required input '{name}'",
                node_id=node.id,
                node_name=node.name,
            )
        return self._resolve_input(node, binding.ordinal)

    def _resolve_output(self, source_id: str, port: int) -> object:
        source = self._nodes.get(source_id)
        if source is None:
            raise StatelessExecutionError(
                f"wire reads output of unknown node '{source_id}'"
            )
        if not 0 <= port < len(source.data_outputs):
            raise StatelessExecutionError(
                f"node '{source.id}' ({source.name}) has no data output port {port}"
            )
        output_binding = source.data_outputs[port]
        if getattr(output_binding, "is_callable_ref", False):
            return _CallableRef(source_id, self)
        pure_source = self._is_pure_source(source)
        if not pure_source and self._has_output(source_id):
            with self._state_lock:
                outputs = self._outputs.get(source_id)
            if outputs is not None and outputs[port] is not _UNAVAILABLE:
                return outputs[port]
            raise StatelessExecutionError(
                f"data output '{source.data_outputs[port].name}' of node "
                f"'{source_id}' ({source.name}) is unavailable",
                node_id=source_id,
                node_name=source.name,
            )
        if source.is_start:
            raise StatelessExecutionError(
                f"graph input output on start node '{source_id}' was not seeded"
            )
        if source.is_literal or source.is_var or source.is_break_tuple:
            self._evaluate_pure_source(source)
            return self._latest_stored_output(source, port)
        if source.definition is None:
            raise StatelessExecutionError(
                f"data output '{source.data_outputs[port].name}' of node "
                f"'{source_id}' ({source.name}) was requested before it was produced",
                node_id=source_id,
                node_name=source.name,
            )
        if source.exec_inputs or source.exec_outputs:
            if self._has_output(source_id):
                return self._latest_stored_output(source, port)
            raise StatelessExecutionError(
                f"data output '{source.data_outputs[port].name}' of node "
                f"'{source_id}' ({source.name}) was requested before the node was triggered",
                node_id=source_id,
                node_name=source.name,
            )
        self._evaluate_pure_source(source)
        return self._latest_stored_output(source, port)

    @staticmethod
    def _is_pure_source(source: BoundNode) -> bool:
        if source.is_literal or source.is_var or source.is_break_tuple:
            return True
        return (
            source.definition is not None
            and not source.exec_inputs
            and not source.exec_outputs
        )

    def _latest_stored_output(self, source: BoundNode, port: int) -> object:
        with self._state_lock:
            outputs = self._outputs.get(source.id)
        if outputs is None or port >= len(outputs) or outputs[port] is _UNAVAILABLE:
            raise StatelessExecutionError(
                f"data output '{source.data_outputs[port].name}' of node "
                f"'{source.id}' ({source.name}) is unavailable",
                node_id=source.id,
                node_name=source.name,
            )
        return outputs[port]

    def _evaluate_pure_source(self, source: BoundNode) -> None:
        with self._trace_node(source):
            self._evaluate_pure_source_inner(source)

    def _evaluate_pure_source_inner(self, source: BoundNode) -> None:
        stack: list[str] = getattr(
            threading.current_thread(), "_saber_pure_stack", []
        )
        threading.current_thread()._saber_pure_stack = stack
        if source.id in stack:
            start = stack.index(source.id)
            chain = stack[start:] + [source.id]
            raise StatelessExecutionError(
                "pure data cycle detected: "
                + " -> ".join(
                    f"{self._nodes[nid].name}({nid})" for nid in chain
                )
            )
        stack.append(source.id)
        try:
            if source.is_literal or source.is_var or source.is_break_tuple:
                self._execute_pure_builtin(source)
            else:
                self._execute_definition_node(source)
        finally:
            stack.pop()

    # ------------------------------------------------------------------
    # Pure builtins and definition execution
    # ------------------------------------------------------------------

    def _execute_pure_builtin(self, node: BoundNode) -> None:
        self.context.step()
        if node.is_literal:
            value = parse_literal_value(node.literal_value or "")
            self._store_direct_outputs(node.id, (value,))
            self._record(StatelessExecutionRecord(node.id, node.name, (), (value,)))
            return
        if node.is_var:
            variable = self._variables.get(node.variable_name or "")
            if variable is None:
                raise StatelessExecutionError(
                    f"graph variable '{node.variable_name or ''}' is not available",
                    node_id=node.id,
                    node_name=node.name,
                )
            value = variable if isinstance(variable, _Queue) else variable.get()
            self._session.emit(
                "variable_read",
                context=self.instance_path,
                node_id=node.id,
                node_name=node.name,
                outputs=(value,),
                details={
                    "variableName": node.variable_name,
                    "isQueue": isinstance(variable, _Queue),
                },
            )
            self._store_direct_outputs(node.id, (value,))
            self._record(StatelessExecutionRecord(node.id, node.name, (), (value,)))
            return
        if node.is_break_tuple:
            binding = next((b for b in node.data_inputs if b.name == "tuple"), None)
            if binding is None:
                raise StatelessExecutionError(
                    f"break_tuple node '{node.id}' needs a 'tuple' input",
                    node_id=node.id,
                    node_name=node.name,
                )
            value = self._resolve_input(node, binding.ordinal)
            if not isinstance(value, (list, tuple)):
                raise StatelessExecutionError(
                    f"break_tuple node '{node.id}' expected a tuple/list, got "
                    f"{type(value).__name__}",
                    node_id=node.id,
                    node_name=node.name,
                )
            expected = len(node.normal_data_outputs)
            if len(value) < expected:
                raise StatelessExecutionError(
                    f"break_tuple node '{node.id}' expected at least {expected} "
                    f"values, got {len(value)}",
                    node_id=node.id,
                    node_name=node.name,
                )
            outputs = tuple(value[index] for index in range(expected))
            self._store_outputs(node, outputs)
            self._record(StatelessExecutionRecord(node.id, node.name, (value,), outputs))
            return
        raise StatelessExecutionError(
            f"node '{node.id}' ({node.name}) is not supported by the stateless interpreter yet",
            node_id=node.id,
            node_name=node.name,
        )

    def _execute_definition_node(
        self, node: BoundNode
    ) -> tuple[object, ...]:
        definition = node.definition
        assert definition is not None
        inputs = tuple(
            self._resolve_input(node, binding.ordinal)
            for binding in sorted(node.data_inputs, key=lambda b: b.ordinal)
        )
        if node.is_graph:
            if node.subgraph is None:
                raise StatelessExecutionError(
                    f"graph node '{node.id}' ({node.name}) has no resolved inner graph",
                    node_id=node.id,
                    node_name=node.name,
                )
            child_path = f"{self.instance_path}/{node.id}:{next(self._child_counter)}"
            child = _GraphActivation(
                node.subgraph,
                context=self.context,
                signal_hub=self.signal_hub,
                session=self._session,
                instance_path=child_path,
                entrypoint=self.entrypoint,
                register_signals=True,
            )
            input_bindings = sorted(
                node.data_inputs, key=lambda binding: binding.ordinal
            )
            boundary_inputs = tuple(
                self._coerce_boundary_value(
                    value,
                    binding.type,
                    node=node,
                    path=f"input '{binding.name}' of graph node '{node.id}'",
                )
                for value, binding in zip(inputs, input_bindings)
            )
            try:
                child_result = child.run(boundary_inputs)
            except StatelessExecutionError as exc:
                message = str(exc)
                if node.error_output is not None and node.error_exec_output is not None:
                    self._store_outputs(node, None, error_value=message)
                    self._record(
                        StatelessExecutionRecord(
                            node.id, node.name, inputs, (), error=message
                        )
                    )
                    return _ERROR_ROUTED
                raise StatelessExecutionError(
                    str(exc),
                    node_id=exc.node_id or node.id,
                    node_name=exc.node_name or node.name,
                    original_type=exc.original_type,
                    traceback_text=exc.traceback_text,
                    records=exc.records,
                ) from exc
            raw_outputs = child_result.outputs
            expected = len(node.normal_data_outputs)
            if len(raw_outputs) != expected:
                raise StatelessExecutionError(
                    f"graph node '{node.id}' ({node.name}) inner graph returned "
                    f"{len(raw_outputs)} value(s) but the node declares {expected} output(s)",
                    node_id=node.id,
                    node_name=node.name,
                )
            output_bindings = sorted(
                node.normal_data_outputs, key=lambda binding: binding.ordinal
            )
            outputs = tuple(
                self._coerce_boundary_value(
                    value,
                    binding.type,
                    node=node,
                    path=f"output '{binding.name}' of graph node '{node.id}'",
                )
                for value, binding in zip(raw_outputs, output_bindings)
            )
            self._store_outputs(node, outputs)
            self._record(
                StatelessExecutionRecord(node.id, node.name, inputs, outputs)
            )
            return outputs
        try:
            outputs = invoke_script_node(definition, inputs)
        except NodeCompileError as exc:
            raise StatelessExecutionError(
                str(exc),
                node_id=node.id,
                node_name=node.name,
                original_type=type(exc).__name__,
            ) from exc
        except NodeSetupError as exc:
            raise StatelessExecutionError(
                str(exc),
                node_id=node.id,
                node_name=node.name,
                original_type=type(exc).__name__,
            ) from exc
        except (NodeInvocationError, NodePayloadError) as exc:
            message = (
                f"{exc.exception_type}: {exc.original_message}"
                if isinstance(exc, NodeInvocationError)
                else str(exc)
            )
            if node.error_output is not None and node.error_exec_output is not None:
                self._store_outputs(node, None, error_value=message)
                self._record(
                    StatelessExecutionRecord(
                        node.id, node.name, inputs, (), error=message
                    )
                )
                return _ERROR_ROUTED
            raise StatelessExecutionError(
                f"node '{node.id}' ({node.name}) failed: {message}",
                node_id=node.id,
                node_name=node.name,
                original_type=exc.exception_type,
                traceback_text=(
                    exc.traceback_text
                    if isinstance(exc, NodeInvocationError)
                    else None
                ),
            ) from exc
        self.context.check_active()
        self._store_outputs(node, outputs)
        self._record(
            StatelessExecutionRecord(node.id, node.name, inputs, outputs)
        )
        return outputs

    # ------------------------------------------------------------------
    # Signal activation
    # ------------------------------------------------------------------

    def _enter_signals(self) -> None:
        for signal_def in self.graph.local_signals:
            self.signal_hub.ensure(signal_def)
        if not self.register_signals:
            return
        for node in self.graph.nodes:
            if (
                node.is_listener
                and node.signal_key
                and not node.signal_unresolved
            ):
                channel = self.signal_hub.get(node.signal_key)
                if channel is None:
                    continue
                target = _ListenerTarget(
                    graph=self.graph,
                    listener_id=node.id,
                    instance_path=self.instance_path,
                )
                slot = channel.register(target)
                self._listener_registrations.append((node.signal_key, slot, target))

    def _exit_signals(self) -> None:
        for key, slot, target in self._listener_registrations:
            channel = self.signal_hub.get(key)
            if channel is not None:
                channel.unregister(slot, target)
        self._listener_registrations.clear()

    def _run_listener_activation(
        self, target: _ListenerTarget, values: tuple[object, ...]
    ) -> tuple[StatelessExecutionRecord, ...]:
        activation = _GraphActivation(
            target.graph,
            context=self.context,
            signal_hub=self.signal_hub,
            session=self._session,
            instance_path=f"{target.instance_path}/listener:{target.listener_id}",
            entrypoint="listener",
            register_signals=False,
        )
        return activation.run_listener(target.listener_id, values)

    def run_listener(
        self, listener_id: str, values: tuple[object, ...]
    ) -> tuple[StatelessExecutionRecord, ...]:
        listener = self._nodes.get(listener_id)
        if listener is None or not listener.is_listener:
            raise StatelessExecutionError(
                f"unknown signal listener node '{listener_id}'"
            )
        if len(values) != len(listener.data_outputs):
            raise StatelessExecutionError(
                f"signal listener node '{listener_id}' expects "
                f"{len(listener.data_outputs)} value(s) but got {len(values)}"
            )
        self._store_direct_outputs(listener.id, tuple(values))
        self._record(
            StatelessExecutionRecord(listener.id, listener.name, values, values)
        )
        root_context = _TokenContext()
        try:
            for binding in sorted(listener.exec_outputs, key=lambda b: b.ordinal):
                wire = self._exec_output_wires.get((listener.id, binding.ordinal))
                if wire is not None:
                    self._emit_edge_event(listener, wire, root_context)
                    self._run_flow(
                        _Token(wire.target_node_id, wire.target_port),
                        root_context,
                    )
        except _ReturnTriggered:
            pass
        except StatelessExecutionError as exc:
            if not exc.records:
                exc.records = self._records_snapshot()
            raise
        return self._records_snapshot()

    # ------------------------------------------------------------------
    # Flow execution and builtins
    # ------------------------------------------------------------------

    def _emit_ports(
        self,
        node: BoundNode,
        ports: list[int],
        token_context: _TokenContext,
    ) -> list[_Token]:
        tokens: list[_Token] = []
        for port in ports:
            wire = self._exec_output_wires.get((node.id, port))
            if wire is not None:
                self._emit_edge_event(node, wire, token_context)
                tokens.append(_Token(wire.target_node_id, wire.target_port))
        return tokens

    def _normal_exec_ports(self, node: BoundNode) -> list[int]:
        return [
            binding.ordinal
            for binding in sorted(node.normal_exec_outputs, key=lambda b: b.ordinal)
        ]

    def _error_exec_port(self, node: BoundNode, default: int = 1) -> int:
        binding = node.error_exec_output
        if binding is not None:
            return binding.ordinal
        ordinals = [b.ordinal for b in node.exec_outputs]
        if default in ordinals:
            return default
        return ordinals[-1] if ordinals else default

    def _record_error_node(
        self, node: BoundNode, inputs: tuple[object, ...], message: str
    ) -> None:
        self._record(
            StatelessExecutionRecord(
                node.id, node.name, inputs, (), error=message
            )
        )

    def _execute_var_set(self, node: BoundNode) -> list[int]:
        variable = self._variables.get(node.variable_name or "")
        if variable is None:
            raise StatelessExecutionError(
                f"graph variable '{node.variable_name or ''}' is not available",
                node_id=node.id,
                node_name=node.name,
            )
        if not isinstance(variable, _ValueVariable):
            raise StatelessExecutionError(
                f"var_set node '{node.id}' cannot set queue variable "
                f"'{node.variable_name or ''}'; use queue nodes instead",
                node_id=node.id,
                node_name=node.name,
            )
        if not node.data_inputs:
            raise StatelessExecutionError(
                f"var_set node '{node.id}' needs a value input",
                node_id=node.id,
                node_name=node.name,
            )
        binding = min(node.data_inputs, key=lambda item: item.ordinal)
        value = self._resolve_input(node, binding.ordinal)
        try:
            variable.set(value)
        except Exception as exc:
            raise StatelessExecutionError(
                f"var_set node '{node.id}' cannot set variable "
                f"'{node.variable_name or ''}': {exc}",
                node_id=node.id,
                node_name=node.name,
            ) from exc
        updated = variable.get()
        outputs = (updated,) if node.normal_data_outputs else ()
        self._store_outputs(node, outputs)
        self._session.emit(
            "variable_changed",
            context=self.instance_path,
            node_id=node.id,
            node_name=node.name,
            inputs=(value,),
            outputs=outputs,
            details={
                "variableName": node.variable_name,
                "value": updated,
                "action": "set",
            },
        )
        self._record(
            StatelessExecutionRecord(node.id, node.name, (value,), outputs)
        )
        return self._normal_exec_ports(node)

    def _require_queue(self, node: BoundNode) -> _Queue:
        value = self._resolve_named(node, "queue")
        if not isinstance(value, _Queue):
            raise StatelessExecutionError(
                f"node '{node.id}' ({node.name}) expected a queue reference",
                node_id=node.id,
                node_name=node.name,
            )
        return value

    def _execute_queue_add(self, node: BoundNode) -> list[int]:
        queue = self._require_queue(node)
        callable_value = self._resolve_named(node, "callable")
        if not isinstance(callable_value, _CallableRef):
            raise StatelessExecutionError(
                f"queue_add node '{node.id}' expected a callable reference",
                node_id=node.id,
                node_name=node.name,
            )
        job = _Job()
        try:
            snapshot = callable_value.activation._snapshot_callable_inputs(
                callable_value.target_id
            )
        except StatelessExecutionError as exc:
            job.finish_error(str(exc))
            return self._queue_add_failure(node, job, str(exc), blocking=False)
        queued = _QueuedCallable(
            callable_value.target_id, snapshot, job, callable_value.activation
        )
        pre = queue.snapshot()
        will_wait = (
            pre.state == "full" and queue.on_full == "wait" and not pre.closed
        )
        if will_wait:
            self._session.emit(
                "activation_suspended",
                context=self.instance_path,
                node_id=node.id,
                node_name=node.name,
                details={
                    "reason": "queue_add",
                    **self._queue_details(queue, "add"),
                },
            )
        try:
            error = queue.add(queued, self.context)
        finally:
            if will_wait:
                self._session.emit(
                    "activation_resumed",
                    context=self.instance_path,
                    node_id=node.id,
                    node_name=node.name,
                    details={
                        "reason": "queue_add",
                        **self._queue_details(queue, "add"),
                    },
                )
        if error is not None:
            self._session.emit(
                "queue_changed",
                context=self.instance_path,
                node_id=node.id,
                node_name=node.name,
                details=self._queue_details(queue, "add", error=error),
            )
            job.finish_error(error)
            return self._queue_add_failure(node, job, error, blocking=False)
        self._session.emit(
            "queue_changed",
            context=self.instance_path,
            node_id=node.id,
            node_name=node.name,
            details={
                **self._queue_details(queue, "add"),
                "callableTargetId": callable_value.target_id,
            },
        )
        self._store_outputs(node, (job,))
        self._record(
            StatelessExecutionRecord(node.id, node.name, (), (job,))
        )
        return [0]

    def _queue_add_failure(
        self,
        node: BoundNode,
        job: _Job | None,
        message: str,
        *,
        blocking: bool,
    ) -> list[int]:
        if job is not None:
            job.finish_error(message)
        self._store_outputs(node, None, error_value=message)
        self._record_error_node(node, (), message)
        return [self._error_exec_port(node, 1)]

    def _execute_queue_pop(self, node: BoundNode) -> list[int]:
        queue = self._require_queue(node)
        item = queue.pop()
        if item is None:
            message = "queue is empty"
            self._session.emit(
                "queue_changed",
                context=self.instance_path,
                node_id=node.id,
                node_name=node.name,
                details=self._queue_details(queue, "pop", error=message),
            )
            self._store_outputs(node, None, error_value=message)
            self._record_error_node(node, (), message)
            return [self._error_exec_port(node, 1)]
        self._session.emit(
            "queue_changed",
            context=self.instance_path,
            node_id=node.id,
            node_name=node.name,
            details={
                **self._queue_details(queue, "pop"),
                "callableTargetId": item.target_id,
            },
        )
        self._store_outputs(node, (item,))
        self._record(
            StatelessExecutionRecord(node.id, node.name, (), (item,))
        )
        return [0]

    def _execute_queue_close(self, node: BoundNode) -> list[int]:
        queue = self._require_queue(node)
        queue.close()
        self._session.emit(
            "queue_changed",
            context=self.instance_path,
            node_id=node.id,
            node_name=node.name,
            details=self._queue_details(queue, "close"),
        )
        self._record(StatelessExecutionRecord(node.id, node.name, (), ()))
        return [0]

    def _execute_queue_wait(self, node: BoundNode) -> list[int]:
        queue = self._require_queue(node)
        pre = queue.snapshot()
        will_wait = pre.state == "empty" and not pre.closed
        if will_wait:
            self._session.emit(
                "activation_suspended",
                context=self.instance_path,
                node_id=node.id,
                node_name=node.name,
                details={
                    "reason": "queue_wait",
                    **self._queue_details(queue, "wait"),
                },
            )
        try:
            snapshot = queue.wait_nonempty(self.context)
        finally:
            if will_wait:
                self._session.emit(
                    "activation_resumed",
                    context=self.instance_path,
                    node_id=node.id,
                    node_name=node.name,
                    details={
                        "reason": "queue_wait",
                        **self._queue_details(queue, "wait"),
                    },
                )
        self._session.emit(
            "queue_waited",
            context=self.instance_path,
            node_id=node.id,
            node_name=node.name,
            details=self._queue_details(queue, "wait"),
        )
        outputs = (snapshot.state, snapshot.length, snapshot.revision)
        self._store_outputs(node, outputs)
        self._record(StatelessExecutionRecord(node.id, node.name, (), outputs))
        return [0]

    def _execute_activation(self, node: BoundNode) -> list[int]:
        queue = self._require_queue(node)
        snapshot = queue.snapshot()
        if snapshot.length > 0:
            port = 0
        elif snapshot.closed:
            port = 2
        else:
            port = 1
        outputs = (snapshot.state, snapshot.length, snapshot.revision)
        self._store_outputs(node, outputs)
        self._record(StatelessExecutionRecord(node.id, node.name, (), outputs))
        return [port]

    def _snapshot_callable_inputs(self, target_id: str) -> tuple[object, ...]:
        target = self._nodes.get(target_id)
        if target is None:
            raise StatelessExecutionError(
                f"callable target node '{target_id}' is missing"
            )
        values: list[object] = []
        for binding in sorted(target.data_inputs, key=lambda b: b.ordinal):
            if (target.id, binding.ordinal) in self._data_input_wires:
                values.append(copy.deepcopy(self._resolve_input(target, binding.ordinal)))
            elif binding.has_default:
                values.append(self._default_for_binding(target, binding))
            else:
                raise StatelessExecutionError(
                    f"callable input '{binding.name}' of node '{target.id}' is not "
                    "connected and has no default"
                )
        return tuple(values)

    def _invoke_callable_target(
        self, target_id: str, values: tuple[object, ...]
    ) -> tuple[object, ...]:
        target = self._nodes.get(target_id)
        if target is None:
            raise StatelessExecutionError(
                f"callable target node '{target_id}' is missing"
            )
        if target.definition is None:
            raise StatelessExecutionError(
                f"node '{target_id}' ({target.name}) is not callable"
            )
        with self._trace_node(target):
            if target.is_graph:
                child = _GraphActivation(
                    target.subgraph,  # type: ignore[arg-type]
                    context=self.context,
                    signal_hub=self.signal_hub,
                    session=self._session,
                    instance_path=f"{self.instance_path}/{target.id}:{next(self._child_counter)}",
                    entrypoint=self.entrypoint,
                    register_signals=True,
                )
                result = child.run(values)
                outputs = result.outputs
            else:
                try:
                    outputs = invoke_script_node(target.definition, values)
                except (NodeCompileError, NodeSetupError, NodeInvocationError, NodePayloadError) as exc:
                    raise StatelessExecutionError(
                        str(exc),
                        node_id=target.id,
                        node_name=target.name,
                        original_type=type(exc).__name__,
                    ) from exc
            self._record(
                StatelessExecutionRecord(target.id, target.name, values, outputs)
            )
            return outputs

    def _execute_callable_runner(self, node: BoundNode) -> list[int]:
        item = self._resolve_named(node, "callable")
        if not isinstance(item, _QueuedCallable):
            raise StatelessExecutionError(
                f"callable_runner node '{node.id}' expected a queued callable",
                node_id=node.id,
                node_name=node.name,
            )
        try:
            outputs = item.activation._invoke_callable_target(
                item.target_id, item.inputs
            )
            result = [copy.deepcopy(value) for value in outputs]
            item.job.finish_value(result)
            self._record(
                StatelessExecutionRecord(node.id, node.name, (), (tuple(result),))
            )
        except Exception as exc:
            message = (
                exc.message if isinstance(exc, StatelessExecutionError) else f"{type(exc).__name__}: {exc}"
            )
            item.job.finish_error(message)
            self._record_error_node(node, (), message)
        return [0]

    def _execute_await(self, node: BoundNode) -> list[int]:
        job = self._resolve_named(node, "job")
        if not isinstance(job, _Job):
            raise StatelessExecutionError(
                f"await node '{node.id}' expected a job handle",
                node_id=node.id,
                node_name=node.name,
            )
        if not job.consume():
            raise StatelessExecutionError(
                f"await node '{node.id}' cannot consume a job handle that was "
                "already awaited; a job may be awaited at most once",
                node_id=node.id,
                node_name=node.name,
            )
        was_done = job.is_done()
        if not was_done:
            self._session.emit(
                "activation_suspended",
                context=self.instance_path,
                node_id=node.id,
                node_name=node.name,
                details={"reason": "await"},
            )
        try:
            _done, value, error = job.wait(self.context)
        finally:
            if not was_done:
                self._session.emit(
                    "activation_resumed",
                    context=self.instance_path,
                    node_id=node.id,
                    node_name=node.name,
                    details={"reason": "await"},
                )
        if error is not None:
            self._store_outputs(node, (None, error))
            self._record_error_node(node, (), error)
            return [1]
        self._store_outputs(node, (value, None))
        self._record(
            StatelessExecutionRecord(node.id, node.name, (), (value,))
        )
        return [0]

    def _execute_emit(self, node: BoundNode) -> list[int]:
        bindings = sorted(node.data_inputs, key=lambda b: b.ordinal)
        values = tuple(self._resolve_input(node, binding.ordinal) for binding in bindings)
        if node.signal_unresolved or node.signal_key is None:
            raise StatelessExecutionError(
                f"unresolved signal '{node.event_name or node.signal_id}' on emit "
                f"node '{node.id}' ({node.name}) cannot be fired in this activation",
                node_id=node.id,
                node_name=node.name,
            )
        channel = self.signal_hub.get(node.signal_key)
        if channel is None:
            raise StatelessExecutionError(
                f"signal '{node.event_name or node.signal_key}' on emit node "
                f"'{node.id}' ({node.name}) is not registered in this activation scope",
                node_id=node.id,
                node_name=node.name,
            )
        self._record(
            StatelessExecutionRecord(node.id, node.name, values, ())
        )
        targets = channel.snapshot()
        if not targets:
            return [0]
        snapshots = [copy.deepcopy(values) for _ in targets]
        if node.event_mode == "parallel" and len(targets) > 1:
            records_by_target: list[tuple[StatelessExecutionRecord, ...]] = []
            first_error: StatelessExecutionError | None = None
            with ThreadPoolExecutor(max_workers=len(targets)) as pool:
                futures = [
                    pool.submit(self._run_listener_activation, target, snapshot)
                    for target, snapshot in zip(targets, snapshots)
                ]
                for future in futures:
                    try:
                        records_by_target.append(future.result())
                    except StatelessExecutionError as exc:
                        if first_error is None:
                            first_error = exc
                        records_by_target.append(exc.records)
            for records in records_by_target:
                self._append_records(records)
            if first_error is not None:
                raise first_error
            return [0]
        for target, snapshot in zip(targets, snapshots):
            records = self._run_listener_activation(target, snapshot)
            self._append_records(records)
        return [0]

    def _execute_branch(self, node: BoundNode) -> list[int]:
        value = self._resolve_named(node, "condition")
        if not isinstance(value, bool):
            raise StatelessExecutionError(
                f"branch node '{node.id}' condition must be bool, got "
                f"{type(value).__name__}",
                node_id=node.id,
                node_name=node.name,
            )
        self._record(
            StatelessExecutionRecord(node.id, node.name, (value,), ())
        )
        return [0 if value else 1]

    def _execute_return(self, node: BoundNode) -> None:
        bindings = sorted(node.data_inputs, key=lambda b: b.ordinal)
        names = tuple(binding.name for binding in bindings)
        values = tuple(
            self._resolve_input(node, binding.ordinal) for binding in bindings
        )
        raise _ReturnTriggered(names, values)

    def _execute_sequence(
        self, node: BoundNode, token_context: _TokenContext
    ) -> list[_Token]:
        self._record(StatelessExecutionRecord(node.id, node.name, (), ()))
        for binding in sorted(node.exec_outputs, key=lambda b: b.ordinal):
            wire = self._exec_output_wires.get((node.id, binding.ordinal))
            if wire is None:
                continue
            self._emit_edge_event(node, wire, token_context)
            self._run_flow(
                _Token(wire.target_node_id, wire.target_port), token_context
            )
        return []

    def _execute_triggered_node(
        self, node: BoundNode, token_context: _TokenContext
    ) -> list[_Token]:
        with self._trace_node(node):
            return self._execute_triggered_node_inner(node, token_context)

    def _execute_triggered_node_inner(
        self, node: BoundNode, token_context: _TokenContext
    ) -> list[_Token]:
        self.context.step()
        if node.is_start:
            raise StatelessExecutionError(
                f"start node '{node.id}' cannot be triggered as an ordinary node"
            )
        if node.is_return:
            self._execute_return(node)
            return []
        if node.is_branch:
            return self._emit_ports(node, self._execute_branch(node), token_context)
        if node.is_fork:
            return self._execute_fork(node, token_context)
        if node.is_sequence:
            return self._execute_sequence(node, token_context)
        if node.is_emit:
            return self._emit_ports(node, self._execute_emit(node), token_context)
        if node.is_var_set:
            return self._emit_ports(node, self._execute_var_set(node), token_context)
        if node.is_queue_add:
            return self._emit_ports(node, self._execute_queue_add(node), token_context)
        if node.is_queue_pop:
            return self._emit_ports(node, self._execute_queue_pop(node), token_context)
        if node.is_queue_close:
            return self._emit_ports(node, self._execute_queue_close(node), token_context)
        if node.is_queue_wait:
            return self._emit_ports(node, self._execute_queue_wait(node), token_context)
        if node.is_activation:
            return self._emit_ports(node, self._execute_activation(node), token_context)
        if node.is_callable_runner:
            return self._emit_ports(
                node, self._execute_callable_runner(node), token_context
            )
        if node.is_await:
            return self._emit_ports(node, self._execute_await(node), token_context)
        if node.is_literal or node.is_var or node.is_break_tuple:
            self._execute_pure_builtin(node)
            return self._emit_ports(
                node, self._normal_exec_ports(node), token_context
            )
        if node.is_listener:
            raise StatelessExecutionError(
                f"listener node '{node.id}' ({node.name}) can only run from a "
                "signal dispatch",
                node_id=node.id,
                node_name=node.name,
            )
        if node.definition is not None:
            result = self._execute_definition_node(node)
            if result is _ERROR_ROUTED:
                return self._emit_ports(
                    node,
                    [self._error_exec_port(node, 1)],
                    token_context,
                )
            return self._emit_ports(
                node, self._normal_exec_ports(node), token_context
            )
        raise StatelessExecutionError(
            f"node '{node.id}' ({node.name}) is not supported by the stateless "
            "interpreter yet",
            node_id=node.id,
            node_name=node.name,
        )

    def _run_flow(
        self, start: _Token, token_context: _TokenContext
    ) -> None:
        queue: deque[_Token] = deque([start])
        while queue:
            token = queue.popleft()
            node = self._nodes.get(token.node_id)
            if node is None:
                raise StatelessExecutionError(
                    f"execution reached unknown node '{token.node_id}'"
                )
            if node.is_join:
                region = self._active_regions.get(token_context.region_id or "")
                if region is None:
                    raise StatelessExecutionError(
                        f"join node '{node.id}' ({node.name}) was triggered outside a fork",
                        node_id=node.id,
                        node_name=node.name,
                    )
                region.arrive(node.id, token.input_port, token_context)
                self._session.emit(
                    "join_arrived",
                    context=self.instance_path,
                    node_id=node.id,
                    node_name=node.name,
                    details={
                        "regionId": region.id,
                        "inputPort": token.input_port,
                    },
                )
                return
            try:
                next_tokens = self._execute_triggered_node(node, token_context)
            except _ReturnTriggered:
                raise
            except StatelessExecutionError as exc:
                if not exc.records:
                    exc.records = self._records_snapshot()
                raise
            except Exception as exc:
                wrapped = StatelessExecutionError(
                    f"node '{node.id}' ({node.name}) failed: "
                    f"{type(exc).__name__}: {exc}",
                    node_id=node.id,
                    node_name=node.name,
                    original_type=type(exc).__name__,
                    records=self._records_snapshot(),
                )
                raise wrapped from exc
            for next_token in next_tokens:
                queue.append(next_token)

    # region lookup for nested forks
    @property
    def _active_regions(self) -> dict[str, _ForkRegion]:
        regions = getattr(self, "_regions_by_id", None)
        if regions is None:
            regions = {}
            self._regions_by_id = regions
        return regions

    # ------------------------------------------------------------------
    # Entrypoints
    # ------------------------------------------------------------------

    def run(self, inputs: tuple[object, ...] = ()) -> StatelessRunResult:
        self._enter_signals()
        try:
            try:
                start = self.graph.start_node
            except BindError as exc:
                raise StatelessExecutionError(str(exc)) from exc
            bindings = sorted(start.data_outputs, key=lambda b: b.ordinal)
            if len(inputs) != len(bindings):
                raise StatelessExecutionError(
                    f"graph expects {len(bindings)} input(s) but got {len(inputs)}"
                )
            cache: list[object] = [_UNAVAILABLE] * len(start.data_outputs)
            for value, binding in zip(inputs, bindings):
                if not 0 <= binding.ordinal < len(cache):
                    raise StatelessExecutionError(
                        f"start data output pin '{binding.pin_id}' has invalid port "
                        f"ordinal {binding.ordinal}"
                    )
                cache[binding.ordinal] = self._coerce_boundary_value(
                    value,
                    binding.type,
                    node=start,
                    path=f"graph input '{binding.name}'",
                )
            self._store_direct_outputs(start.id, tuple(cache))
            root_context = _TokenContext()
            try:
                for binding in sorted(start.exec_outputs, key=lambda b: b.ordinal):
                    wire = self._exec_output_wires.get((start.id, binding.ordinal))
                    if wire is None:
                        continue
                    self._emit_edge_event(start, wire, root_context)
                    self._run_flow(
                        _Token(wire.target_node_id, wire.target_port),
                        root_context,
                    )
            except _ReturnTriggered as returned:
                return StatelessRunResult(
                    output_names=returned.names,
                    outputs=returned.values,
                    records=self._records_snapshot(),
                )
            if self.graph.return_nodes:
                raise StatelessExecutionError(
                    "graph finished without reaching a return node"
                )
            return StatelessRunResult(
                output_names=(),
                outputs=(),
                records=self._records_snapshot(),
            )
        except StatelessExecutionError as exc:
            if not exc.records:
                exc.records = self._records_snapshot()
            raise
        finally:
            self._exit_signals()


def _execute_fork(
    activation: _GraphActivation, node: BoundNode, parent_context: _TokenContext
) -> list[_Token]:
    # Register the region before branch threads can hit a join.
    region_id = f"{activation.instance_path}:fork:{node.id}:{next(activation._region_counter)}"
    region = _ForkRegion(region_id, node, parent_context, len(node.exec_outputs))
    activation._active_regions[region_id] = region
    branch_context = _TokenContext(region_id=region_id)
    branch_wires: list[tuple[int, BoundWire]] = []
    for binding in sorted(node.exec_outputs, key=lambda b: b.ordinal):
        wire = activation._exec_output_wires.get((node.id, binding.ordinal))
        if wire is not None:
            branch_wires.append((binding.ordinal, wire))
    activation._session.emit(
        "fork_started",
        context=activation.instance_path,
        node_id=node.id,
        node_name=node.name,
        details={
            "regionId": region_id,
            "branches": len(branch_wires),
            "declaredBranches": len(node.exec_outputs),
        },
    )
    activation._record(StatelessExecutionRecord(node.id, node.name, (), ()))
    threads: list[threading.Thread] = []
    started = False

    def run_branch(
        token: _Token | None, branch_index: int, target_node_id: str
    ) -> None:
        if token is None:
            return
        branch_error: str | None = None
        try:
            activation._run_flow(token, branch_context)
        except _ReturnTriggered as returned:
            with region.lock:
                if region.terminal_return is None:
                    region.terminal_return = returned
        except StatelessExecutionError as exc:
            branch_error = str(exc)
            with region.lock:
                region.errors.append(exc)
        except Exception as exc:
            branch_error = f"{type(exc).__name__}: {exc}"
            with region.lock:
                region.errors.append(
                    StatelessExecutionError(branch_error)
                )
        finally:
            activation._session.emit(
                "fork_branch_finished",
                context=activation.instance_path,
                node_id=node.id,
                node_name=node.name,
                details={
                    "regionId": region_id,
                    "branchIndex": branch_index,
                    "targetNodeId": target_node_id,
                    "error": branch_error,
                },
            )

    for branch_index, wire in branch_wires:
        token = _Token(wire.target_node_id, wire.target_port)
        activation._session.emit(
            "fork_branch_started",
            context=activation.instance_path,
            node_id=node.id,
            node_name=node.name,
            details={
                "regionId": region_id,
                "branchIndex": branch_index,
                "targetNodeId": wire.target_node_id,
            },
        )
        activation._emit_edge_event(node, wire, branch_context)
        thread = threading.Thread(
            target=run_branch,
            args=(token, branch_index, wire.target_node_id),
            daemon=True,
            name=f"saber-branch-{node.id}-{branch_index}",
        )
        threads.append(thread)
        thread.start()
        started = True
    for thread in threads:
        thread.join()
    activation._active_regions.pop(region_id, None)
    with region.lock:
        if region.errors:
            raise region.errors[0]
        if region.terminal_return is not None:
            raise region.terminal_return
        arrivals = {join_id: dict(ports) for join_id, ports in region.arrivals.items()}
    if not started or not arrivals:
        raise StatelessExecutionError(
            f"fork node '{node.id}' ({node.name}) has parallel branches that "
            "did not all reach a matching join",
            node_id=node.id,
            node_name=node.name,
        )
    join_tokens: list[_Token] = []
    join_context = _TokenContext(region_id=region_id)
    complete_join_seen = False
    for join_id, ports in arrivals.items():
        join_node = activation._nodes.get(join_id)
        if join_node is None or not join_node.is_join:
            raise StatelessExecutionError(
                f"fork node '{node.id}' reached non-join node '{join_id}'"
            )
        expected = len(join_node.exec_inputs)
        if len(ports) != expected:
            raise StatelessExecutionError(
                f"join node '{join_id}' ({join_node.name}) received "
                f"{len(ports)} of {expected} branch tokens and could not continue",
                node_id=join_id,
                node_name=join_node.name,
            )
        complete_join_seen = True
        activation._record(
            StatelessExecutionRecord(join_id, join_node.name, (), ())
        )
        activation._session.emit(
            "join_completed",
            context=activation.instance_path,
            node_id=join_id,
            node_name=join_node.name,
            details={
                "regionId": region_id,
                "expectedInputs": expected,
                "receivedInputs": len(ports),
            },
        )
        for binding in sorted(join_node.exec_outputs, key=lambda b: b.ordinal):
            wire = activation._exec_output_wires.get((join_id, binding.ordinal))
            if wire is not None:
                activation._emit_edge_event(join_node, wire, join_context)
                join_tokens.append(_Token(wire.target_node_id, wire.target_port))
    if not complete_join_seen:
        raise StatelessExecutionError(
            f"fork node '{node.id}' ({node.name}) has parallel branches that "
            "did not all reach a matching join",
            node_id=node.id,
            node_name=node.name,
        )
    activation._session.emit(
        "fork_finished",
        context=activation.instance_path,
        node_id=node.id,
        node_name=node.name,
        details={
            "regionId": region_id,
            "branches": len(threads),
            "joins": len(arrivals),
        },
    )
    return join_tokens


# Replace the initial fork method body with the shared helper.
def _install_fork_helper() -> None:
    _GraphActivation._execute_fork = lambda self, node, parent_context: _execute_fork(  # type: ignore[method-assign]
        self, node, parent_context
    )


_GraphActivation._execute_fork = _execute_fork  # type: ignore[method-assign]


_ERROR_ROUTED = object()


def run_stateless_graph(
    graph: BoundGraph,
    inputs: tuple[object, ...] = (),
    *,
    max_steps: int | None = None,
    timeout_seconds: float | None = None,
    cancel_event: threading.Event | None = None,
    trace: TraceCallback | None = None,
) -> StatelessRunResult:
    """Interpret a bound graph using stateless node calls and explicit state.

    ``trace`` optionally receives structured node/run lifecycle events. Observer
    exceptions are ignored so diagnostics can never alter graph semantics.
    """
    context = _ExecutionContext(
        max_steps=max_steps,
        timeout_seconds=timeout_seconds,
        cancel_event=cancel_event,
    )
    hub = _SignalHub()
    session = _TraceSession(trace)
    session.emit("run_started", context="root")
    activation = _GraphActivation(
        graph,
        context=context,
        signal_hub=hub,
        session=session,
        instance_path="root",
        entrypoint="start",
        register_signals=True,
    )
    try:
        result = activation.run(tuple(inputs))
    except Exception as exc:
        session.emit(
            "run_failed",
            context="root",
            duration_ms=session.elapsed_ms(),
            error=str(exc),
        )
        raise
    session.emit(
        "run_finished",
        context="root",
        duration_ms=session.elapsed_ms(),
        outputs=tuple(result.outputs),
    )
    return result
