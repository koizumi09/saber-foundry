"""Graph-driven lazy resolution of catalog nodes and graph nodes."""

from __future__ import annotations

from dataclasses import dataclass, field
from pathlib import Path

from .bind import (
    BUILTIN_NODE_TITLES,
    BoundGraph,
    GraphSignature,
    bind_graph,
)
from .catalog import CatalogError, CatalogIndex, NodeSpec
from .diagnostics import Diagnostic
from .extract import SpatialGraph, extract_graph
from .scene import SceneError, load_scene
from .signals import (
    SignalDef,
    load_graph_signals,
    merge_signal_scope,
    passthrough_signals,
    signals_path_for,
)
from .variables import load_graph_variables


@dataclass(frozen=True, slots=True)
class ResolvedReferences:
    nodes: dict[str, NodeSpec]
    subgraphs: dict[str, BoundGraph]
    node_subgraphs: dict[str, BoundGraph] = field(default_factory=dict)
    diagnostics: tuple[Diagnostic, ...] = ()


def _format_diagnostics(diagnostics) -> str:
    return "; ".join(
        f"{diagnostic.code}"
        + (f" [{diagnostic.element_id}]" if diagnostic.element_id else "")
        + f": {diagnostic.message}"
        for diagnostic in diagnostics
    )


def _signal_scope_key(
    spec_name: str, inherited: dict[str, SignalDef]
) -> tuple[object, ...]:
    return (
        spec_name,
        tuple(
            sorted(
                (
                    key,
                    signal.name,
                    signal.id,
                    signal.passthrough,
                    tuple((output.name, output.type) for output in signal.outputs),
                    signal.origin,
                )
                for key, signal in inherited.items()
            )
        ),
    )


class _GraphResolver:
    def __init__(
        self,
        root: Path,
        *,
        signals: dict[str, SignalDef] | None = None,
        signals_loaded: bool = False,
        source_path: Path | None = None,
    ) -> None:
        self._index = CatalogIndex(root)
        self._spec_cache: dict[str, NodeSpec | None] = {}
        self._subgraphs: dict[tuple[object, ...], BoundGraph] = {}
        self._resolve_stack: list[str] = []
        self._graph_stack: list[Path] = []
        self._warnings: list[Diagnostic] = []
        self._top_signals = dict(signals or {})
        self._top_signals_loaded = signals_loaded
        self._top_source_path = source_path

    def _get_spec(self, graph_node) -> NodeSpec | None:
        title = graph_node.title
        if title in BUILTIN_NODE_TITLES:
            return None
        spec = self._resolve_spec(title)
        if spec is not None and spec.name not in self._spec_cache:
            self._spec_cache[spec.name] = spec
        return spec

    def resolve_for_graph(self, spatial: SpatialGraph) -> ResolvedReferences:
        nodes: dict[str, NodeSpec] = {}
        node_subgraphs: dict[str, BoundGraph] = {}
        title_subgraphs: dict[str, BoundGraph] = {}
        inherited = passthrough_signals(self._top_signals)
        for graph_node in spatial.nodes:
            title = graph_node.title
            if title in BUILTIN_NODE_TITLES:
                continue
            spec = self._resolve_spec(title)
            if spec is None:
                continue
            nodes[title] = spec
            if spec.is_graph:
                subgraph = self._resolve_graph_node(spec, inherited)
                node_subgraphs[graph_node.id] = subgraph
                title_subgraphs[title] = subgraph
        return ResolvedReferences(
            nodes=nodes,
            subgraphs=title_subgraphs,
            node_subgraphs=node_subgraphs,
            diagnostics=tuple(self._warnings),
        )

    def _resolve_spec(self, node_name: str) -> NodeSpec | None:
        if node_name in self._spec_cache:
            return self._spec_cache[node_name]
        spec = self._index.resolve(node_name)
        self._spec_cache[node_name] = spec
        return spec

    def _resolve_graph_node(
        self,
        spec: NodeSpec,
        inherited: dict[str, SignalDef],
    ) -> BoundGraph:
        cache_key = _signal_scope_key(spec.name, inherited)
        cached = self._subgraphs.get(cache_key)
        if cached is not None:
            return cached
        if spec.name in self._resolve_stack:
            start_index = self._resolve_stack.index(spec.name)
            chain = self._resolve_stack[start_index:] + [spec.name]
            raise CatalogError(
                f"graph-node-cycle: graph node cycle detected: {' -> '.join(chain)}"
            )
        if spec.graph is None:
            raise CatalogError(f"graph node '{spec.name}' has no graph path")
        if spec.graph in self._graph_stack:
            start_index = self._graph_stack.index(spec.graph)
            chain = self._resolve_stack[start_index:] + [spec.name]
            raise CatalogError(
                f"graph-node-cycle: graph node cycle detected: {' -> '.join(chain)}"
            )

        self._resolve_stack.append(spec.name)
        self._graph_stack.append(spec.graph)
        try:
            try:
                scene = load_scene(spec.graph)
            except SceneError as exc:
                raise CatalogError(f"graph node '{spec.name}': {exc}") from exc
            extraction = extract_graph(scene)
            if not extraction.ok or extraction.graph is None:
                raise CatalogError(
                    f"graph node '{spec.name}' ({spec.graph}): "
                    f"{_format_diagnostics(extraction.diagnostics)}"
                )
            inner_spatial = extraction.graph
            inner_local_signals, signal_diagnostics = load_graph_signals(Path(spec.graph))
            signal_errors = [
                d for d in signal_diagnostics if d.severity == "error"
            ]
            if signal_errors:
                raise CatalogError(
                    f"graph node '{spec.name}' ({spec.graph}): "
                    f"{_format_diagnostics(signal_diagnostics)}"
                )
            self._warnings.extend(
                d for d in signal_diagnostics if d.severity != "error"
            )
            effective_signals, shadow_diagnostics = merge_signal_scope(
                inherited, inner_local_signals
            )
            self._warnings.extend(shadow_diagnostics)
            child_inherited = passthrough_signals(effective_signals)
            inner_nodes: dict[str, NodeSpec] = {}
            inner_node_subgraphs: dict[str, BoundGraph] = {}
            for inner_node in inner_spatial.nodes:
                title = inner_node.title
                if title in BUILTIN_NODE_TITLES:
                    continue
                inner_spec = self._resolve_spec(title)
                if inner_spec is None:
                    # Let bind_graph produce the standard unknown-node diagnostic.
                    continue
                inner_nodes[title] = inner_spec
                if inner_spec.is_graph:
                    inner_node_subgraphs[inner_node.id] = self._resolve_graph_node(
                        inner_spec, child_inherited
                    )

            inner_vars, var_diagnostics = load_graph_variables(Path(spec.graph))
            if any(d.severity == "error" for d in var_diagnostics):
                raise CatalogError(
                    f"graph node '{spec.name}' ({spec.graph}): "
                    f"{_format_diagnostics(var_diagnostics)}"
                )
            for inner_node in inner_spatial.nodes:
                if inner_node.title in BUILTIN_NODE_TITLES:
                    continue
                inner_spec = inner_nodes.get(inner_node.title)
                if (
                    inner_spec is not None
                    and inner_spec.is_graph
                    and inner_node.id not in inner_node_subgraphs
                ):
                    inner_node_subgraphs[inner_node.id] = self._resolve_graph_node(
                        inner_spec, child_inherited
                    )
            binding = bind_graph(
                inner_spatial,
                inner_nodes,
                signature=GraphSignature(inputs=spec.inputs, outputs=spec.outputs),
                subgraphs=inner_node_subgraphs,
                variables=inner_vars,
                signals=effective_signals,
                local_signals=tuple(inner_local_signals.values()),
                signals_loaded=signals_path_for(Path(spec.graph)).is_file(),
                source_path=spec.graph,
            )
            if not binding.ok or binding.graph is None:
                raise CatalogError(
                    f"graph node '{spec.name}' ({spec.graph}): "
                    f"{_format_diagnostics(binding.diagnostics)}"
                )
            self._subgraphs[cache_key] = binding.graph
            return binding.graph
        finally:
            self._resolve_stack.pop()
            self._graph_stack.pop()


def resolve_graph_dependencies(
    spatial: SpatialGraph,
    root: Path,
    *,
    signals: dict[str, SignalDef] | None = None,
    signals_loaded: bool = False,
    source_path: Path | None = None,
) -> ResolvedReferences:
    """Resolve only catalog definitions reachable from the given spatial graph."""
    return _GraphResolver(
        root,
        signals=signals,
        signals_loaded=signals_loaded,
        source_path=source_path,
    ).resolve_for_graph(spatial)
