"""Consume single-node ``<node_name>.saber`` fragment files into catalogs.

Fragments let an agent own a new node declaration without write access to the
existing ``.saber`` catalog.  On compilation each fragment is validated, merged
into its directory's ``.saber`` file atomically, and then removed.
"""

from __future__ import annotations

import json
import os
import tempfile
from pathlib import Path
from typing import Any

from .catalog import SABER_FILE, CatalogError, load_catalog

_SKIP_DIRS = frozenset(
    {".git", ".obsidian", ".venv", "venv", "__pycache__", "node_modules"}
)


def discover_fragments(root: Path) -> list[Path]:
    root = Path(root)
    if not root.is_dir():
        raise CatalogError(f"{root}: fragment search root is not a directory")
    found: list[Path] = []
    for dirpath, dirnames, filenames in os.walk(root):
        dirnames[:] = sorted(name for name in dirnames if name not in _SKIP_DIRS)
        for filename in sorted(filenames):
            if filename != SABER_FILE and filename.endswith(".saber"):
                found.append(Path(dirpath) / filename)
    return sorted(found)


def _read_catalog_json(path: Path) -> dict[str, Any]:
    try:
        text = path.read_text(encoding="utf-8")
    except OSError as exc:
        raise CatalogError(
            f"{path}: cannot read catalog: {exc.strerror or exc}"
        ) from exc
    try:
        data = json.loads(text)
    except json.JSONDecodeError as exc:
        raise CatalogError(
            f"{path}: invalid JSON at line {exc.lineno}, column {exc.colno}: {exc.msg}"
        ) from exc
    if not isinstance(data, dict):
        raise CatalogError(f"{path}: catalog must be a JSON object")
    unknown = sorted(set(data) - {"nodes"})
    if unknown:
        raise CatalogError(
            f"{path}: catalog has unknown field(s): {', '.join(unknown)}"
        )
    if not isinstance(data.get("nodes"), dict):
        raise CatalogError(f"{path}: nodes must be an object")
    return data


def _read_fragment(path: Path) -> tuple[str, Any]:
    stem = path.name[: -len(".saber")]
    if not stem:
        raise CatalogError(f"{path}: fragment file name must include a node name")
    data = _read_catalog_json(path)
    nodes = data["nodes"]
    if len(nodes) != 1:
        raise CatalogError(
            f"{path}: fragment must contain exactly one node, found {len(nodes)}"
        )
    node_name, entry = next(iter(nodes.items()))
    if node_name != stem:
        raise CatalogError(
            f"{path}: fragment node name '{node_name}' must match file name "
            f"'{stem}.saber'"
        )
    # Reuse catalog validation for the node entry (script existence, function
    # checks, Rust type validation, graph rules, error pins, etc.).
    load_catalog(path)
    return node_name, entry


def _atomic_write(path: Path, content: str) -> None:
    path.parent.mkdir(parents=True, exist_ok=True)
    fd, temp_name = tempfile.mkstemp(
        prefix=".saber.", suffix=".tmp", dir=path.parent
    )
    temp_path = Path(temp_name)
    try:
        with os.fdopen(fd, "w", encoding="utf-8") as handle:
            handle.write(content)
        os.replace(temp_path, path)
    except OSError as exc:
        try:
            temp_path.unlink()
        except OSError:
            pass
        raise CatalogError(
            f"{path}: cannot update catalog: {exc.strerror or exc}"
        ) from exc


def consume_catalog_fragments(root: Path) -> tuple[Path, ...]:
    """Merge pending fragments under ``root`` into sibling ``.saber`` files.

    All fragments are validated before any catalog is written.  Returns the
    fragment paths that were consumed and removed.
    """

    fragments = discover_fragments(root)
    if not fragments:
        return ()

    by_directory: dict[Path, list[Path]] = {}
    for fragment in fragments:
        by_directory.setdefault(fragment.parent, []).append(fragment)

    plans: list[tuple[Path, dict[str, Any], list[Path], bool]] = []
    for directory in sorted(by_directory):
        catalog_path = directory / SABER_FILE
        if catalog_path.is_file():
            load_catalog(catalog_path)
            data = _read_catalog_json(catalog_path)
        else:
            data = {"nodes": {}}
        nodes: dict[str, Any] = data["nodes"]
        consumed: list[Path] = []
        changed = False
        for fragment in sorted(by_directory[directory]):
            node_name, entry = _read_fragment(fragment)
            if node_name in nodes:
                if nodes[node_name] == entry:
                    # Recover cleanly if a previous run wrote the catalog but
                    # died before removing the fragment.
                    consumed.append(fragment)
                    continue
                raise CatalogError(
                    f"{fragment}: node '{node_name}' already exists in "
                    f"{catalog_path}; refusing to overwrite"
                )
            nodes[node_name] = entry
            changed = True
            consumed.append(fragment)
        if changed or (consumed and not catalog_path.is_file()):
            plans.append((catalog_path, data, consumed, True))
        elif consumed:
            plans.append((catalog_path, data, consumed, False))

    consumed_all: list[Path] = []
    for catalog_path, data, consumed, needs_write in plans:
        if needs_write:
            content = json.dumps(data, indent=2) + "\n"
            _atomic_write(catalog_path, content)
        for fragment in consumed:
            try:
                fragment.unlink()
            except OSError as exc:
                raise CatalogError(
                    f"{fragment}: node was merged into {catalog_path}, but the "
                    f"fragment could not be removed: {exc.strerror or exc}"
                ) from exc
            consumed_all.append(fragment)
    return tuple(consumed_all)


__all__ = ["consume_catalog_fragments", "discover_fragments"]
