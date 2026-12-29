# Frozen Semantics Implementation Sprint

> **Date:** 2026-12-28
> **Spine branch:** `spine/frozen-semantics`
> **Spec:** [Frozen Semantics](Language%20Design/Frozen%20Semantics.md) (sections 1.1–1.5). **Note:** persistent invocation metadata/session inbox ABI and old queue/callable/job builtins were later superseded by [Queues and Event Components](Queues%20and%20Event%20Components.md); this sprint record is historical.
> **Follow-up inventory:** [Implementation Inventory](Implementation%20Inventory.md)

This report records what the sprint delivered across `saber-schema`, `saber-foundry`
(compiler, wire, runtime, CLI), and `saber-ide`, plus the additive work intentionally left
for later. It is a status record, not a second specification: Frozen Semantics remains
authoritative where anything here is ambiguous.

## What landed

### Shared schema (`saber-schema`, schema submodule)

- Type-system schema **v2**: `any` retired in favour of the prelude nominal enum `Value`;
  `valueClass` metadata on canonical types/resources; `preludeTypes` (`Value`, `Result`,
  `Error`) and `dynamicType`; Rust alias mapping `SaberValue → Value`.
- New `schema/intrinsics.json`: the canonical catalog of **40 floor intrinsics**
  (contract pins, exec shape, type params/constraints, `partial`), exposed through
  `saber_schema::IntrinsicsIndex` and `CANONICAL_SEMANTICS_VERSION`.
- Both `schema/intrinsics.json` and schema v2 are what the compiler, IDE core, and
  runtime provider bind against, so contracts cannot drift across crates.

### Canonical values, floor semantics, and wire protocol (`saber-wire`)

- `TypeSpec`: `Value` replaces `Any` (`any` is rejected with a migration diagnostic);
  generic/nominal type expressions (`T`, `Point`, `Box<int>`, `Result<T>`, `Error`) with
  context-aware parsing, substitution, and value-class derivation.
- `NominalRegistry` and structural validation for records, enums, aliases, recursive
  types, `Result<T>`, and `Error`; checked casts (`value.as<T>`) return structured
  `value.cast` failures with expected/actual details.
- `FloorProvider`/`IntrinsicProvider`: every 1.2 operation implemented with checked
  integer arithmetic, finite-only floats, Unicode scalar strings, immutable containers,
  map ordering/equality, `Value` tags/casts, deep strict equality, and ordering limits.
- Nominal-aware payload encode/decode: records emit in declaration order with exact
  fields, enums use `{"tag","fields"}`, aliases erase transparently, `Result<T>`/`Error`
  are validated; nominal names never cross the wire.
- `Value` gained the `Bytes` variant (field 8) and worker protocol is now **v4**:
  invocation mode on requests, bidirectional session frames (trigger/reply/complete/
  cancel/close), canonical-value helpers, with core Rust/`rust_support`/Python parity.
- Deterministic golden vectors and an adversarial audit suite (`wire_audit.rs`).

### Catalog schema and compiler (`saber-compiler`, `saber-cli`)

- `.saber` **schema v1**: optional `version: 1` (other versions rejected, writers emit
  it), strict unknown-field rejection, reserved top-level `extensions` ignored,
  reserved `interfaces` rejected, duplicate JSON keys rejected.
- Per-catalog nominal `types` (`record`/`enum`/`alias`, optional `typeParams`,
  recursive, identity/prelude rules) carried on `Catalog`/`NodeSpec` for binding and
  boundary validation.
- Node kinds `script`, `graph`, and **`primitive`** (`intrinsic` + full contract validated
  against `intrinsics.json`; script/provider fields, mocks, defaults, and error pins
  forbidden on primitives).
- Built-in catalog module + **`saber builtins [--json]`** as the IDE/listing source;
  `CATALOG_SCHEMA_VERSION` and `CLI_REPORT_VERSION` constants alongside the independent
  worker-protocol and canonical-semantics versions.
- Node metadata: `typeParams`, `typeConstraints`, `effects` (dot-namespaced, forbidden on
  pure nodes), `invocation` (`stateless` | `persistent`; persistent script nodes require
  `exec 1/1`, persistent graph nodes rejected), pin `valueClass`. Legacy `"string"` error
  pins are accepted and normalized to structured `Error`.
- **Static generic monomorphization** (`bind/generics.rs`): fixed-point unification from
  upstream/downstream wires, int→float widening, constraint checking, per-occurrence
  specialized concrete `NodeSpec`/pin types and `type_args`, with `generic-conflict`,
  `generic-constraint`, `generic-unresolved`, and `generic-graph-inner` diagnostics.
  Generic graph-node inner boundaries are cloned and substituted per instantiation.
- **Value-class ownership verifier** (`bind/ownership.rs`): fan-out, fork capture,
  join/branch crossing, graph-variable class restrictions, loop back-edges/escapes, and
  return-escape checks generalized from the earlier job-specific rule.
- Preflight/check-node treat primitives as first-class artifacts; script/Rust cache keys
  include the new contract metadata; fragments write `version: 1` and reject top-level
  `types`.

### Runtime (`saber-runtime`)

- **Structured `Error`** (`error.rs`): frozen categories (`compile`, `setup`, `boundary`,
  `invocation`, `protocol`, `timeout`, `cancelled`), stable dot-namespaced codes, blame,
  details, trace/stack, canonical `Error` projection, and JSON output. `run --json`
  reports gain additive `error.category`/`code`/`blame`/`details` fields.
- Error pins everywhere receive the structured `Error` value; `await`, `queue_add`,
  `queue_pop`, and graph-node error pins are typed `Error`.
- **Pure failure routing**: pure (`exec 0/0`) failures short-circuit downstream pure
  evaluation; the consuming exec node selects the first failing input in pin order and
  routes to its error pin or fails the activation. Timeout/cancellation remain
  non-catchable.
- **Presence/defaults**: absent inputs use freshly materialized defaults; explicit `null`
  is only valid where the type admits it (`Value`) and never triggers a default; missing
  required inputs fail with `boundary`/`input.missing`.
- **In-process primitives** (`primitive.rs`): `kind: "primitive"` nodes execute directly
  through `FloorProvider` with the logical canonical boundary, pure memoization, and
  structured failures — no worker process or byte serialization.
- **`return` semantics 1.5**: any `return` terminates the enclosing activation
  immediately, including with active/unjoined forks, cancelling/cleaning up descendant
  work; listener returns stay isolated.
- **Persistent invocation sessions** (Phase 4) per the locked ABI: dedicated long-lived
  worker per `(activation, node)`, first trigger owns the session body, later triggers
  are FIFO canonical messages with snapshot inputs, per-trigger replies/`handler.error`,
  `session.closed`, fatal loop failures, teardown on scope return/failure/cancel/timeout,
  scheduler parking with live sessions as external wakeup sources. Complete **Python**
  (`Inbox.recv/try_recv/set_wakeup`, `Message.id/op/inputs/args/reply/fail`) and **Rust**
  (`Inbox`, `Message`, `IntoOutputs` replies, typed accessors) ABIs.

### Conformance and tests

- `tests/conformance/semantics_v1.json`: **250 executable vectors** covering all 40
  intrinsics, every partial-op failure class, `Value` tags/casts, nominal checked casts,
  Unicode/map ordering, and numeric boundaries, plus a README and a Rust runner that
  enforces catalog bijection and error-code registry coverage.
- Integration coverage grew to: compiler phase2 **35** tests (catalog v1, generics,
  ownership), runtime phase4 **71** tests (errors, pure failures, presence, primitives,
  generics, return semantics, persistent Python/Rust sessions), wire **61** unit +
  golden + **8** audit + **3** conformance, CLI **13**, phase3 **9**, phase5 **6**,
  schema **4**. `cargo test --workspace` passes.
- `saber-ide` core: `saber-core` **88** tests pass; `cargo check --workspace
  --all-targets` passes (one pre-existing `saber-host` PTY test fails without a desktop
  terminal). GUI changes were not visually verified here; see
  [Manual IDE Verification](Manual%20IDE%20Verification.md).

### IDE coordination (`saber-ide`)

- Schema v2 migration: `any` → `Value` across canonical type handling, pickers, mocks,
  stubs, signals/variables defaults, and validation fallbacks.
- Catalog schema v1 support in `saber-core`: embedded `type-system.json` and
  `intrinsics.json`; version/extensions/interfaces/strict-field validation; top-level
  `types`; `primitive` nodes validated against intrinsics and rendered with builtin-style
  presentation; metadata/valueClass/Error pin parsing; writers preserve the new fields.

## Known additive follow-ups

These were deliberately left out of the sprint or are explicitly additive under Frozen
Semantics:

- **Formal interfaces** (`interfaces`) remain a reserved extension; `abstract: true` +
  mocks are the current placeholder contract.
- **Effect enforcement beyond declarations**: purity is derived from `exec 0/0` and only
  pure nodes are memoized/on-demand evaluated; capability tokens, effect checking, and
  sandboxing are additive. No speculative fusion/reordering optimizer exists yet.
- **Ownership**: the verifier covers the statically checkable wire/region/variable rules
  and is conservative for unresolved generics/unreachable code; runtime affine drop
  cleanup, full must-consume-on-all-paths analysis, and cancellation-as-consumption are
  additive. Generic inner graph ownership is not re-verified after substitution.
- **Persistent sessions**: request/reply only (fire-and-forget additive); persistent
  graph nodes are rejected at catalog load; Rust tuple replies cover up to arity 8 and
  numeric convenience is `i64`; session polling currently uses a short (~2 ms) poll
  multiplexed with the event channel.
- **Generic script providers**: generic primitives, nominal types, and graph nodes are
  fully monomorphized; direct generic script functions are best-effort concrete
  specialization at invocation, with deeper language-level generic providers left open.
- **Nominal values**: decoded records use canonical sorted maps in memory and re-emit in
  declaration order on encode; cross-catalog/shared nominal libraries are future work.
  `less<T>` through a type alias relies on compiler substitution to the underlying type.
- **Runtime type-argument inference** in `primitive.rs` remains as a fallback for graphs
  built without compiler monomorphization (e.g. direct test construction); the compiler
  is now authoritative for resolved type arguments.
- **CLI/report contract**: `run --json` carries additive structured error fields; `check`
  and `test` JSON documents and execution records keep their legacy fields. Error `cause`
  chains are additive later.
- **IDE** (superseded by [IDE Parity Plan](IDE%20Parity%20Plan.md), which added the
  visual editors/pickers, `saber builtins` picker, and structured `Error`/report
  display): IDE schema/contract validation remains a separate lightweight
  reimplementation in `saber-core` (INV-15).
- **Conformance scope**: vectors exercise single-call pure semantics and representative
  nominal shapes; recursive/generic nominal vectors, wire golden vectors for sessions,
  and cross-backend execution vectors beyond the Rust floor provider are additive.
- **PLATFORM**: Rust worker transport still requires POSIX descriptor passing; Windows
  support remains unfinished.

See [Implementation Inventory](Implementation%20Inventory.md) for the cleanup-pass
inventory of pragmatic shortcuts, module placement notes, and improvement candidates.
