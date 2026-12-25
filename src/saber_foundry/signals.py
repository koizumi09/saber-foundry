"""Typed signal interface sidecar (``flow.signals``) loading and validation."""

from __future__ import annotations

import json
from dataclasses import dataclass
from pathlib import Path

from .diagnostics import Diagnostic
from .types import TypeParseError, parse_type

SIGNALS_SUFFIX = ".signals"
DEFAULT_LEGACY_OUTPUTS = ("payload",)


@dataclass(frozen=True, slots=True)
class SignalOutput:
    name: str
    type: str


@dataclass(frozen=True, slots=True)
class SignalDef:
    id: str
    name: str
    outputs: tuple[SignalOutput, ...]
    passthrough: bool = False
    origin: str = ""

    @property
    def key(self) -> str:
        return f"{self.origin}::{self.id}"


def legacy_signal_def(
    name: str,
    *,
    origin: str,
    signal_id: str | None = None,
) -> SignalDef:
    return SignalDef(
        id=signal_id or name,
        name=name,
        outputs=(SignalOutput(name="payload", type="any"),),
        passthrough=False,
        origin=origin,
    )


def signals_path_for(graph_path: Path) -> Path:
    return graph_path.with_suffix(SIGNALS_SUFFIX)


def load_graph_signals(
    graph_path: Path,
) -> tuple[dict[str, SignalDef], list[Diagnostic]]:
    """Load ``<graph>.signals`` signal declarations. Missing file means no declarations."""
    path = signals_path_for(graph_path)
    diagnostics: list[Diagnostic] = []
    if not path.is_file():
        return {}, diagnostics
    origin = str(path.resolve())
    try:
        raw = json.loads(path.read_text(encoding="utf-8"))
    except (OSError, json.JSONDecodeError) as exc:
        diagnostics.append(
            Diagnostic(
                code="signals-invalid",
                message=f"{path.name}: invalid signal declarations JSON: {exc}",
                severity="error",
            )
        )
        return {}, diagnostics
    if not isinstance(raw, dict):
        diagnostics.append(
            Diagnostic(
                code="signals-invalid",
                message=f"{path.name}: root must be a JSON object",
                severity="error",
            )
        )
        return {}, diagnostics
    version = raw.get("version", 1)
    if version != 1:
        diagnostics.append(
            Diagnostic(
                code="signals-version",
                message=f"{path.name}: unsupported signals version {version!r}",
                severity="error",
            )
        )
    raw_signals = raw.get("signals", [])
    if not isinstance(raw_signals, list):
        diagnostics.append(
            Diagnostic(
                code="signals-invalid",
                message=f"{path.name}: 'signals' must be an array",
                severity="error",
            )
        )
        return {}, diagnostics
    signals: dict[str, SignalDef] = {}
    seen_names: set[str] = set()
    for index, entry in enumerate(raw_signals):
        if not isinstance(entry, dict):
            diagnostics.append(
                Diagnostic(
                    code="signals-invalid",
                    message=f"{path.name}: signals[{index}] must be an object",
                    severity="error",
                )
            )
            continue
        signal_id = entry.get("id")
        name = entry.get("name")
        if not isinstance(signal_id, str) or not signal_id.strip():
            diagnostics.append(
                Diagnostic(
                    code="signals-invalid",
                    message=f"{path.name}: signals[{index}].id must be a non-empty string",
                    severity="error",
                )
            )
            continue
        if not isinstance(name, str) or not name.strip():
            diagnostics.append(
                Diagnostic(
                    code="signals-invalid",
                    message=f"{path.name}: signal '{signal_id}' needs a non-empty name",
                    severity="error",
                )
            )
            continue
        signal_id = signal_id.strip()
        name = name.strip()
        if signal_id in signals or name in seen_names:
            diagnostics.append(
                Diagnostic(
                    code="signals-duplicate",
                    message=(
                        f"{path.name}: duplicate signal id '{signal_id}' or name '{name}'"
                    ),
                    severity="error",
                )
            )
            continue
        passthrough = entry.get("passthrough", False)
        if not isinstance(passthrough, bool):
            diagnostics.append(
                Diagnostic(
                    code="signals-passthrough",
                    message=f"{path.name}: signal '{name}' passthrough must be a boolean",
                    severity="error",
                )
            )
            passthrough = False
        raw_outputs = entry.get("outputs")
        outputs: list[SignalOutput] = []
        if raw_outputs is None:
            outputs.append(SignalOutput(name="payload", type="any"))
        elif not isinstance(raw_outputs, list):
            diagnostics.append(
                Diagnostic(
                    code="signals-invalid",
                    message=f"{path.name}: signal '{name}' outputs must be an array",
                    severity="error",
                )
            )
            continue
        else:
            seen_output_names: set[str] = set()
            for output_index, raw_output in enumerate(raw_outputs):
                if not isinstance(raw_output, dict):
                    diagnostics.append(
                        Diagnostic(
                            code="signals-invalid",
                            message=(
                                f"{path.name}: signal '{name}' outputs[{output_index}] "
                                "must be an object"
                            ),
                            severity="error",
                        )
                    )
                    continue
                output_name = raw_output.get("name")
                output_type = raw_output.get("type")
                if not isinstance(output_name, str) or not output_name.strip():
                    diagnostics.append(
                        Diagnostic(
                            code="signals-output",
                            message=(
                                f"{path.name}: signal '{name}' outputs[{output_index}] "
                                "needs a non-empty name"
                            ),
                            severity="error",
                        )
                    )
                    continue
                if not isinstance(output_type, str) or not output_type.strip():
                    diagnostics.append(
                        Diagnostic(
                            code="signals-output",
                            message=(
                                f"{path.name}: signal '{name}' output "
                                f"'{output_name.strip()}' needs a type"
                            ),
                            severity="error",
                        )
                    )
                    continue
                output_name = output_name.strip()
                output_type = output_type.strip()
                if output_name in seen_output_names:
                    diagnostics.append(
                        Diagnostic(
                            code="signals-output",
                            message=(
                                f"{path.name}: signal '{name}' duplicates output "
                                f"name '{output_name}'"
                            ),
                            severity="error",
                        )
                    )
                    continue
                try:
                    parse_type(output_type)
                except TypeParseError as exc:
                    diagnostics.append(
                        Diagnostic(
                            code="signals-output",
                            message=(
                                f"{path.name}: signal '{name}' output "
                                f"'{output_name}': {exc}"
                            ),
                            severity="error",
                        )
                    )
                    continue
                seen_output_names.add(output_name)
                outputs.append(SignalOutput(name=output_name, type=output_type))
        seen_names.add(name)
        signals[signal_id] = SignalDef(
            id=signal_id,
            name=name,
            outputs=tuple(outputs),
            passthrough=passthrough,
            origin=origin,
        )
    return signals, diagnostics


def merge_signal_scope(
    inherited: dict[str, SignalDef],
    local: dict[str, SignalDef],
) -> tuple[dict[str, SignalDef], list[Diagnostic]]:
    """Merge local signal declarations over inherited passthrough declarations."""
    effective = dict(inherited)
    diagnostics: list[Diagnostic] = []
    for signal_id, signal_def in local.items():
        shadowed = [
            other
            for other_id, other in effective.items()
            if other_id == signal_id or other.name == signal_def.name
        ]
        for other in shadowed:
            diagnostics.append(
                Diagnostic(
                    code="signal-shadowed",
                    message=(
                        f"local signal '{signal_def.name}' ({signal_def.id}) shadows "
                        f"inherited passthrough signal '{other.name}' ({other.id})"
                    ),
                    severity="warning",
                )
            )
            effective.pop(other.id, None)
        effective[signal_id] = signal_def
    return effective, diagnostics


def passthrough_signals(signals: dict[str, SignalDef]) -> dict[str, SignalDef]:
    return {key: value for key, value in signals.items() if value.passthrough}
