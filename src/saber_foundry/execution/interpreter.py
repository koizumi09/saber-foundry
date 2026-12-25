"""Minimal stateless graph interpreter for the first paradigm milestone.

The interpreter owns control flow, explicit input/output value storage, and
node scheduling.  Script nodes are always invoked through
``execution.node_runtime.invoke_script_node``, so every boundary crosses the
canonical protobuf payload layer.
"""

from __future__ import annotations

import copy
from collections import deque
from dataclasses import dataclass

from ..bind import BindError, BoundGraph, BoundNode, BoundWire, parse_literal_value
from ..extract import PinKind
from .node_runtime import (
    NodeCompileError,
    NodeInvocationError,
    NodePayloadError,
    NodeSetupError,
    invoke_script_node,
)


class _Unavailable:
    pass


_UNAVAILABLE = _Unavailable()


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
    ) -> None:
        super().__init__(message)
        self.message = message
        self.node_id = node_id
        self.node_name = node_name
        self.original_type = original_type
        self.traceback_text = traceback_text


@dataclass(frozen=True, slots=True)
class StatelessExecutionRecord:
    node_id: str
    node_name: str
    inputs: tuple[object, ...]
    outputs: tuple[object, ...]
    error: str | None = None


@dataclass(frozen=True, slots=True)
class StatelessRunResult:
    output_names: tuple[str, ...]
    outputs: tuple[object, ...]
    records: tuple[StatelessExecutionRecord, ...]


class _ReturnTriggered(Exception):
    def __init__(self, names: tuple[str, ...], values: tuple[object, ...]) -> None:
        super().__init__("return")
        self.names = names
        self.values = values


class _StatelessInterpreter:
    def __init__(self, graph: BoundGraph, *, max_steps: int | None = None) -> None:
        self._graph = graph
        self._nodes: dict[str, BoundNode] = {node.id: node for node in graph.nodes}
        self._data_input_wires: dict[tuple[str, int], BoundWire] = {}
        self._exec_output_wires: dict[tuple[str, int], BoundWire] = {}
        self._outputs: dict[str, tuple[object, ...]] = {}
        self._records: list[StatelessExecutionRecord] = []
        self._pure_stack: list[str] = []
        self._max_steps = max_steps
        self._steps = 0
        self._index_wires()

    def _index_wires(self) -> None:
        for wire in self._graph.wires:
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

    def _bump_step(self) -> None:
        self._steps += 1
        if self._max_steps is not None and self._steps > self._max_steps:
            raise StatelessExecutionError(
                f"step limit exceeded: graph ran more than {self._max_steps} step(s)"
            )

    def _find_binding(
        self, bindings: tuple[object, ...], ordinal: int
    ) -> object | None:
        for binding in bindings:
            if getattr(binding, "ordinal", None) == ordinal:
                return binding
        return None

    def _resolve_input(self, node: BoundNode, port: int) -> object:
        wire = self._data_input_wires.get((node.id, port))
        if wire is None:
            binding = self._find_binding(node.data_inputs, port)
            if binding is not None and getattr(binding, "has_default", False):
                return copy.deepcopy(getattr(binding, "default", None))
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
        return self._resolve_output(wire.source_node_id, wire.source_port)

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
        if source_id in self._outputs:
            outputs = self._outputs[source_id]
            if port >= len(outputs) or outputs[port] is _UNAVAILABLE:
                raise StatelessExecutionError(
                    f"data output '{source.data_outputs[port].name}' of node "
                    f"'{source_id}' ({source.name}) is unavailable",
                    node_id=source_id,
                    node_name=source.name,
                )
            return outputs[port]
        if source.is_start:
            raise StatelessExecutionError(
                f"graph input output on start node '{source_id}' was not seeded"
            )
        if source.is_literal:
            value = parse_literal_value(source.literal_value or "")
            self._outputs[source_id] = (value,)
            self._records.append(
                StatelessExecutionRecord(source_id, source.name, (), (value,))
            )
            return value
        if source.definition is None:
            raise StatelessExecutionError(
                f"data output '{source.data_outputs[port].name}' of node "
                f"'{source_id}' ({source.name}) was requested before it was produced",
                node_id=source_id,
                node_name=source.name,
            )
        if source.exec_inputs or source.exec_outputs:
            raise StatelessExecutionError(
                f"data output '{source.data_outputs[port].name}' of node "
                f"'{source_id}' ({source.name}) was requested before the node was triggered",
                node_id=source_id,
                node_name=source.name,
            )
        # Pure data node: evaluate on demand.
        if source_id in self._pure_stack:
            start = self._pure_stack.index(source_id)
            chain = self._pure_stack[start:] + [source_id]
            raise StatelessExecutionError(
                "pure data cycle detected: "
                + " -> ".join(
                    f"{self._nodes[nid].name}({nid})" for nid in chain
                )
            )
        self._pure_stack.append(source_id)
        try:
            self._execute_definition(source)
        finally:
            self._pure_stack.pop()
        return self._resolve_output(source_id, port)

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
        self._outputs[node.id] = tuple(cache)

    def _execute_definition(self, node: BoundNode) -> None:
        definition = node.definition
        assert definition is not None
        self._bump_step()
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
            try:
                subresult = run_stateless_graph(
                    node.subgraph, inputs, max_steps=self._max_steps
                )
            except StatelessExecutionError as exc:
                raise StatelessExecutionError(
                    str(exc),
                    node_id=node.id,
                    node_name=node.name,
                    original_type=exc.original_type,
                    traceback_text=exc.traceback_text,
                ) from exc
            outputs = subresult.outputs
            expected = len(node.normal_data_outputs)
            if len(outputs) != expected:
                raise StatelessExecutionError(
                    f"graph node '{node.id}' ({node.name}) inner graph returned "
                    f"{len(outputs)} value(s) but the node declares {expected} output(s)",
                    node_id=node.id,
                    node_name=node.name,
                )
        else:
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
                    self._records.append(
                        StatelessExecutionRecord(
                            node.id, node.name, inputs, (), error=message
                        )
                    )
                    self._emit_exec_output(node, node.error_exec_output.ordinal)
                    return
                raise StatelessExecutionError(
                    f"node '{node.id}' ({node.name}) failed: {message}",
                    node_id=node.id,
                    node_name=node.name,
                    original_type=exc.exception_type,
                    traceback_text=(
                        exc.traceback_text if isinstance(exc, NodeInvocationError) else None
                    ),
                ) from exc
        self._store_outputs(node, outputs)
        self._records.append(
            StatelessExecutionRecord(node.id, node.name, inputs, outputs)
        )
        for binding in sorted(node.exec_outputs, key=lambda b: b.ordinal):
            self._emit_exec_output(node, binding.ordinal)

    def _emit_exec_output(self, node: BoundNode, ordinal: int) -> None:
        wire = self._exec_output_wires.get((node.id, ordinal))
        if wire is not None:
            self._exec_queue.append(wire.target_node_id)

    def _execute_branch(self, node: BoundNode) -> None:
        self._bump_step()
        condition_binding = next(
            (b for b in node.data_inputs if b.name == "condition"), None
        )
        if condition_binding is None:
            raise StatelessExecutionError(
                f"branch node '{node.id}' needs a 'condition' data input",
                node_id=node.id,
                node_name=node.name,
            )
        value = self._resolve_input(node, condition_binding.ordinal)
        if not isinstance(value, bool):
            raise StatelessExecutionError(
                f"branch node '{node.id}' condition must be bool, got "
                f"{type(value).__name__}",
                node_id=node.id,
                node_name=node.name,
            )
        self._records.append(
            StatelessExecutionRecord(node.id, node.name, (value,), ())
        )
        self._emit_exec_output(node, 0 if value else 1)

    def _execute_return(self, node: BoundNode) -> None:
        bindings = sorted(node.data_inputs, key=lambda b: b.ordinal)
        names = tuple(binding.name for binding in bindings)
        values = tuple(
            self._resolve_input(node, binding.ordinal) for binding in bindings
        )
        raise _ReturnTriggered(names, values)

    def _triggered_node(self, node: BoundNode) -> None:
        if node.is_start:
            raise StatelessExecutionError(
                f"start node '{node.id}' cannot be triggered as an ordinary node"
            )
        if node.is_return:
            self._execute_return(node)
            return
        if node.is_branch:
            self._execute_branch(node)
            return
        if node.definition is not None:
            self._execute_definition(node)
            return
        if node.is_literal:
            self._bump_step()
            value = parse_literal_value(node.literal_value or "")
            self._outputs[node.id] = (value,)
            self._records.append(
                StatelessExecutionRecord(node.id, node.name, (), (value,))
            )
            return
        raise StatelessExecutionError(
            f"node '{node.id}' ({node.name}) is not supported by the stateless "
            "interpreter yet",
            node_id=node.id,
            node_name=node.name,
        )

    def run(self, inputs: tuple[object, ...] = ()) -> StatelessRunResult:
        try:
            start = self._graph.start_node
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
            cache[binding.ordinal] = value
        self._outputs[start.id] = tuple(cache)
        self._exec_queue: deque[str] = deque()
        for binding in sorted(start.exec_outputs, key=lambda b: b.ordinal):
            self._emit_exec_output(start, binding.ordinal)
        while self._exec_queue:
            node_id = self._exec_queue.popleft()
            node = self._nodes.get(node_id)
            if node is None:
                raise StatelessExecutionError(
                    f"exec wire targets unknown node '{node_id}'"
                )
            try:
                self._triggered_node(node)
            except _ReturnTriggered as returned:
                return StatelessRunResult(
                    output_names=returned.names,
                    outputs=returned.values,
                    records=tuple(self._records),
                )
        raise StatelessExecutionError(
            "graph finished without reaching a return node"
        )


def run_stateless_graph(
    graph: BoundGraph,
    inputs: tuple[object, ...] = (),
    *,
    max_steps: int | None = None,
) -> StatelessRunResult:
    """Interpret a bound graph using stateless node calls."""
    return _StatelessInterpreter(graph, max_steps=max_steps).run(tuple(inputs))
