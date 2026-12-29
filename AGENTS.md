# AGENTS.md — Saber Foundry Compiler

## Scope and repository layout

This repository is the **Rust compiler, CLI, runtime, and compiler test suite** for Saber Foundry. The desktop IDE is a separate repository and must not be added back here. The retired Python compiler remains preserved on the `legacy-python-compiler` branch for reference; `main` is the canonical Rust implementation.

Local workspace layout (typical sibling checkout):

- `../saber-foundry` — this repository (compiler, CLI, runtime)
- `../saber-ide` — GPUI desktop IDE (Rust)
- `../saber-schema` — shared language-neutral schema repository
- `schema/` — git submodule pointing at `../saber-schema`

Main entry points:

- `crates/saber-cli/src/main.rs` — `saber` CLI (`run`, `check`, `check-node`, `test`, `builtins`)
- `crates/saber-compiler/` — static compiler pipeline: scene/geometry/extraction, catalog/fragments/signals/variables, resolver, bind/validation, preflight, Rust harness generation
- `crates/saber-schema/` — embeds shared schema from `schema/type-system.json` and `schema/intrinsics.json`
- `crates/saber-wire/` — canonical types/coercion, nominal registry/codec, floor semantics, protobuf payload/envelope codec, shared Rust worker support source
- `crates/saber-runtime/` — scheduler/interpreter, worker backends/pools, Python worker source, tracing, `.tests` runner
- `crates/saber-compiler/tests/`, `crates/saber-runtime/tests/`, `crates/saber-cli/tests/` — Rust integration tests
- `tests/fixtures/` — frozen fixture projects used by Rust CLI tests
- `examples/` — local CLI/example playground; do not treat as test fixtures

## Core invariants

- **Plain script nodes are one-shot calls.** Nodes execute through the canonical protobuf boundary; Python nodes run in a fresh namespace per invocation. Event-component script nodes (queue inputs, `emitsOn` output groups, or multiple exec pins) keep one live worker session per activation keyed by `(activation_id, drawn node id)` using the v6 `COMMAND`/`EVENT`/`COMPLETE` session protocol; later exec-ins signal the live worker and never spawn a second instance. There is no `invocation` metadata, persistent inbox, callable, job, or `await` machinery; queues are `queue<T>` canonical data buffers with `add_to_queue`/`close_queue` and `var` handles.
- **No direct graph-variable access from scripts.** Graph variables live in explicit runtime state and are accessed only through `var`, `var_set`, queue handles and `add_to_queue`/`close_queue`.
- **Event-component output groups are last-committed values.** Each data output belongs to an exec-out group (`emitsOn`, default group 0). Emitting/committing a group updates only its pins and retains all other groups' values; reading a never-fired group fails with structured `boundary` / `output.missing` blaming the source node/pin. Live sessions count as wakeup sources; closed sessions are removed.
- **Canonical boundary rules live in `saber-wire`.** Do not duplicate canonical value coercion in other modules.
- **Shared type system comes from schema.** Canonical primitive/resource/container names, value classes, Rust mappings, defaults, and type-picker metadata live in `saber-schema/type-system.json`, and the built-in floor intrinsic catalog lives in `saber-schema/intrinsics.json`, both mounted under `schema/`. Use `saber-schema` rather than hardcoding those sets or Rust mappings. Never edit submodule contents from this repo; update the schema repository and bump the submodule pointer.
- Script node pins may only use the `queue<T>` capability as an input (one draining component per language-configured queue variable); queue outputs, retired `callable`/`job` resources, and bare `queue` are rejected. Rust script pins must use canonical Saber types and the v6 Rust worker ABI.
- Rust node transport currently requires POSIX descriptor passing; Windows Rust transport is unfinished.
- Preserve the CLI/JSON + JSONL trace contract consumed by the IDE. When changing report fields, command options, event payloads, or catalog/graph semantics, also update/test `../saber-ide` (or clearly document the contract change).
- The embedded Python worker (`crates/saber-runtime/src/python/`) is standalone and dependency-free; it must not import any retired host Python package or `google.protobuf`.

## Shared schema workflow

The schema repository is the source of truth for cross-repo semantics:

1. Change `type-system.json`, `intrinsics.json` (or other schema files) in `../saber-schema` and commit/push there.
2. Update this repo's submodule pointer:
   ```bash
   git -C schema pull
   git add schema
   ```
3. Update the IDE's `schema` submodule pointer to the same commit in the same change set.
4. Ensure both compiler and IDE tests pass.

`crates/saber-schema` embeds `schema/type-system.json` and `schema/intrinsics.json` at build time via `include_str!`.

## Environment and tests

Requirements: Rust stable toolchain (`cargo`, `rustc`), Python 3.14+ for Python node execution, and `rustc` for Rust nodes (same toolchain).

Run the full compiler suite from the repository root:

```bash
cargo test --workspace
```

Useful focused commands:

```bash
cargo test -p saber-cli --test cli
cargo test -p saber-runtime --test phase4
cargo test -p saber-runtime --test phase5
cargo run -p saber-cli -- --help
cargo run -p saber-cli -- run tests/fixtures/project/reference.excalidraw
```

Tests are Rust integration tests; frozen fixture projects live under `tests/fixtures/`. Do not add/remove files in `examples/` unless the task explicitly concerns examples.

## Conventions and pitfalls

- Keep graph parsing/extraction/binding separated from execution; `crates/saber-compiler/src/graph_loader.rs` exists so run/check/tests do not drift.
- Preflight must not execute user top-level code; Python preflight syntax-compiles only, Rust preflight builds through the normal artifact cache.
- Fragment merging happens on compile/test operations, not on plain reads; keep error cases atomic without modifying `.saber` or deleting fragments.
- Preserve `.excalidraw` files as standard Excalidraw documents; Saber metadata belongs in `.saber`, `.tests`, `.vars`, and `.signals` sidecars/config text.
- Output conventions: exit `0` success, `1` compile/usage/input error, `2` runtime error; `--json` emits one document on stdout, `--trace-jsonl` streams trace events on stderr.
- Do not commit `target/`, `__pycache__`, build outputs, or local caches.
- Documentation lives in `README.md` and `Documentation/`; update it when CLI behavior or semantics change.
