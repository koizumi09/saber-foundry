"""Shared Saber type-system metadata loaded from the schema submodule."""

from __future__ import annotations

import json
from pathlib import Path
from typing import Any

_SCHEMA_PATH = Path(__file__).resolve().parent / "_schema" / "type-system.json"


def _load_schema() -> dict[str, Any]:
    with _SCHEMA_PATH.open(encoding="utf-8") as handle:
        return json.load(handle)


TYPE_SYSTEM = _load_schema()

CANONICAL_PRIMITIVES: tuple[dict[str, Any], ...] = tuple(
    TYPE_SYSTEM["canonical"]["primitives"]
)
CANONICAL_RESOURCES: tuple[dict[str, Any], ...] = tuple(
    TYPE_SYSTEM["canonical"]["resources"]
)
CANONICAL_CONTAINERS: tuple[dict[str, Any], ...] = tuple(
    TYPE_SYSTEM["canonical"]["containers"]
)

PRIMITIVE_TYPES = frozenset(item["name"] for item in CANONICAL_PRIMITIVES)
RESOURCE_TYPES = frozenset(item["name"] for item in CANONICAL_RESOURCES)
CONTAINER_TYPES = frozenset(item["name"] for item in CANONICAL_CONTAINERS)
VARIABLE_RESOURCE_TYPES = frozenset(
    item["name"] for item in CANONICAL_RESOURCES if item.get("variable") is True
)
VARIABLE_TYPES = PRIMITIVE_TYPES | CONTAINER_TYPES | VARIABLE_RESOURCE_TYPES

PRIMITIVE_RUST_TYPES: dict[str, str] = {
    item["name"]: item["rustType"] for item in CANONICAL_PRIMITIVES
}
CONTAINER_RUST_TYPES: dict[str, str] = {
    item["name"]: item["rustType"] for item in CANONICAL_CONTAINERS
}

RUST_TYPES: tuple[dict[str, Any], ...] = tuple(TYPE_SYSTEM["rustTypes"])
RUST_TYPES_BY_CANONICAL: dict[str, frozenset[str]] = {
    canonical: frozenset(aliases)
    for canonical, aliases in TYPE_SYSTEM["rustAliases"].items()
}
RUST_ALIAS_TO_CANONICAL: dict[str, str] = {
    alias: canonical
    for canonical, aliases in RUST_TYPES_BY_CANONICAL.items()
    for alias in aliases
}

DEFAULT_CANONICAL_TYPE = TYPE_SYSTEM["defaults"]["canonical"]
DEFAULT_RUST_TYPE = TYPE_SYSTEM["defaults"]["rust"]
