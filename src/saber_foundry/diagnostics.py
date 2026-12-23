"""Shared diagnostic model for compilation stages."""

from __future__ import annotations

from dataclasses import dataclass


@dataclass(frozen=True, slots=True)
class Diagnostic:
    code: str
    message: str
    element_id: str | None = None
    severity: str = "error"
