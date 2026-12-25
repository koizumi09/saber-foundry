"""Graph-driven lazy resolution of catalog nodes and graph nodes."""

from __future__ import annotations

from dataclasses import dataclass
from pathlib import Path

from .bind import (
    BUILTIN_NODE_TITLES,
    BoundGraph,
    GraphSignature,
    bind_graph,
)
from .catalog import CatalogError, CatalogIndex, NodeSpec
from .extract import SpatialGraph, extract_graph
from .scene import SceneError, load_scene
from .variables import load_graph_variables


@dataclass(frozen=True, slots=True)
class ResolvedReferences:
    nodes: dict[str, NodeSpec]
    subgraphs: dict[str, BoundGraph]


def _format_diagnostics(diagnostics) -> str:
    return "; ".join(
        f"{diagnostic.code}"
        + (f" [{diagnostic.element_id}]" if diagnostic.element_id else "")
        + f": {diagnostic.message}"
        for diagnostic in diagnostics
    )


class _GraphResolver:
    def __init__(self, root: Path) -> None:
        self._index = CatalogIndex(root)
        self._spec_cache: dict[str, NodeSpec | None] = {}
        self._subgraphs: dict[str, BoundGraph] = {}
        self._resolve_stack: list[str] = []
        self._graph_stack: list[Path] = []

    def resolve_for_graph(self, spatial: SpatialGraph) -> ResolvedReferences:
        nodes: dict[str, NodeSpec] = {}
        for graph_node in spatial.nodes:
            title = graph_node.title
            if title in BUILTIN_NODE_TITLES:
                continue
            spec = self._resolve_spec(title)
            if spec is None:
                continue
            nodes[title] = spec
            if spec.is_graph:
                self._resolve_graph_node(spec)
        return ResolvedReferences(nodes=nodes, subgraphs=dict(self._subgraphs))

    def _resolve_spec(self, node_name: str) -> NodeSpec | None:
        if node_name in self._spec_cache:
            return self._spec_cache[node_name]
        spec = self._index.resolve(node_name)
        self._spec_cache[node_name] = spec
        return spec

    def _resolve_graph_node(self, spec: NodeSpec) -> BoundGraph:
        if spec.name in self._subgraphs:
            return self._subgraphs[spec.name]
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
            inner_nodes: dict[str, NodeSpec] = {}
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
                    self._resolve_graph_node(inner_spec)

            inner_vars, var_diagnostics = load_graph_variables(Path(spec.graph))
            if any(d.severity == "error" for d in var_diagnostics):
                raise CatalogError(
                    f"graph node '{spec.name}' ({spec.graph}): "
                    f"{_format_diagnostics(var_diagnostics)}"
                )
            binding = bind_graph(
                inner_spatial,
                inner_nodes,
                signature=GraphSignature(inputs=spec.inputs, outputs=spec.outputs),
                subgraphs=self._subgraphs,
                variables=inner_vars,
            )
            if not binding.ok or binding.graph is None:
                raise CatalogError(
                    f"graph node '{spec.name}' ({spec.graph}): "
                    f"{_format_diagnostics(binding.diagnostics)}"
                )
            self._subgraphs[spec.name] = binding.graph
            return binding.graph
        finally:
            self._resolve_stack.pop()
            self._graph_stack.pop()


def resolve_graph_dependencies(
    spatial: SpatialGraph, root: Path
) -> ResolvedReferences:
    """Resolve only catalog definitions reachable from the given spatial graph."""
    return _GraphResolver(root).resolve_for_graph(spatial)
