"""Node compilation interface and artifact metadata."""

from __future__ import annotations

import hashlib
from dataclasses import dataclass
from pathlib import Path

from ..catalog import NodeKind, NodeSpec
from ..rust_runtime import RustCompileError, RustSetupError, compile_rust_node
from .node_runtime import (
    NodeCompileError,
    NodeSetupError,
    compile_python_node,
)


@dataclass(frozen=True, slots=True)
class CompiledNodeArtifact:
    node_name: str
    language: str
    artifact_kind: str
    cache_key: str
    path: Path | None = None


def _content_cache_key(spec: NodeSpec) -> str:
    if spec.script is None:
        raise NodeSetupError(
            f"node '{spec.name}' has no script",
            node_name=spec.name,
            language=spec.language,
        )
    digest = hashlib.sha256()
    contract = "\0".join(
        [
            spec.name,
            spec.language or "",
            spec.language_version or "",
            ",".join(f"{pin.name}:{pin.type}" for pin in spec.inputs),
            "->",
            ",".join(f"{pin.name}:{pin.type}" for pin in spec.outputs),
        ]
    ).encode("utf-8")
    digest.update(contract)
    digest.update(b"\0")
    entries: list[Path] = [Path(spec.script), *[Path(path) for path in spec.files]]
    for path in sorted(entries, key=lambda item: item.resolve().as_posix()):
        resolved = path.resolve()
        try:
            label = resolved.as_posix().encode("utf-8")
            content = resolved.read_bytes()
        except OSError as exc:
            raise NodeSetupError(
                f"cannot read node file '{resolved}': {exc}",
                node_name=spec.name,
                language=spec.language,
            ) from exc
        digest.update(label)
        digest.update(b"\0")
        digest.update(content)
        digest.update(b"\0")
    return digest.hexdigest()


def compile_script_node(spec: NodeSpec) -> CompiledNodeArtifact:
    """Compile (or reuse a cached artifact for) one script node.

    Raises structured ``NodeError`` subclasses from ``node_runtime``.
    Graph nodes are traversed by graph preflight instead.
    """
    if spec.is_graph or spec.kind is not NodeKind.SCRIPT:
        raise NodeSetupError(
            f"node '{spec.name}' is a graph node and is not compiled as a script",
            node_name=spec.name,
            language=spec.language,
        )
    if spec.language == "python":
        compile_python_node(spec)
        return CompiledNodeArtifact(
            node_name=spec.name,
            language="python",
            artifact_kind="python-code",
            cache_key=f"py:{_content_cache_key(spec)[:16]}",
        )
    if spec.language == "rust":
        try:
            binary = compile_rust_node(spec)
        except RustCompileError as exc:
            raise NodeCompileError(
                str(exc), node_name=spec.name, language=spec.language
            ) from exc
        except RustSetupError as exc:
            raise NodeSetupError(
                str(exc), node_name=spec.name, language=spec.language
            ) from exc
        return CompiledNodeArtifact(
            node_name=spec.name,
            language="rust",
            artifact_kind="rust-binary",
            cache_key=f"rust:{binary.stem}",
            path=binary,
        )
    raise NodeSetupError(
        f"node '{spec.name}' uses unsupported language '{spec.language}'",
        node_name=spec.name,
        language=spec.language,
    )
