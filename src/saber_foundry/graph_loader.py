"""Shared graph loading, extraction, dependency resolution, and binding."""

from __future__ import annotations

from dataclasses import dataclass
from pathlib import Path

from .bind import BoundGraph, GraphSignature, bind_graph
from .catalog import CatalogError
from .diagnostics import Diagnostic
from .extract import extract_graph
from .fragments import consume_catalog_fragments
from .resolver import resolve_graph_dependencies
from .scene import SceneError, load_scene
from .signals import load_graph_signals, signals_path_for
from .variables import load_graph_variables


class GraphLoadError(Exception):
    """A graph could not be loaded, extracted, resolved, or bound."""

    def __init__(
        self,
        phase: str,
        message: str,
        diagnostics: tuple[Diagnostic, ...] = (),
    ) -> None:
        super().__init__(message)
        self.phase = phase
        self.message = message
        self.diagnostics = diagnostics

    @property
    def errors(self) -> tuple[Diagnostic, ...]:
        return tuple(
            diagnostic
            for diagnostic in self.diagnostics
            if diagnostic.severity == "error"
        )


@dataclass(frozen=True, slots=True)
class LoadedGraph:
    graph_path: Path
    root: Path
    graph: BoundGraph
    diagnostics: tuple[Diagnostic, ...]


def load_bound_graph(
    graph_path: Path,
    root: Path,
    *,
    signature: GraphSignature | None = None,
    consume_fragments: bool = True,
) -> LoadedGraph:
    """Load one Excalidraw graph and bind it against workspace catalogs.

    Raises :class:`GraphLoadError` with accumulated diagnostics on failure.
    """
    graph_path = Path(graph_path)
    root = Path(root)
    try:
        scene = load_scene(graph_path)
    except SceneError as exc:
        raise GraphLoadError("load", str(exc)) from exc

    diagnostics: list[Diagnostic] = []
    extraction = extract_graph(scene)
    diagnostics.extend(extraction.diagnostics)
    if not extraction.ok or extraction.graph is None:
        raise GraphLoadError(
            "compile",
            "graph extraction failed",
            tuple(diagnostics),
        )

    signals, signal_diagnostics = load_graph_signals(graph_path)
    diagnostics.extend(signal_diagnostics)
    if any(diagnostic.severity == "error" for diagnostic in signal_diagnostics):
        raise GraphLoadError(
            "compile",
            "graph signals validation failed",
            tuple(diagnostics),
        )
    signals_loaded = signals_path_for(graph_path).is_file()
    try:
        if consume_fragments:
            consume_catalog_fragments(root)
        resolved = resolve_graph_dependencies(
            extraction.graph,
            root,
            signals=signals,
            signals_loaded=signals_loaded,
            source_path=graph_path,
        )
    except CatalogError as exc:
        raise GraphLoadError("compile", str(exc), tuple(diagnostics)) from exc
    diagnostics.extend(resolved.diagnostics)

    variables, var_diagnostics = load_graph_variables(graph_path)
    diagnostics.extend(var_diagnostics)
    if any(diagnostic.severity == "error" for diagnostic in var_diagnostics):
        raise GraphLoadError(
            "compile",
            "graph variables validation failed",
            tuple(diagnostics),
        )
    binding = bind_graph(
        extraction.graph,
        resolved.nodes,
        signature=signature,
        subgraphs=resolved.node_subgraphs or resolved.subgraphs,
        variables=variables,
        signals=signals,
        local_signals=tuple(signals.values()),
        signals_loaded=signals_loaded,
        source_path=graph_path,
    )
    diagnostics.extend(binding.diagnostics)
    if not binding.ok or binding.graph is None:
        raise GraphLoadError(
            "compile",
            "graph validation failed",
            tuple(diagnostics),
        )
    return LoadedGraph(
        graph_path=graph_path,
        root=root,
        graph=binding.graph,
        diagnostics=tuple(diagnostics),
    )
