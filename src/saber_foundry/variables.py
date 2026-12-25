"""Graph variable sidecar (``flow.vars``) loading and validation."""

from __future__ import annotations

import json
from dataclasses import dataclass
from pathlib import Path

from .diagnostics import Diagnostic

VARS_SUFFIX = ".vars"
DEFAULT_QUEUE_CAPACITY = 64
SUPPORTED_VARIABLE_TYPES = frozenset({"queue"})
SUPPORTED_ON_FULL = frozenset({"error", "wait"})
DEFAULT_ON_FULL = "error"


@dataclass(frozen=True, slots=True)
class GraphVariable:
    id: str
    name: str
    type: str
    capacity: int = DEFAULT_QUEUE_CAPACITY
    kind: str = "queue"
    on_full: str = DEFAULT_ON_FULL


def variables_path_for(graph_path: Path) -> Path:
    return graph_path.with_suffix(VARS_SUFFIX)


def load_graph_variables(
    graph_path: Path,
) -> tuple[dict[str, GraphVariable], list[Diagnostic]]:
    """Load ``<graph>.vars`` sidecar declarations. Missing file means no variables."""
    path = variables_path_for(graph_path)
    diagnostics: list[Diagnostic] = []
    if not path.is_file():
        return {}, diagnostics
    try:
        raw = json.loads(path.read_text(encoding="utf-8"))
    except (OSError, json.JSONDecodeError) as exc:
        diagnostics.append(
            Diagnostic(
                code="vars-invalid",
                message=f"{path.name}: invalid graph variables JSON: {exc}",
                severity="error",
            )
        )
        return {}, diagnostics
    if not isinstance(raw, dict):
        diagnostics.append(
            Diagnostic(
                code="vars-invalid",
                message=f"{path.name}: root must be a JSON object",
                severity="error",
            )
        )
        return {}, diagnostics
    version = raw.get("version", 1)
    if version != 1:
        diagnostics.append(
            Diagnostic(
                code="vars-version",
                message=f"{path.name}: unsupported vars version {version!r}",
                severity="error",
            )
        )
    raw_vars = raw.get("variables", [])
    if not isinstance(raw_vars, list):
        diagnostics.append(
            Diagnostic(
                code="vars-invalid",
                message=f"{path.name}: 'variables' must be an array",
                severity="error",
            )
        )
        return {}, diagnostics
    variables: dict[str, GraphVariable] = {}
    seen_ids: set[str] = set()
    for index, entry in enumerate(raw_vars):
        if not isinstance(entry, dict):
            diagnostics.append(
                Diagnostic(
                    code="vars-invalid",
                    message=f"{path.name}: variables[{index}] must be an object",
                    severity="error",
                )
            )
            continue
        var_id = entry.get("id")
        name = entry.get("name")
        var_type = entry.get("type", "queue")
        if not isinstance(var_id, str) or not var_id.strip():
            diagnostics.append(
                Diagnostic(
                    code="vars-invalid",
                    message=f"{path.name}: variables[{index}].id must be a non-empty string",
                    severity="error",
                )
            )
            continue
        if not isinstance(name, str) or not name.strip():
            diagnostics.append(
                Diagnostic(
                    code="vars-invalid",
                    message=f"{path.name}: variable '{var_id}' needs a non-empty name",
                    severity="error",
                )
            )
            continue
        if var_type not in SUPPORTED_VARIABLE_TYPES:
            diagnostics.append(
                Diagnostic(
                    code="vars-type",
                    message=f"{path.name}: variable '{name}' has unsupported type {var_type!r}",
                    severity="error",
                )
            )
            continue
        if var_id in seen_ids or name in variables:
            diagnostics.append(
                Diagnostic(
                    code="vars-duplicate",
                    message=f"{path.name}: duplicate variable id '{var_id}' or name '{name}'",
                    severity="error",
                )
            )
            continue
        initializer = entry.get("initializer", {})
        if not isinstance(initializer, dict):
            initializer = {}
        capacity = initializer.get("capacity", DEFAULT_QUEUE_CAPACITY)
        if isinstance(capacity, bool) or not isinstance(capacity, int) or capacity < 1:
            diagnostics.append(
                Diagnostic(
                    code="vars-capacity",
                    message=f"{path.name}: variable '{name}' capacity must be a positive integer",
                    severity="error",
                )
            )
            capacity = DEFAULT_QUEUE_CAPACITY
        on_full = initializer.get("onFull", DEFAULT_ON_FULL)
        if not isinstance(on_full, str) or on_full not in SUPPORTED_ON_FULL:
            diagnostics.append(
                Diagnostic(
                    code="vars-on-full",
                    message=(
                        f"{path.name}: variable '{name}' onFull must be one of: "
                        + ", ".join(sorted(SUPPORTED_ON_FULL))
                    ),
                    severity="error",
                )
            )
            on_full = DEFAULT_ON_FULL
        seen_ids.add(var_id)
        variables[name] = GraphVariable(
            id=var_id.strip(),
            name=name.strip(),
            type=var_type,
            capacity=capacity,
            kind=str(initializer.get("kind", "queue")),
            on_full=on_full,
        )
    return variables, diagnostics
