# AGENTS.md — Saber Foundry Compiler

## Scope and repository layout

This repository is the **compiler, CLI, runtime, and compiler test suite** for Saber Foundry. The desktop IDE is a separate repository and must not be added back here.

Local workspace layout (typical sibling checkout):

- `../saber-foundry` — this repository (compiler, CLI, runtime)
- `../saber-ide` — Svelte/Tauri desktop IDE
- `../saber-schema` — shared language-neutral schema repository
- `src/saber_foundry/_schema` — git submodule pointing at `../saber-schema`

Main entry points:

- `src/saber_foundry/cli.py` — `saber` CLI (`run`, `check`, `check-node`, `test`)
- `src/saber_foundry/graph_loader.py` — shared graph load/bind pipeline used by CLI run/check/tests
- `src/saber_foundry/catalog.py` — `.saber` catalog parsing/validation
- `src/saber_foundry/types.py` — canonical pin type grammar, protobuf payload schemas
- `src/saber_foundry/type_system.py` — loads shared schema from `_schema/type-system.json`
- `src/saber_foundry/canonical.py` — canonical value coercion/validation
- `src/saber_foundry/variables.py` — `.vars` parsing and value/Rust variable type handling
- `src/saber_foundry/bind.py` — spatial graph binding to executable/stateless `BoundGraph`
- `src/saber_foundry/execution/interpreter.py` — stateless graph orchestrator
- `src/saber_foundry/execution/node_runtime.py` — isolated node boundary, protobuf round-trip
- `src/saber_foundry/execution/compiler.py` / `preflight.py` — node compilation and recursive graph preflight
- `src/saber_foundry/rust_runtime.py` / `rust_support.rs` — Rust node worker generation/runtime
- `src/saber_foundry/node_tests.py` / `test_worker.py` — `.tests` runner
- `tests/` — compiler tests and frozen fixtures
- `examples/` — local CLI/example playground; do not treat as test fixtures

## Core invariants

- **Stateless node paradigm is canonical.** Nodes are isolated calls; there is no persistent per-node state. Python nodes execute in a fresh namespace per invocation. Same-language calls still serialize through the canonical protobuf boundary.
- **No direct graph-variable access from scripts.** Graph variables live in explicit runtime state and are accessed only through `var`, `var_set`, queues, callables/jobs, and related built-ins.
- **Canonical boundary rules live in `canonical.py`.** Do not duplicate canonical value coercion in other modules.
- **Shared type system comes from schema.** Canonical primitive/resource/container names, Rust mappings, defaults, and type-picker metadata live in `saber-schema/type-system.json`, mounted at `src/saber_foundry/_schema/type-system.json`. Use `type_system.py` rather than hardcoding those sets or Rust mappings. Never edit submodule contents from this repo; update the schema repository and bump the submodule pointer.
- Script node pins cannot use resource types (`queue`, `callable`, `job`); Rust script pins must use canonical Saber types.
- Rust node transport currently requires POSIX descriptor passing; Windows Rust transport is unfinished.
- Preserve the CLI/JSON + JSONL trace contract consumed by the IDE. When changing report fields, command options, event payloads, or catalog/graph semantics, also update/test `../saber-ide` (or clearly document the contract change).

## Shared schema workflow

The schema repository is the source of truth for cross-repo semantics:

1. Change `type-system.json` (or future schema files) in `../saber-schema` and commit/push there.
2. Update this repo's submodule pointer:
   ```bash
   git -C src/saber_foundry/_schema pull
   git add src/saber_foundry/_schema
   ```
3. Update the IDE's `schema` submodule pointer to the same commit in the same change set.
4. Ensure both compiler and IDE tests pass.

The wheel/package includes `_schema/*.json` via `pyproject.toml` package data; keep that intact if adding schema files.

## Environment and tests

Requirements: Python 3.14+, `protobuf>=5.26`, and `rustc` for Rust-node tests.

Run the full compiler suite from the repository root:

```bash
PYTHONPATH=src python3 -m unittest discover -s tests -q
```

Useful focused commands:

```bash
PYTHONPATH=src python3 -m unittest tests.test_cli -q
PYTHONPATH=src python3 -m unittest tests.test_graph_variables tests.test_stateless_runtime -q
PYTHONPATH=src python3 -m saber_foundry --help
PYTHONPATH=src python3 -m saber_foundry run examples/reference.excalidraw
```

Tests use `unittest` and frozen fixtures in `tests/fixtures/`. Do not add/remove files in `examples/` unless the task explicitly concerns examples.

## Conventions and pitfalls

- Keep graph parsing/extraction/binding separated from execution; `graph_loader.py` exists so run/check/tests do not drift.
- Preflight must not execute user top-level code; Python preflight syntax-compiles only, Rust preflight builds through the normal artifact cache.
- Fragment merging happens on compile/test operations, not on plain reads; keep error cases atomic without modifying `.saber` or deleting fragments.
- Preserve `.excalidraw` files as standard Excalidraw documents; Saber metadata belongs in `.saber`, `.tests`, `.vars`, and `.signals` sidecars/config text.
- Output conventions: exit `0` success, `1` compile/usage/input error, `2` runtime error; `--json` emits one document on stdout, `--trace-jsonl` streams trace events on stderr.
- Do not commit `__pycache__`, build outputs, or local caches.
- Documentation lives in `README.md` and `Documentation/`; update it when CLI behavior or semantics change.
