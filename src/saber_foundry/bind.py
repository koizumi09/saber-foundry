"""Bind a spatial graph to catalog node specs and validate the result."""

from __future__ import annotations

from collections.abc import Mapping
from dataclasses import dataclass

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
BUILTIN_NODE_TITLES = frozenset({_START_TITLE, _RETURN_TITLE, _BRANCH_TITLE})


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

    @property
    def is_branch(self) -> bool:
        return self.name == _BRANCH_TITLE and not self.is_start and self.definition is None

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

    reachable: set[str] = {start.id}
    queue: list[str] = [start.id]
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


def _bind_return_node(
    node: GraphNode,
    signature: GraphSignature,
    diagnostics: list[Diagnostic],
    pin_infos: dict[str, _PinInfo],
) -> BoundNode:
    return _bind_standard_node(
        node,
        name=_RETURN_TITLE,
        exec_spec=_RETURN_EXEC,
        input_specs=signature.outputs,
        output_specs=(),
        error_spec=None,
        definition=None,
        diagnostics=diagnostics,
        pin_infos=pin_infos,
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
    bound_data_outputs: tuple[DataPinBinding, ...] = ()
    if signature is None:
        if data_outputs:
            _diag(
                diagnostics,
                "start-data-outputs-not-allowed",
                f"built-in start node '{node.id}' must not have data output pins",
                node.id,
            )
    else:
        bound_data_outputs = _bind_data_side(
            node,
            PinSide.OUTPUT,
            data_outputs,
            signature.inputs,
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
