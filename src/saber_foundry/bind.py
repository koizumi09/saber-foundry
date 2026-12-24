"""Bind a spatial graph to catalog node specs and validate the result."""

from __future__ import annotations

import ast
import json
from collections.abc import Mapping
from dataclasses import dataclass, replace

from .catalog import ExecSpec, NodeKind, NodeSpec, PinSpec
from .diagnostics import Diagnostic
from .extract import (
    Direction,
    GraphNode,
    GraphPin,
    PinKind,
    PinSide,
    SpatialGraph,
)

_START_TITLE = "start"
_RETURN_TITLE = "return"
_RETURN_EXEC = ExecSpec(inputs=1, outputs=0)
_BRANCH_TITLE = "branch"
_BRANCH_EXEC = ExecSpec(inputs=1, outputs=2)
_BRANCH_INPUTS = (PinSpec(name="condition", type="bool"),)
_BRANCH_OUTPUTS: tuple[PinSpec, ...] = ()
_FORK_TITLE = "fork"
_FORK_EXEC = ExecSpec(inputs=1, outputs=2)
_JOIN_TITLE = "join"
_JOIN_EXEC = ExecSpec(inputs=2, outputs=1)
_SEQUENCE_TITLE = "sequence"
_EMIT_TITLE = "emit"
_LISTEN_TITLE = "listen"
_EMIT_EXEC = ExecSpec(inputs=1, outputs=1)
_LISTEN_EXEC = ExecSpec(inputs=0, outputs=1)
_EVENT_PAYLOAD = PinSpec(name="payload", type="any")
_LITERAL_TITLE = "literal"
_LITERAL_OUTPUTS = (PinSpec(name="value", type="any"),)
BUILTIN_NODE_TITLES = frozenset(
    {
        _START_TITLE,
        _RETURN_TITLE,
        _BRANCH_TITLE,
        _FORK_TITLE,
        _JOIN_TITLE,
        _SEQUENCE_TITLE,
        _EMIT_TITLE,
        _LISTEN_TITLE,
        _LITERAL_TITLE,
    }
)


def parse_literal_value(text: str) -> object:
    """Evaluate a literal's text as a Python literal, falling back to raw text."""
    try:
        return ast.literal_eval(text)
    except (ValueError, SyntaxError, MemoryError, RecursionError):
        return text


def literal_type_name(value: object) -> str:
    """Map a parsed literal value to the portable type name used by catalogs."""
    name = type(value).__name__
    return "string" if name == "str" else name


def infer_literal_type(text: str) -> str:
    return literal_type_name(parse_literal_value(text))


class BindError(Exception):
    """Raised if the binding stage is invoked with invalid internal inputs."""


@dataclass(frozen=True, slots=True)
class ExecPinBinding:
    pin_id: str
    ordinal: int
    is_error: bool = False


@dataclass(frozen=True, slots=True)
class DataPinBinding:
    pin_id: str
    name: str
    ordinal: int
    type: str
    is_error: bool = False


@dataclass(frozen=True, slots=True)
class BoundNode:
    id: str
    name: str
    is_start: bool
    definition: NodeSpec | None
    direction: Direction
    exec_inputs: tuple[ExecPinBinding, ...]
    exec_outputs: tuple[ExecPinBinding, ...]
    data_inputs: tuple[DataPinBinding, ...]
    data_outputs: tuple[DataPinBinding, ...]
    subgraph: BoundGraph | None = None
    literal_value: str | None = None
    event_name: str | None = None
    event_mode: str | None = None
    event_listeners: tuple[str, ...] = ()

    @property
    def is_branch(self) -> bool:
        return self.name == _BRANCH_TITLE and not self.is_start and self.definition is None

    @property
    def is_literal(self) -> bool:
        return self.name == _LITERAL_TITLE and not self.is_start and self.definition is None

    @property
    def is_return(self) -> bool:
        return (
            self.name == _RETURN_TITLE
            and not self.is_start
            and self.definition is None
            and self.subgraph is None
        )

    @property
    def is_graph(self) -> bool:
        return (
            self.definition is not None
            and self.definition.kind is NodeKind.GRAPH
        )

    @property
    def is_fork(self) -> bool:
        return self.name == _FORK_TITLE and not self.is_start and self.definition is None

    @property
    def is_join(self) -> bool:
        return self.name == _JOIN_TITLE and not self.is_start and self.definition is None

    @property
    def is_sequence(self) -> bool:
        return self.name == _SEQUENCE_TITLE and not self.is_start and self.definition is None

    @property
    def is_emit(self) -> bool:
        return self.name == _EMIT_TITLE and not self.is_start and self.definition is None

    @property
    def is_listener(self) -> bool:
        return self.name == _LISTEN_TITLE and not self.is_start and self.definition is None

    @property
    def normal_exec_outputs(self) -> tuple[ExecPinBinding, ...]:
        return tuple(binding for binding in self.exec_outputs if not binding.is_error)

    @property
    def error_exec_output(self) -> ExecPinBinding | None:
        return next((binding for binding in self.exec_outputs if binding.is_error), None)

    @property
    def normal_data_outputs(self) -> tuple[DataPinBinding, ...]:
        return tuple(binding for binding in self.data_outputs if not binding.is_error)

    @property
    def error_output(self) -> DataPinBinding | None:
        return next((binding for binding in self.data_outputs if binding.is_error), None)


@dataclass(frozen=True, slots=True)
class BoundWire:
    id: str
    kind: PinKind
    source_node_id: str
    source_pin_id: str
    source_port: int
    target_node_id: str
    target_pin_id: str
    target_port: int
    data_type: str | None


@dataclass(frozen=True, slots=True)
class BoundGraph:
    nodes: tuple[BoundNode, ...]
    wires: tuple[BoundWire, ...]

    @property
    def start_node(self) -> BoundNode:
        for node in self.nodes:
            if node.is_start:
                return node
        raise BindError("validated graph has no start node")

    @property
    def return_nodes(self) -> tuple[BoundNode, ...]:
        return tuple(node for node in self.nodes if node.is_return)


@dataclass(frozen=True, slots=True)
class GraphSignature:
    inputs: tuple[PinSpec, ...]
    outputs: tuple[PinSpec, ...]


@dataclass(frozen=True, slots=True)
class BindingResult:
    graph: BoundGraph | None
    diagnostics: tuple[Diagnostic, ...]

    @property
    def ok(self) -> bool:
        return self.graph is not None


@dataclass(frozen=True, slots=True)
class _PinInfo:
    pin_id: str
    node_id: str
    node_title: str
    kind: PinKind
    side: PinSide
    ordinal: int
    data_type: str | None
    pin_name: str | None


def _diag(
    diagnostics: list[Diagnostic], code: str, message: str, element_id: str | None = None
) -> None:
    diagnostics.append(Diagnostic(code=code, message=message, element_id=element_id))


def _warn(
    diagnostics: list[Diagnostic], code: str, message: str, element_id: str | None = None
) -> None:
    diagnostics.append(
        Diagnostic(
            code=code,
            message=message,
            element_id=element_id,
            severity="warning",
        )
    )


def _node_has_exec_pins(node: BoundNode) -> bool:
    return bool(node.exec_inputs or node.exec_outputs)


def _graph_warnings(graph: BoundGraph) -> list[Diagnostic]:
    diagnostics: list[Diagnostic] = []
    nodes = {node.id: node for node in graph.nodes}
    if not nodes:
        return diagnostics

    start = graph.start_node
    exec_from: dict[str, list[BoundWire]] = {}
    data_to: dict[str, list[BoundWire]] = {}
    incoming_exec: set[tuple[str, int]] = set()
    incoming_data: set[tuple[str, int]] = set()
    for wire in graph.wires:
        if wire.kind is PinKind.EXEC:
            exec_from.setdefault(wire.source_node_id, []).append(wire)
            incoming_exec.add((wire.target_node_id, wire.target_port))
        else:
            data_to.setdefault(wire.target_node_id, []).append(wire)
            incoming_data.add((wire.target_node_id, wire.target_port))

    roots = [start.id] + [
        node.id for node in graph.nodes if node.is_listener
    ]
    reachable: set[str] = set(roots)
    queue: list[str] = list(roots)
    while queue:
        node_id = queue.pop()
        for wire in exec_from.get(node_id, ()):
            if wire.target_node_id not in reachable:
                reachable.add(wire.target_node_id)
                queue.append(wire.target_node_id)
        for wire in data_to.get(node_id, ()):
            source = nodes[wire.source_node_id]
            if not _node_has_exec_pins(source) and source.id not in reachable:
                reachable.add(source.id)
                queue.append(source.id)

    for node in graph.nodes:
        if node.id not in reachable:
            _warn(
                diagnostics,
                "orphaned-node",
                f"node '{node.id}' ({node.name}) is not reachable from start",
                node.id,
            )

    for wire in graph.wires:
        if (
            wire.source_node_id not in reachable
            or wire.target_node_id not in reachable
        ):
            _warn(
                diagnostics,
                "disconnected-wire",
                f"wire '{wire.id}' connects to a node that is not reachable from start",
                wire.id,
            )

    for node in graph.nodes:
        if node.id not in reachable:
            continue
        for binding in node.exec_inputs:
            if (node.id, binding.ordinal) not in incoming_exec:
                _warn(
                    diagnostics,
                    "unconnected-input",
                    f"exec input pin '{binding.pin_id}' of node '{node.id}' ({node.name}) "
                    "has no incoming wire",
                    binding.pin_id,
                )
        for binding in node.data_inputs:
            if node.is_emit and binding.name == "payload":
                continue
            if (node.id, binding.ordinal) not in incoming_data:
                _warn(
                    diagnostics,
                    "unconnected-input",
                    f"data input '{binding.name}' pin '{binding.pin_id}' of node "
                    f"'{node.id}' ({node.name}) has no incoming wire",
                    binding.pin_id,
                )

    return diagnostics


def _pins(
    node: GraphNode, kind: PinKind, side: PinSide
) -> list[GraphPin]:
    return [pin for pin in node.pins if pin.kind is kind and pin.side is side]


def _side_name(side: PinSide) -> str:
    return "input" if side is PinSide.INPUT else "output"


def _bind_exec_side(
    node: GraphNode,
    side: PinSide,
    spatial_pins: list[GraphPin],
    expected_count: int,
    diagnostics: list[Diagnostic],
    pin_infos: dict[str, _PinInfo],
    *,
    error_last: bool = False,
) -> tuple[ExecPinBinding, ...]:
    side_name = _side_name(side)
    count_code = (
        "exec-input-count-mismatch"
        if side is PinSide.INPUT
        else "exec-output-count-mismatch"
    )
    if len(spatial_pins) != expected_count:
        _diag(
            diagnostics,
            count_code,
            f"node '{node.id}' ({node.title}) has {len(spatial_pins)} exec {side_name} pin(s) "
            f"but catalog expects {expected_count}",
            node.id,
        )
        return ()
    if expected_count == 0:
        return ()

    if expected_count == 1:
        pin = spatial_pins[0]
        binding = ExecPinBinding(pin_id=pin.id, ordinal=0, is_error=error_last)
        pin_infos[pin.id] = _PinInfo(
            pin_id=pin.id,
            node_id=node.id,
            node_title=node.title,
            kind=PinKind.EXEC,
            side=side,
            ordinal=0,
            data_type=None,
            pin_name=None,
        )
        return (binding,)

    parsed: list[tuple[int, GraphPin]] = []
    seen_values: dict[int, str] = {}
    valid = True
    for pin in spatial_pins:
        if pin.label is None:
            _diag(
                diagnostics,
                "exec-pin-missing-label",
                f"exec {side_name} pin '{pin.id}' on node '{node.id}' ({node.title}) "
                "needs a numeric ordering label",
                pin.id,
            )
            valid = False
            continue
        label = pin.label.strip()
        if not label.isascii() or not label.isdigit():
            _diag(
                diagnostics,
                "exec-pin-non-numeric-label",
                f"exec {side_name} pin '{pin.id}' on node '{node.id}' ({node.title}) "
                f"has non-numeric label '{pin.label}'",
                pin.id,
            )
            valid = False
            continue
        value = int(label)
        if value in seen_values:
            _diag(
                diagnostics,
                "exec-pin-duplicate-label",
                f"exec {side_name} pin '{pin.id}' on node '{node.id}' ({node.title}) "
                f"reuses ordering value {value} from pin '{seen_values[value]}'",
                pin.id,
            )
            valid = False
            continue
        seen_values[value] = pin.id
        parsed.append((value, pin))

    if not valid or len(parsed) != expected_count:
        return ()

    parsed.sort(key=lambda item: item[0])
    bindings: list[ExecPinBinding] = []
    for ordinal, (_, pin) in enumerate(parsed):
        bindings.append(
            ExecPinBinding(
                pin_id=pin.id,
                ordinal=ordinal,
                is_error=error_last and ordinal == expected_count - 1,
            )
        )
        pin_infos[pin.id] = _PinInfo(
            pin_id=pin.id,
            node_id=node.id,
            node_title=node.title,
            kind=PinKind.EXEC,
            side=side,
            ordinal=ordinal,
            data_type=None,
            pin_name=None,
        )
    return tuple(bindings)


def _bind_data_side(
    node: GraphNode,
    side: PinSide,
    spatial_pins: list[GraphPin],
    specs: tuple[PinSpec, ...],
    diagnostics: list[Diagnostic],
    pin_infos: dict[str, _PinInfo],
    *,
    error_last: bool = False,
) -> tuple[DataPinBinding, ...]:
    side_name = _side_name(side)
    count_code = (
        "data-input-count-mismatch"
        if side is PinSide.INPUT
        else "data-output-count-mismatch"
    )
    if len(spatial_pins) != len(specs):
        _diag(
            diagnostics,
            count_code,
            f"node '{node.id}' ({node.title}) has {len(spatial_pins)} data {side_name} pin(s) "
            f"but catalog expects {len(specs)}",
            node.id,
        )
        return ()
    if not specs:
        return ()

    spec_by_name = {spec.name: (ordinal, spec) for ordinal, spec in enumerate(specs)}

    if len(specs) == 1:
        spec = specs[0]
        pin = spatial_pins[0]
        if pin.label is not None and pin.label != spec.name:
            _diag(
                diagnostics,
                "data-label-mismatch",
                f"data {side_name} pin '{pin.id}' on node '{node.id}' ({node.title}) is labeled "
                f"'{pin.label}' but catalog expects '{spec.name}'",
                pin.id,
            )
            return ()
        binding = DataPinBinding(
            pin_id=pin.id,
            name=spec.name,
            ordinal=0,
            type=spec.type,
            is_error=error_last,
        )
        pin_infos[pin.id] = _PinInfo(
            pin_id=pin.id,
            node_id=node.id,
            node_title=node.title,
            kind=PinKind.DATA,
            side=side,
            ordinal=0,
            data_type=spec.type,
            pin_name=spec.name,
        )
        return (binding,)

    expected_names = ", ".join(f"'{spec.name}'" for spec in specs)
    seen_labels: set[str] = set()
    bindings_by_ordinal: dict[int, DataPinBinding] = {}
    for pin in spatial_pins:
        if pin.label is None:
            _diag(
                diagnostics,
                "data-pin-missing-label",
                f"data {side_name} pin '{pin.id}' on node '{node.id}' ({node.title}) needs a label; "
                f"expected one of {expected_names}",
                pin.id,
            )
            continue
        label = pin.label.strip()
        if label in seen_labels:
            _diag(
                diagnostics,
                "data-pin-duplicate-label",
                f"data {side_name} pin '{pin.id}' on node '{node.id}' ({node.title}) duplicates "
                f"label '{label}'",
                pin.id,
            )
            continue
        spec_entry = spec_by_name.get(label)
        if spec_entry is None:
            _diag(
                diagnostics,
                "data-pin-unknown-label",
                f"data {side_name} pin '{pin.id}' on node '{node.id}' ({node.title}) is labeled "
                f"'{label}', which is not in the catalog's {side_name}s: {expected_names}",
                pin.id,
            )
            continue
        seen_labels.add(label)
        ordinal, spec = spec_entry
        binding = DataPinBinding(
            pin_id=pin.id,
            name=spec.name,
            ordinal=ordinal,
            type=spec.type,
            is_error=error_last and ordinal == len(specs) - 1,
        )
        bindings_by_ordinal[ordinal] = binding
        pin_infos[pin.id] = _PinInfo(
            pin_id=pin.id,
            node_id=node.id,
            node_title=node.title,
            kind=PinKind.DATA,
            side=side,
            ordinal=ordinal,
            data_type=spec.type,
            pin_name=spec.name,
        )
    return tuple(bindings_by_ordinal[ordinal] for ordinal in sorted(bindings_by_ordinal))


def _bind_standard_node(
    node: GraphNode,
    *,
    name: str,
    exec_spec: ExecSpec,
    input_specs: tuple[PinSpec, ...],
    output_specs: tuple[PinSpec, ...],
    error_spec: PinSpec | None = None,
    definition: NodeSpec | None,
    diagnostics: list[Diagnostic],
    pin_infos: dict[str, _PinInfo],
    subgraph: BoundGraph | None = None,
) -> BoundNode:
    error_exec_count = 1 if error_spec is not None else 0
    exec_inputs = _bind_exec_side(
        node,
        PinSide.INPUT,
        _pins(node, PinKind.EXEC, PinSide.INPUT),
        exec_spec.inputs,
        diagnostics,
        pin_infos,
    )
    exec_outputs = _bind_exec_side(
        node,
        PinSide.OUTPUT,
        _pins(node, PinKind.EXEC, PinSide.OUTPUT),
        exec_spec.outputs + error_exec_count,
        diagnostics,
        pin_infos,
        error_last=error_spec is not None,
    )
    data_inputs = _bind_data_side(
        node,
        PinSide.INPUT,
        _pins(node, PinKind.DATA, PinSide.INPUT),
        input_specs,
        diagnostics,
        pin_infos,
    )
    combined_output_specs = output_specs + ((error_spec,) if error_spec is not None else ())
    data_outputs = _bind_data_side(
        node,
        PinSide.OUTPUT,
        _pins(node, PinKind.DATA, PinSide.OUTPUT),
        combined_output_specs,
        diagnostics,
        pin_infos,
        error_last=error_spec is not None,
    )
    return BoundNode(
        id=node.id,
        name=name,
        is_start=False,
        definition=definition,
        direction=node.direction,
        exec_inputs=exec_inputs,
        exec_outputs=exec_outputs,
        data_inputs=data_inputs,
        data_outputs=data_outputs,
        subgraph=subgraph,
    )


def _bind_catalog_node(
    node: GraphNode,
    spec: NodeSpec,
    diagnostics: list[Diagnostic],
    pin_infos: dict[str, _PinInfo],
    *,
    subgraph: BoundGraph | None = None,
) -> BoundNode:
    return _bind_standard_node(
        node,
        name=node.title,
        exec_spec=spec.exec,
        input_specs=spec.inputs,
        output_specs=spec.outputs,
        error_spec=spec.error,
        definition=spec,
        diagnostics=diagnostics,
        pin_infos=pin_infos,
        subgraph=subgraph,
    )


def _bind_return_data_inputs(
    node: GraphNode,
    data_inputs: list[GraphPin],
    specs: tuple[PinSpec, ...],
    diagnostics: list[Diagnostic],
    pin_infos: dict[str, _PinInfo],
) -> tuple[DataPinBinding, ...]:
    if len(data_inputs) != len(specs):
        _diag(
            diagnostics,
            "data-input-count-mismatch",
            f"node '{node.id}' ({node.title}) has {len(data_inputs)} data input pin(s) "
            f"but catalog expects {len(specs)}",
            node.id,
        )
        return ()
    if not specs:
        return ()

    spec_by_name = {spec.name: (ordinal, spec) for ordinal, spec in enumerate(specs)}
    expected_names = ", ".join(f"'{spec.name}'" for spec in specs)
    seen_labels: set[str] = set()
    bindings_by_ordinal: dict[int, DataPinBinding] = {}
    for pin in data_inputs:
        if pin.label is None or not pin.label.strip():
            _diag(
                diagnostics,
                "data-pin-missing-label",
                f"data input pin '{pin.id}' on node '{node.id}' ({node.title}) "
                f"needs a label; expected one of {expected_names}",
                pin.id,
            )
            continue
        name, declared_type = _parse_start_input_label(pin.label)
        if name in seen_labels:
            _diag(
                diagnostics,
                "data-pin-duplicate-label",
                f"data input pin '{pin.id}' on node '{node.id}' ({node.title}) duplicates "
                f"label '{name}'",
                pin.id,
            )
            continue
        spec_entry = spec_by_name.get(name)
        if spec_entry is None:
            if len(specs) == 1:
                _diag(
                    diagnostics,
                    "data-label-mismatch",
                    f"data input pin '{pin.id}' on node '{node.id}' ({node.title}) is "
                    f"labeled '{name}' but catalog expects '{specs[0].name}'",
                    pin.id,
                )
            else:
                _diag(
                    diagnostics,
                    "data-pin-unknown-label",
                    f"data input pin '{pin.id}' on node '{node.id}' ({node.title}) is "
                    f"labeled '{name}', which is not in the catalog's outputs: "
                    f"{expected_names}",
                    pin.id,
                )
            continue
        ordinal, spec = spec_entry
        if declared_type is not None and declared_type != spec.type:
            _diag(
                diagnostics,
                "return-output-type-mismatch",
                f"data input pin '{pin.id}' on node '{node.id}' ({node.title}) declares "
                f"type '{declared_type}' for output '{spec.name}' but the graph signature "
                f"expects '{spec.type}'",
                pin.id,
            )
            continue
        seen_labels.add(name)
        binding = DataPinBinding(
            pin_id=pin.id,
            name=spec.name,
            ordinal=ordinal,
            type=spec.type,
        )
        bindings_by_ordinal[ordinal] = binding
        pin_infos[pin.id] = _PinInfo(
            pin_id=pin.id,
            node_id=node.id,
            node_title=node.title,
            kind=PinKind.DATA,
            side=PinSide.INPUT,
            ordinal=ordinal,
            data_type=spec.type,
            pin_name=spec.name,
        )
    return tuple(bindings_by_ordinal[ordinal] for ordinal in sorted(bindings_by_ordinal))


def _bind_return_node(
    node: GraphNode,
    signature: GraphSignature,
    diagnostics: list[Diagnostic],
    pin_infos: dict[str, _PinInfo],
) -> BoundNode:
    exec_inputs = _bind_exec_side(
        node,
        PinSide.INPUT,
        _pins(node, PinKind.EXEC, PinSide.INPUT),
        _RETURN_EXEC.inputs,
        diagnostics,
        pin_infos,
    )
    exec_outputs = _bind_exec_side(
        node,
        PinSide.OUTPUT,
        _pins(node, PinKind.EXEC, PinSide.OUTPUT),
        _RETURN_EXEC.outputs,
        diagnostics,
        pin_infos,
    )
    data_inputs = _bind_return_data_inputs(
        node,
        _pins(node, PinKind.DATA, PinSide.INPUT),
        signature.outputs,
        diagnostics,
        pin_infos,
    )
    data_outputs = _bind_data_side(
        node,
        PinSide.OUTPUT,
        _pins(node, PinKind.DATA, PinSide.OUTPUT),
        (),
        diagnostics,
        pin_infos,
    )
    return BoundNode(
        id=node.id,
        name=_RETURN_TITLE,
        is_start=False,
        definition=None,
        direction=node.direction,
        exec_inputs=exec_inputs,
        exec_outputs=exec_outputs,
        data_inputs=data_inputs,
        data_outputs=data_outputs,
    )


def _bind_branch_node(
    node: GraphNode,
    diagnostics: list[Diagnostic],
    pin_infos: dict[str, _PinInfo],
) -> BoundNode:
    return _bind_standard_node(
        node,
        name=_BRANCH_TITLE,
        exec_spec=_BRANCH_EXEC,
        input_specs=_BRANCH_INPUTS,
        output_specs=_BRANCH_OUTPUTS,
        error_spec=None,
        definition=None,
        diagnostics=diagnostics,
        pin_infos=pin_infos,
    )


def _bind_fork_node(
    node: GraphNode,
    diagnostics: list[Diagnostic],
    pin_infos: dict[str, _PinInfo],
) -> BoundNode:
    exec_inputs = _bind_exec_side(
        node,
        PinSide.INPUT,
        _pins(node, PinKind.EXEC, PinSide.INPUT),
        _FORK_EXEC.inputs,
        diagnostics,
        pin_infos,
    )
    output_pins = _pins(node, PinKind.EXEC, PinSide.OUTPUT)
    if len(output_pins) < 2:
        _diag(
            diagnostics,
            "exec-output-count-mismatch",
            f"node '{node.id}' ({node.title}) must have at least 2 exec output pins, "
            f"found {len(output_pins)}",
            node.id,
        )
        exec_outputs: tuple[ExecPinBinding, ...] = ()
    else:
        exec_outputs = _bind_exec_side(
            node,
            PinSide.OUTPUT,
            output_pins,
            len(output_pins),
            diagnostics,
            pin_infos,
        )
    data_inputs = _bind_data_side(
        node,
        PinSide.INPUT,
        _pins(node, PinKind.DATA, PinSide.INPUT),
        (),
        diagnostics,
        pin_infos,
    )
    data_outputs = _bind_data_side(
        node,
        PinSide.OUTPUT,
        _pins(node, PinKind.DATA, PinSide.OUTPUT),
        (),
        diagnostics,
        pin_infos,
    )
    return BoundNode(
        id=node.id,
        name=_FORK_TITLE,
        is_start=False,
        definition=None,
        direction=node.direction,
        exec_inputs=exec_inputs,
        exec_outputs=exec_outputs,
        data_inputs=data_inputs,
        data_outputs=data_outputs,
    )


def _bind_join_node(
    node: GraphNode,
    diagnostics: list[Diagnostic],
    pin_infos: dict[str, _PinInfo],
) -> BoundNode:
    input_pins = _pins(node, PinKind.EXEC, PinSide.INPUT)
    if len(input_pins) < 2:
        _diag(
            diagnostics,
            "exec-input-count-mismatch",
            f"node '{node.id}' ({node.title}) must have at least 2 exec input pins, "
            f"found {len(input_pins)}",
            node.id,
        )
        exec_inputs: tuple[ExecPinBinding, ...] = ()
    else:
        exec_inputs = _bind_exec_side(
            node,
            PinSide.INPUT,
            input_pins,
            len(input_pins),
            diagnostics,
            pin_infos,
        )
    exec_outputs = _bind_exec_side(
        node,
        PinSide.OUTPUT,
        _pins(node, PinKind.EXEC, PinSide.OUTPUT),
        _JOIN_EXEC.outputs,
        diagnostics,
        pin_infos,
    )
    data_inputs = _bind_data_side(
        node,
        PinSide.INPUT,
        _pins(node, PinKind.DATA, PinSide.INPUT),
        (),
        diagnostics,
        pin_infos,
    )
    data_outputs = _bind_data_side(
        node,
        PinSide.OUTPUT,
        _pins(node, PinKind.DATA, PinSide.OUTPUT),
        (),
        diagnostics,
        pin_infos,
    )
    return BoundNode(
        id=node.id,
        name=_JOIN_TITLE,
        is_start=False,
        definition=None,
        direction=node.direction,
        exec_inputs=exec_inputs,
        exec_outputs=exec_outputs,
        data_inputs=data_inputs,
        data_outputs=data_outputs,
    )


def _bind_sequence_node(
    node: GraphNode,
    diagnostics: list[Diagnostic],
    pin_infos: dict[str, _PinInfo],
) -> BoundNode:
    exec_inputs = _bind_exec_side(
        node,
        PinSide.INPUT,
        _pins(node, PinKind.EXEC, PinSide.INPUT),
        1,
        diagnostics,
        pin_infos,
    )
    output_pins = _pins(node, PinKind.EXEC, PinSide.OUTPUT)
    if len(output_pins) < 2:
        _diag(
            diagnostics,
            "exec-output-count-mismatch",
            f"node '{node.id}' ({node.title}) must have at least 2 exec output pins, "
            f"found {len(output_pins)}",
            node.id,
        )
        exec_outputs: tuple[ExecPinBinding, ...] = ()
    else:
        exec_outputs = _bind_exec_side(
            node,
            PinSide.OUTPUT,
            output_pins,
            len(output_pins),
            diagnostics,
            pin_infos,
        )
    data_inputs = _bind_data_side(
        node,
        PinSide.INPUT,
        _pins(node, PinKind.DATA, PinSide.INPUT),
        (),
        diagnostics,
        pin_infos,
    )
    data_outputs = _bind_data_side(
        node,
        PinSide.OUTPUT,
        _pins(node, PinKind.DATA, PinSide.OUTPUT),
        (),
        diagnostics,
        pin_infos,
    )
    return BoundNode(
        id=node.id,
        name=_SEQUENCE_TITLE,
        is_start=False,
        definition=None,
        direction=node.direction,
        exec_inputs=exec_inputs,
        exec_outputs=exec_outputs,
        data_inputs=data_inputs,
        data_outputs=data_outputs,
    )


def _parse_event_config(
    node: GraphNode,
    diagnostics: list[Diagnostic],
) -> tuple[str | None, str]:
    if not node.config:
        _diag(
            diagnostics,
            "event-name-missing",
            f"built-in event node '{node.id}' ({node.title}) needs an event name",
            node.id,
        )
        return None, "sequence"
    try:
        parsed = json.loads(node.config)
    except json.JSONDecodeError as exc:
        _diag(
            diagnostics,
            "node-config-invalid",
            f"node '{node.id}' ({node.title}) has invalid Saber config JSON: {exc.msg}",
            node.id,
        )
        return None, "sequence"
    if not isinstance(parsed, dict):
        _diag(
            diagnostics,
            "node-config-invalid",
            f"node '{node.id}' ({node.title}) config must be a JSON object",
            node.id,
        )
        return None, "sequence"
    raw_event = parsed.get("event")
    event_name = raw_event.strip() if isinstance(raw_event, str) else ""
    if not event_name:
        _diag(
            diagnostics,
            "event-name-missing",
            f"built-in event node '{node.id}' ({node.title}) needs a non-empty event name",
            node.id,
        )
        event_name_out = None
    else:
        event_name_out = event_name
    raw_mode = parsed.get("mode", "sequence")
    if raw_mode not in ("sequence", "parallel"):
        _diag(
            diagnostics,
            "event-mode-invalid",
            f"built-in emit node '{node.id}' has invalid event mode {raw_mode!r}; "
            "expected 'sequence' or 'parallel'",
            node.id,
        )
        mode = "sequence"
    else:
        mode = str(raw_mode)
    return event_name_out, mode


def _bind_emit_node(
    node: GraphNode,
    diagnostics: list[Diagnostic],
    pin_infos: dict[str, _PinInfo],
) -> BoundNode:
    bound = _bind_standard_node(
        node,
        name=_EMIT_TITLE,
        exec_spec=_EMIT_EXEC,
        input_specs=(_EVENT_PAYLOAD,),
        output_specs=(),
        error_spec=None,
        definition=None,
        diagnostics=diagnostics,
        pin_infos=pin_infos,
    )
    event_name, event_mode = _parse_event_config(node, diagnostics)
    return replace(bound, event_name=event_name, event_mode=event_mode)


def _bind_listen_node(
    node: GraphNode,
    diagnostics: list[Diagnostic],
    pin_infos: dict[str, _PinInfo],
) -> BoundNode:
    bound = _bind_standard_node(
        node,
        name=_LISTEN_TITLE,
        exec_spec=_LISTEN_EXEC,
        input_specs=(),
        output_specs=(_EVENT_PAYLOAD,),
        error_spec=None,
        definition=None,
        diagnostics=diagnostics,
        pin_infos=pin_infos,
    )
    event_name, _mode = _parse_event_config(node, diagnostics)
    return replace(bound, event_name=event_name)


def _bind_literal_node(
    node: GraphNode,
    diagnostics: list[Diagnostic],
    pin_infos: dict[str, _PinInfo],
) -> BoundNode:
    exec_inputs = _bind_exec_side(
        node,
        PinSide.INPUT,
        _pins(node, PinKind.EXEC, PinSide.INPUT),
        0,
        diagnostics,
        pin_infos,
    )
    exec_outputs = _bind_exec_side(
        node,
        PinSide.OUTPUT,
        _pins(node, PinKind.EXEC, PinSide.OUTPUT),
        0,
        diagnostics,
        pin_infos,
    )
    data_inputs = _bind_data_side(
        node,
        PinSide.INPUT,
        _pins(node, PinKind.DATA, PinSide.INPUT),
        (),
        diagnostics,
        pin_infos,
    )
    output_pins = _pins(node, PinKind.DATA, PinSide.OUTPUT)
    data_outputs: tuple[DataPinBinding, ...] = ()
    literal_value: str | None = None
    literal_type = "string"
    if len(output_pins) != len(_LITERAL_OUTPUTS):
        _diag(
            diagnostics,
            "data-output-count-mismatch",
            f"node '{node.id}' ({node.title}) has {len(output_pins)} data output pin(s) "
            f"but catalog expects {len(_LITERAL_OUTPUTS)}",
            node.id,
        )
    else:
        pin = output_pins[0]
        if pin.label is None or not pin.label.strip():
            _diag(
                diagnostics,
                "literal-value-missing",
                f"built-in literal node '{node.id}' needs a text value inside its rectangle",
                pin.id,
            )
        else:
            literal_value = pin.label
            literal_type = infer_literal_type(pin.label)
        data_outputs = (
            DataPinBinding(pin_id=pin.id, name="value", ordinal=0, type=literal_type),
        )
        pin_infos[pin.id] = _PinInfo(
            pin_id=pin.id,
            node_id=node.id,
            node_title=node.title,
            kind=PinKind.DATA,
            side=PinSide.OUTPUT,
            ordinal=0,
            data_type=literal_type,
            pin_name="value",
        )
    return BoundNode(
        id=node.id,
        name=_LITERAL_TITLE,
        is_start=False,
        definition=None,
        direction=node.direction,
        exec_inputs=exec_inputs,
        exec_outputs=exec_outputs,
        data_inputs=data_inputs,
        data_outputs=data_outputs,
        literal_value=literal_value,
    )


def _parse_start_input_label(label: str) -> tuple[str, str | None]:
    trimmed = label.strip()
    if ":" in trimmed:
        name, _, declared_type = trimmed.partition(":")
        name = name.strip()
        declared_type = declared_type.strip()
        if name and declared_type:
            return name, declared_type
    return trimmed, None


def _bind_start_data_outputs(
    node: GraphNode,
    data_outputs: list[GraphPin],
    specs: tuple[PinSpec, ...] | None,
    diagnostics: list[Diagnostic],
    pin_infos: dict[str, _PinInfo],
) -> tuple[DataPinBinding, ...]:
    if specs is None:
        ordered = sorted(data_outputs, key=lambda pin: (pin.center.y, pin.center.x))
        bindings: list[DataPinBinding] = []
        seen: dict[str, str] = {}
        for ordinal, pin in enumerate(ordered):
            if pin.label is None or not pin.label.strip():
                _diag(
                    diagnostics,
                    "data-pin-missing-label",
                    f"data output pin '{pin.id}' on node '{node.id}' ({node.title}) "
                    "needs a label",
                    pin.id,
                )
                continue
            name, declared_type = _parse_start_input_label(pin.label)
            if not name:
                _diag(
                    diagnostics,
                    "data-pin-missing-label",
                    f"data output pin '{pin.id}' on node '{node.id}' ({node.title}) "
                    "needs a label",
                    pin.id,
                )
                continue
            if name in seen:
                _diag(
                    diagnostics,
                    "data-pin-duplicate-label",
                    f"data output pin '{pin.id}' on node '{node.id}' ({node.title}) "
                    f"duplicates label '{name}'",
                    pin.id,
                )
                continue
            seen[name] = pin.id
            data_type = declared_type or "any"
            bindings.append(
                DataPinBinding(
                    pin_id=pin.id,
                    name=name,
                    ordinal=ordinal,
                    type=data_type,
                )
            )
            pin_infos[pin.id] = _PinInfo(
                pin_id=pin.id,
                node_id=node.id,
                node_title=node.title,
                kind=PinKind.DATA,
                side=PinSide.OUTPUT,
                ordinal=ordinal,
                data_type=data_type,
                pin_name=name,
            )
        return tuple(bindings)

    if len(data_outputs) != len(specs):
        _diag(
            diagnostics,
            "data-output-count-mismatch",
            f"node '{node.id}' ({node.title}) has {len(data_outputs)} data output pin(s) "
            f"but catalog expects {len(specs)}",
            node.id,
        )
        return ()
    if not specs:
        return ()

    spec_by_name = {spec.name: (ordinal, spec) for ordinal, spec in enumerate(specs)}
    expected_names = ", ".join(f"'{spec.name}'" for spec in specs)
    seen_labels: set[str] = set()
    bindings_by_ordinal: dict[int, DataPinBinding] = {}
    for pin in data_outputs:
        if pin.label is None or not pin.label.strip():
            _diag(
                diagnostics,
                "data-pin-missing-label",
                f"data output pin '{pin.id}' on node '{node.id}' ({node.title}) "
                f"needs a label; expected one of {expected_names}",
                pin.id,
            )
            continue
        name, declared_type = _parse_start_input_label(pin.label)
        if name in seen_labels:
            _diag(
                diagnostics,
                "data-pin-duplicate-label",
                f"data output pin '{pin.id}' on node '{node.id}' ({node.title}) duplicates "
                f"label '{name}'",
                pin.id,
            )
            continue
        spec_entry = spec_by_name.get(name)
        if spec_entry is None:
            if len(specs) == 1:
                _diag(
                    diagnostics,
                    "data-label-mismatch",
                    f"data output pin '{pin.id}' on node '{node.id}' ({node.title}) is "
                    f"labeled '{name}' but catalog expects '{specs[0].name}'",
                    pin.id,
                )
            else:
                _diag(
                    diagnostics,
                    "data-pin-unknown-label",
                    f"data output pin '{pin.id}' on node '{node.id}' ({node.title}) is "
                    f"labeled '{name}', which is not in the catalog's inputs: "
                    f"{expected_names}",
                    pin.id,
                )
            continue
        ordinal, spec = spec_entry
        if declared_type is not None and declared_type != spec.type:
            _diag(
                diagnostics,
                "start-input-type-mismatch",
                f"data output pin '{pin.id}' on node '{node.id}' ({node.title}) declares "
                f"type '{declared_type}' for input '{spec.name}' but the graph signature "
                f"expects '{spec.type}'",
                pin.id,
            )
            continue
        seen_labels.add(name)
        binding = DataPinBinding(
            pin_id=pin.id,
            name=spec.name,
            ordinal=ordinal,
            type=spec.type,
        )
        bindings_by_ordinal[ordinal] = binding
        pin_infos[pin.id] = _PinInfo(
            pin_id=pin.id,
            node_id=node.id,
            node_title=node.title,
            kind=PinKind.DATA,
            side=PinSide.OUTPUT,
            ordinal=ordinal,
            data_type=spec.type,
            pin_name=spec.name,
        )
    return tuple(bindings_by_ordinal[ordinal] for ordinal in sorted(bindings_by_ordinal))


def _bind_start_node(
    node: GraphNode,
    signature: GraphSignature | None,
    diagnostics: list[Diagnostic],
    pin_infos: dict[str, _PinInfo],
) -> BoundNode:
    exec_inputs = _pins(node, PinKind.EXEC, PinSide.INPUT)
    exec_outputs = _pins(node, PinKind.EXEC, PinSide.OUTPUT)
    data_inputs = _pins(node, PinKind.DATA, PinSide.INPUT)
    data_outputs = _pins(node, PinKind.DATA, PinSide.OUTPUT)

    if exec_inputs:
        _diag(
            diagnostics,
            "start-exec-inputs-not-allowed",
            f"built-in start node '{node.id}' must not have exec input pins",
            node.id,
        )
    if len(exec_outputs) != 1:
        _diag(
            diagnostics,
            "start-exec-output-count-mismatch",
            f"built-in start node '{node.id}' must have exactly 1 exec output pin, "
            f"found {len(exec_outputs)}",
            node.id,
        )
    if data_inputs:
        _diag(
            diagnostics,
            "start-data-inputs-not-allowed",
            f"built-in start node '{node.id}' must not have data input pins",
            node.id,
        )
    bound_data_outputs = _bind_start_data_outputs(
        node,
        data_outputs,
        signature.inputs if signature is not None else None,
        diagnostics,
        pin_infos,
    )

    bound_exec_outputs: tuple[ExecPinBinding, ...] = ()
    if len(exec_outputs) == 1:
        pin = exec_outputs[0]
        bound_exec_outputs = (ExecPinBinding(pin_id=pin.id, ordinal=0),)
        pin_infos[pin.id] = _PinInfo(
            pin_id=pin.id,
            node_id=node.id,
            node_title=node.title,
            kind=PinKind.EXEC,
            side=PinSide.OUTPUT,
            ordinal=0,
            data_type=None,
            pin_name=None,
        )

    return BoundNode(
        id=node.id,
        name=_START_TITLE,
        is_start=True,
        definition=None,
        direction=node.direction,
        exec_inputs=(),
        exec_outputs=bound_exec_outputs,
        data_inputs=(),
        data_outputs=bound_data_outputs,
    )


def _derive_top_level_signature(
    start_nodes: list[GraphNode],
    return_nodes: list[GraphNode],
    diagnostics: list[Diagnostic],
) -> GraphSignature:
    """Derive a top-level graph signature from start/return pin labels."""

    def parse_pins(
        node: GraphNode,
        data_pins: list[GraphPin],
        *,
        side: PinSide,
    ) -> tuple[PinSpec, ...]:
        ordered = sorted(data_pins, key=lambda pin: (pin.center.y, pin.center.x))
        specs: list[PinSpec] = []
        seen: set[str] = set()
        side_name = _side_name(side)
        for pin in ordered:
            if pin.label is None or not pin.label.strip():
                _diag(
                    diagnostics,
                    "data-pin-missing-label",
                    f"data {side_name} pin '{pin.id}' on node '{node.id}' ({node.title}) "
                    "needs a label",
                    pin.id,
                )
                continue
            name, declared_type = _parse_start_input_label(pin.label)
            if not name:
                _diag(
                    diagnostics,
                    "data-pin-missing-label",
                    f"data {side_name} pin '{pin.id}' on node '{node.id}' ({node.title}) "
                    "needs a label",
                    pin.id,
                )
                continue
            if name in seen:
                _diag(
                    diagnostics,
                    "data-pin-duplicate-label",
                    f"data {side_name} pin '{pin.id}' on node '{node.id}' ({node.title}) "
                    f"duplicates label '{name}'",
                    pin.id,
                )
                continue
            seen.add(name)
            specs.append(PinSpec(name=name, type=declared_type or "any"))
        return tuple(specs)

    inputs: tuple[PinSpec, ...] = ()
    if len(start_nodes) == 1:
        start = start_nodes[0]
        start_pins = [
            pin
            for pin in start.pins
            if pin.kind is PinKind.DATA and pin.side is PinSide.OUTPUT
        ]
        inputs = parse_pins(start, start_pins, side=PinSide.OUTPUT)

    outputs: tuple[PinSpec, ...] = ()
    if return_nodes:
        first = return_nodes[0]
        return_pins = [
            pin
            for pin in first.pins
            if pin.kind is PinKind.DATA and pin.side is PinSide.INPUT
        ]
        outputs = parse_pins(first, return_pins, side=PinSide.INPUT)
    return GraphSignature(inputs=inputs, outputs=outputs)


def bind_graph(
    graph: SpatialGraph,
    catalog: Mapping[str, NodeSpec],
    *,
    signature: GraphSignature | None = None,
    subgraphs: Mapping[str, BoundGraph] | None = None,
) -> BindingResult:
    """Resolve graph nodes against the catalog and validate pins, labels, and wires."""
    diagnostics: list[Diagnostic] = []
    pin_infos: dict[str, _PinInfo] = {}
    bound_nodes: list[BoundNode] = []
    subgraphs = subgraphs or {}

    start_nodes = [node for node in graph.nodes if node.title == _START_TITLE]
    if not start_nodes:
        _diag(
            diagnostics,
            "start-missing",
            "graph must contain exactly one built-in node titled 'start'",
        )
    elif len(start_nodes) > 1:
        _diag(
            diagnostics,
            "start-multiple",
            "graph must contain exactly one built-in node titled 'start', "
            f"found {len(start_nodes)}: {', '.join(node.id for node in start_nodes)}",
        )

    return_nodes = [node for node in graph.nodes if node.title == _RETURN_TITLE]
    if signature is None and return_nodes:
        signature = _derive_top_level_signature(start_nodes, return_nodes, diagnostics)
    if signature is not None and not return_nodes:
        _diag(
            diagnostics,
            "return-missing",
            "graph with a signature must contain at least one built-in node titled 'return'",
        )

    for node in graph.nodes:
        if node.title == _START_TITLE:
            bound_nodes.append(_bind_start_node(node, signature, diagnostics, pin_infos))
            continue
        if node.title == _RETURN_TITLE:
            if signature is None:
                _diag(
                    diagnostics,
                    "return-not-allowed",
                    f"node '{node.id}' uses 'return', which is only valid inside a graph node",
                    node.id,
                )
                continue
            bound_nodes.append(_bind_return_node(node, signature, diagnostics, pin_infos))
            continue
        if node.title == _BRANCH_TITLE:
            bound_nodes.append(_bind_branch_node(node, diagnostics, pin_infos))
            continue
        if node.title == _FORK_TITLE:
            bound_nodes.append(_bind_fork_node(node, diagnostics, pin_infos))
            continue
        if node.title == _JOIN_TITLE:
            bound_nodes.append(_bind_join_node(node, diagnostics, pin_infos))
            continue
        if node.title == _SEQUENCE_TITLE:
            bound_nodes.append(_bind_sequence_node(node, diagnostics, pin_infos))
            continue
        if node.title == _EMIT_TITLE:
            bound_nodes.append(_bind_emit_node(node, diagnostics, pin_infos))
            continue
        if node.title == _LISTEN_TITLE:
            bound_nodes.append(_bind_listen_node(node, diagnostics, pin_infos))
            continue
        if node.title == _LITERAL_TITLE:
            bound_nodes.append(_bind_literal_node(node, diagnostics, pin_infos))
            continue
        spec = catalog.get(node.title)
        if spec is None:
            _diag(
                diagnostics,
                "unknown-node",
                f"graph node '{node.id}' references unknown catalog node '{node.title}'",
                node.id,
            )
            continue
        subgraph: BoundGraph | None = None
        if spec.is_graph:
            subgraph = subgraphs.get(node.title)
            if subgraph is None:
                _diag(
                    diagnostics,
                    "graph-node-unresolved",
                    f"graph node '{node.title}' used by node '{node.id}' has not been resolved",
                    node.id,
                )
        bound_nodes.append(
            _bind_catalog_node(
                node,
                spec,
                diagnostics,
                pin_infos,
                subgraph=subgraph,
            )
        )

    listeners_by_event: dict[str, list[str]] = {}
    for node in bound_nodes:
        if node.is_listener and node.event_name:
            listeners_by_event.setdefault(node.event_name, []).append(node.id)
    if any(node.is_emit for node in bound_nodes):
        bound_nodes = [
            replace(node, event_listeners=tuple(listeners_by_event.get(node.event_name or "", ())))
            if node.is_emit
            else node
            for node in bound_nodes
        ]

    bound_wires: list[BoundWire] = []
    for wire in graph.wires:
        source = pin_infos.get(wire.source_pin_id)
        target = pin_infos.get(wire.target_pin_id)
        if source is None or target is None:
            # Pin binding already failed on one endpoint; don't cascade wire errors.
            continue
        data_type: str | None = None
        if source.kind is PinKind.DATA:
            if source.data_type != target.data_type:
                _diag(
                    diagnostics,
                    "data-type-mismatch",
                    f"wire '{wire.id}' connects {source.node_title}.{source.pin_name} "
                    f"(type {source.data_type}) to {target.node_title}.{target.pin_name} "
                    f"(type {target.data_type})",
                    wire.id,
                )
                continue
            data_type = source.data_type
        bound_wires.append(
            BoundWire(
                id=wire.id,
                kind=source.kind,
                source_node_id=source.node_id,
                source_pin_id=source.pin_id,
                source_port=source.ordinal,
                target_node_id=target.node_id,
                target_pin_id=target.pin_id,
                target_port=target.ordinal,
                data_type=data_type,
            )
        )

    if any(diagnostic.severity == "error" for diagnostic in diagnostics):
        return BindingResult(graph=None, diagnostics=tuple(diagnostics))
    graph = BoundGraph(nodes=tuple(bound_nodes), wires=tuple(bound_wires))
    diagnostics.extend(_graph_warnings(graph))
    return BindingResult(graph=graph, diagnostics=tuple(diagnostics))
