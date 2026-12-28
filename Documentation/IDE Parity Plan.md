# IDE Parity Plan (Frozen Semantics)

> **Date:** 2026-12-28
> **Repos:** `saber-ide` (implementation), `saber-foundry` (compiler/CLI contract), `saber-schema`
> **Related:** [Frozen Semantics Implementation Sprint](Frozen%20Semantics%20Implementation%20Sprint.md) · [Implementation Inventory](Implementation%20Inventory.md) · [Manual IDE Verification](Manual%20IDE%20Verification.md)

The IDE stays an out-of-process consumer of `schema/` and the `saber` CLI. It does not
re-implement runtime semantics; parity means understanding/preserving new formats,
authoring valid files, consuming backend knowledge (`saber builtins`, structured
errors/blame), and exposing metadata visually where practical.

## Locked decisions

- **Run remains terminal-only** for now. Structured run-error data is parsed in
  `saber-core`/`saber-host` and surfaced through existing diagnostics/status surfaces;
  a dedicated run-report viewer is deferred.
- **Error pins are `Error`**: IDE authoring always writes `"type": "Error"`; legacy
  `"string"` error pins still load and are normalized to `Error`.
- **Full structured `types` editor** in the catalog editor as a UI sugar layer over the
  existing JSON editing/preservation model (record/enum/alias declarations, fields,
  variants, type params).
- **Built-in intrinsic catalog** comes from `saber builtins --json` through the host,
  with a graceful unavailable state for older backends (embedded `schema/intrinsics.json`
  remains the local validation source).
- **Persistent node UI** scope is toggle + validation + inbox scaffold + indicator;
  no session/run inspector (runtime exposes no session trace events yet).

## Workstreams

### P0 — Contract truth & authoring defaults (`saber-core`)

- Normalize error pins to `Error` on load; write `Error` in every scaffold/contract
  builder; update agent prompt (`Error`, `Value` including `Bytes`, persistent ABI).
- Persistent authoring: validation (script only, `exec 1/1`, no abstract/graph/primitive),
  metadata writing, Python/Rust inbox scaffold signatures.
- Primitive safety helpers (no kind conversion, fixed contracts).
- Shared validation helpers for effects/invocation/valueClass/error normalization and
  expanded stub type validation (nominal/prelude/generic pins).
- Tests for scaffolds, normalization, validation, prompts.

### P1 — Built-in intrinsic catalog (`saber-core` + `saber-host`)

- `saber-core::intrinsics`: `IntrinsicCatalog`/`IntrinsicEntry` parser for
  `saber builtins --json`; search/grouping; `to_project_entry_json(local_key)` emitting
  compiler-valid project primitive entries (no `partial`/`abstract`; `typeParams`/
  `typeConstraints` when non-empty).
- `saber-host::workspace::builtins_catalog()` invoking `builtins --json` with timeout,
  structured result, graceful failure for unsupported backends; parser/command tests.

### P2 — Structured errors, diagnostics, reports (`saber-core`)

- Extend `CanvasDiagnostic` with optional structured fields (category, blame, details,
  trace) and resolve `blame.node`/`blame.pin` to canvas elements/pins.
- Typed `run` report/error parser (`RunReportSummary`/`RunFailure`) with legacy fallback.
- Typed `saber test --json` summary parser for the Node Tests output modal (later UI).
- Check-report parsing covers new diagnostic codes and structured fields.

### P3 — Authoring UI for new metadata (`saber-app` + core edit APIs)

- Node Contract modal: invocation toggle (script only, exec 1/1), effects editor
  (disabled/validated for pure), pin `valueClass`, `typeParams`, nominal/generic type
  picker, error pin type fixed to `Error`.
- New Node modal: invocation/persistent scaffold; error pin `Error`; compact advanced
  fields.
- Catalog editor: primitive guard/read-only contract; structured metadata editors.

### P4 — Catalog editor Types editor & built-in picker (`saber-app` + core)

- Structured top-level `types` editor (records/enums/aliases, fields/variants, type
  params) layered on the JSON catalog model with validation feedback and preservation.
- Primitive/intrinsic picker from `builtins_catalog()` with contract preview and
  insertion of a validated project primitive entry under a unique local key.
- Inspector: primitive contract summary, invocation/effects/type params/valueClass
  display and badges.

### P5 — Tests, docs, manual verification

- Core/host tests per workstream; app state/unit tests where feasible; headless visual
  checks if the environment permits; no desktop GUI verification.
- Append all IDE visual/interactive changes to
  [Manual IDE Verification](Manual%20IDE%20Verification.md).
- Update `saber-ide` docs/AGENTS for new capabilities and backend expectations.

## Execution batching

1. **Batch 1 (parallel, merged):** P0 core/scaffolds/prompts, P1 intrinsics+host, P2
   diagnostics/report parsers.
2. **Batch 2 (UI, merged):** node contract & new-node modals; catalog editor metadata +
   structured Types editor; intrinsic picker + inspector metadata + structured
   tests/diagnostics display.
3. **Batch 3 (merged):** tests, docs, manual verification list, worktree cleanup.

## Status (2026-12-28)

- **Merged in `saber-ide` main:** P0–P5 above (`98e6526`, `0dfa084`, `6cdf862`,
  `1f387d0`, plus core/host batches `6b9927b`, `d5e47c2`). After the post-parity
  cleanup pass: `saber-core` 127 tests, `saber-app` 89 unit tests, `saber-host`
  48 tests (with `SABER_CLI`), workspace check/fmt/clippy clean with the schema
  submodule present.
- **Post-parity cleanup:** removed dead public helpers, consolidated the duplicate
  type parser (`scaffold.rs` now uses `catalog/nominal.rs`), moved pure
  formatters into `saber-core::{format,report}`, shared duplicate-key JSON
  parsing and value-class cycling in core, reused report field parsing in
  diagnostics, and refreshed stale docs/inventory rows (INV-16/17/18/31/32–39).
- **Deferred / additive:**
  - Free-form pin type text with contextual validation is in place; a full type
    picker/type-ahead (nominal types, `Result<T>`, type params) is still deferred.
  - Graph-node and abstract-script node tests remain ineligible in the IDE (CLI
    supports graph node suites; revisit with the test runner UI).
  - Check output modal still uses its existing text formatter; structured check data
    is surfaced in the canvas diagnostics panel and inspector.
  - Built-in catalog uses `saber builtins --json` only (graceful unavailable state, no
    embedded fallback); cached per app session with retry.
  - Run remains terminal-only; no run report viewer or structured run error surface.
  - IDE GUI was not visually driven in this environment; see
    [Manual IDE Verification](Manual%20IDE%20Verification.md) for the full manual list.
