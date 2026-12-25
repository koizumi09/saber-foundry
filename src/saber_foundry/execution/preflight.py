"""Preflight compilation for a bound graph and its nested graph nodes."""

from __future__ import annotations

from dataclasses import dataclass

from ..bind import BoundGraph
from .compiler import CompiledNodeArtifact, compile_script_node
from .node_runtime import NodeError


@dataclass(frozen=True, slots=True)
class NodePreflightReport:
    node_id: str
    node_name: str
    language: str | None
    status: str  # "ok" | "error"
    artifact_kind: str | None = None
    cache_key: str | None = None
    message: str | None = None
    error_type: str | None = None

    def to_dict(self) -> dict[str, object]:
        return {
            "nodeId": self.node_id,
            "nodeName": self.node_name,
            "language": self.language,
            "status": self.status,
            "artifactKind": self.artifact_kind,
            "cacheKey": self.cache_key,
            "message": self.message,
            "errorType": self.error_type,
        }


@dataclass(frozen=True, slots=True)
class PreflightResult:
    ok: bool
    nodes: tuple[NodePreflightReport, ...]

    @property
    def errors(self) -> tuple[NodePreflightReport, ...]:
        return tuple(report for report in self.nodes if report.status == "error")

    def error_summary(self) -> str:
        return "; ".join(
            f"node '{report.node_name}' ({report.node_id}): {report.message}"
            for report in self.errors
        )

    def to_dict(self) -> dict[str, object]:
        return {
            "ok": self.ok,
            "nodes": [report.to_dict() for report in self.nodes],
            "failed": len(self.errors),
            "compiled": sum(
                1 for report in self.nodes if report.status == "ok"
            ),
        }


def preflight_bound_graph(graph: BoundGraph) -> PreflightResult:
    """Compile every reachable script node, recursing through graph nodes."""
    reports: list[NodePreflightReport] = []
    visited: set[int] = set()

    def visit(current: BoundGraph) -> None:
        if id(current) in visited:
            return
        visited.add(id(current))
        for node in current.nodes:
            if node.definition is not None and not node.is_graph:
                try:
                    artifact: CompiledNodeArtifact = compile_script_node(
                        node.definition
                    )
                except NodeError as exc:
                    reports.append(
                        NodePreflightReport(
                            node_id=node.id,
                            node_name=node.name,
                            language=node.definition.language,
                            status="error",
                            message=str(exc),
                            error_type=type(exc).__name__,
                        )
                    )
                except Exception as exc:  # defensive compiler boundary
                    reports.append(
                        NodePreflightReport(
                            node_id=node.id,
                            node_name=node.name,
                            language=node.definition.language,
                            status="error",
                            message=f"{type(exc).__name__}: {exc}",
                            error_type=type(exc).__name__,
                        )
                    )
                else:
                    reports.append(
                        NodePreflightReport(
                            node_id=node.id,
                            node_name=node.name,
                            language=node.definition.language,
                            status="ok",
                            artifact_kind=artifact.artifact_kind,
                            cache_key=artifact.cache_key,
                        )
                    )
            if node.is_graph and node.subgraph is not None:
                visit(node.subgraph)

    visit(graph)
    return PreflightResult(
        ok=all(report.status == "ok" for report in reports),
        nodes=tuple(reports),
    )
