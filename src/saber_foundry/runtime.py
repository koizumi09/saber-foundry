"""In-process Python execution over a validated BoundGraph."""

from __future__ import annotations

import importlib.util
import itertools
import sys
import traceback
from dataclasses import dataclass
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


class _Runtime:
    def __init__(self, graph: BoundGraph) -> None:
        self._graph = graph
        self._nodes: dict[str, BoundNode] = {node.id: node for node in graph.nodes}
        self._data_input_wires: dict[tuple[str, int], BoundWire] = {}
        self._exec_output_wires: dict[tuple[str, int], BoundWire] = {}
        self._cached_outputs: dict[str, tuple[object, ...]] = {}
        self._records: list[ExecutionRecord] = []
        self._modules: dict[Path, ModuleType] = {}
        self._active_exec: list[str] = []
        self._active_pure: list[str] = []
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

    def _trigger_start(self) -> None:
        try:
            start = self._graph.start_node
        except BindError as exc:
            raise ExecutionError(str(exc)) from exc
        for binding in start.exec_outputs:
            wire = self._exec_output_wires.get((start.id, binding.ordinal))
            if wire is not None:
                self._trigger_exec(wire.target_node_id, wire.target_port)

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
        self._cached_outputs[start.id] = tuple(cache)

    def _return_output_names(self) -> tuple[str, ...]:
        return_nodes = self._graph.return_nodes
        if not return_nodes:
            return ()
        bindings = sorted(return_nodes[0].data_inputs, key=lambda binding: binding.ordinal)
        return tuple(binding.name for binding in bindings)

    def run(self, inputs: tuple[object, ...] = ()) -> RunResult:
        if inputs:
            self._seed_start_inputs(inputs)
        try:
            self._trigger_start()
        except _ReturnSignal as signal:
            return RunResult(
                records=tuple(self._records),
                outputs=signal.values,
                output_names=self._return_output_names(),
            )
        if self._graph.return_nodes:
            raise ExecutionError("graph finished without reaching a return node")
        return RunResult(records=tuple(self._records))

    def run_subgraph(self, start_values: tuple[object, ...]) -> tuple[object, ...]:
        self._seed_start_inputs(start_values)
        try:
            self._trigger_start()
        except _ReturnSignal as signal:
            return signal.values
        raise ExecutionError("inner graph finished without reaching a return node")

    def _has_exec_pins(self, node: BoundNode) -> bool:
        return bool(node.exec_inputs or node.exec_outputs)

    def _node_label(self, node: BoundNode) -> str:
        return f"{node.name} ({node.id})"

    def _trigger_exec(self, node_id: str, input_port: int) -> None:
        node = self._nodes.get(node_id)
        if node is None:
            raise ExecutionError(f"execution reached unknown node '{node_id}'")
        if node.is_start:
            raise ExecutionError(
                f"built-in start node '{node.id}' cannot be triggered by a wire"
            )
        if not any(binding.ordinal == input_port for binding in node.exec_inputs):
            raise ExecutionError(
                f"node '{node.id}' ({node.name}) has no exec input port {input_port}"
            )
        if node.id in self._active_exec:
            start_index = self._active_exec.index(node.id)
            cycle = self._active_exec[start_index:] + [node.id]
            chain = " -> ".join(self._node_label(self._nodes[nid]) for nid in cycle)
            raise ExecutionError(f"control-flow cycle detected: {chain}")

        self._active_exec.append(node.id)
        try:
            outcome = self._execute_node(node)
            self._cached_outputs[node.id] = outcome.outputs
            for port in outcome.exec_ports:
                wire = self._exec_output_wires.get((node.id, port))
                if wire is not None:
                    self._trigger_exec(wire.target_node_id, wire.target_port)
        finally:
            self._active_exec.pop()

    def _execute_node(self, node: BoundNode) -> _ExecutionOutcome:
        if node.is_start:
            raise ExecutionError("built-in start node has no implementation")
        if node.is_return:
            bindings = sorted(node.data_inputs, key=lambda binding: binding.ordinal)
            inputs = tuple(
                self._resolve_input(node, binding.ordinal) for binding in bindings
            )
            raise _ReturnSignal(inputs)
        if node.is_branch:
            return self._execute_branch(node)
        if node.is_literal:
            if node.literal_value is None:
                raise ExecutionError(
                    f"built-in literal node '{node.id}' has no text value"
                )
            value: object = parse_literal_value(node.literal_value)
            self._records.append(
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
            inputs = tuple(self._resolve_input(node, binding.ordinal) for binding in bindings)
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
        self._records.append(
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
        self._records.append(
            ExecutionRecord(
                node_id=node.id,
                node_name=node.name,
                inputs=inputs,
                outputs=(),
                error=message,
            )
        )
        return _ExecutionOutcome(outputs=cached, exec_ports=(error_exec.ordinal,))

    def _execute_branch(self, node: BoundNode) -> _ExecutionOutcome:
        if len(node.exec_inputs) != 1 or len(node.exec_outputs) != 2:
            raise ExecutionError(
                f"built-in branch node '{node.id}' has an invalid exec pin layout"
            )
        bindings = sorted(node.data_inputs, key=lambda binding: binding.ordinal)
        if len(bindings) != 1 or bindings[0].name != "condition":
            raise ExecutionError(
                f"built-in branch node '{node.id}' must have a single 'condition' data input"
            )
        value = self._resolve_input(node, bindings[0].ordinal)
        if not isinstance(value, bool):
            raise ExecutionError(
                f"built-in branch node '{node.id}' condition must be bool, "
                f"got {type(value).__name__}"
            )
        self._records.append(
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

    def _resolve_input(self, node: BoundNode, input_port: int) -> object:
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
        return self._resolve_output(wire.source_node_id, wire.source_port)

    def _resolve_output(self, node_id: str, output_port: int) -> object:
        node = self._nodes.get(node_id)
        if node is None:
            raise ExecutionError(f"wire reads output of unknown node '{node_id}'")
        if not 0 <= output_port < len(node.data_outputs):
            raise ExecutionError(
                f"node '{node.id}' ({node.name}) has no data output port {output_port}"
            )

        if self._has_exec_pins(node):
            cached = self._cached_outputs.get(node_id)
            output = node.data_outputs[output_port]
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
            return value

        if node_id in self._active_pure:
            start_index = self._active_pure.index(node_id)
            cycle = self._active_pure[start_index:] + [node_id]
            chain = " -> ".join(self._node_label(self._nodes[nid]) for nid in cycle)
            raise ExecutionError(f"pure data cycle detected: {chain}")

        self._active_pure.append(node_id)
        try:
            outcome = self._execute_node(node)
        finally:
            self._active_pure.pop()
        return outcome.outputs[output_port]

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
