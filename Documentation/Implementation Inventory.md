# Implementation Inventory

> **Date:** 2026-12-28
> **Scope:** cleanup pass after the [Frozen Semantics Implementation Sprint](Frozen%20Semantics%20Implementation%20Sprint.md)
> **Repos:** `saber-foundry`, `saber-ide`, `saber-schema`

This is an honest inventory of pragmatic shortcuts, duplicated or provisional
mechanisms, and module-placement decisions made during the sprint. It is not a
list of bugs: everything here passes the current test suite. Items are ordered
roughly by how likely they are to need attention as the system grows.

## Cleanup pass summary

- **Formatting:** `cargo fmt --all` applied across `saber-foundry` and
  `saber-ide/gpui` (both were drifting after the sprint).
- **Clippy:** `cargo clippy --workspace --all-targets` is clean in
  `saber-foundry` and `saber-ide` (`saber-core`, `saber-app`).
  - `SemanticError.details` is now boxed (`Option<Box<JsonValue>>`), shrinking
    `Result<_, SemanticError>` below the large-error threshold.
  - Large enum variants in the interpreter (`ActivationStatus::Failed`,
    `SessionEntry::Live`, `Resolution::Failed`) are boxed.
  - Mechanical fixes: slice-from-reference clones in tests, needless returns,
    `&mut Vec` → `&mut [_]`, a `while let` loop, a complex tuple type alias.
  - A few private helpers carry documented `#[allow(clippy::too_many_arguments)]`
    or `#[allow(clippy::result_large_err)]` (explicit error-builder arguments and
    test helpers mirroring public `Result` types).
- **Module housing:**
  - `saber-compiler/src/catalog/parse.rs` (≈1990 lines) split into
    `catalog/parse/{mod,metadata,pins,types,primitive,node}.rs`; removed a
    duplicated identifier predicate, a redundant reserved-name wrapper, unused
    helper parameters, and a `let _ = context` suppression. No behaviour change.
  - `saber-ide` `saber-core/src/catalog.rs` (≈3830 lines) split into
    `catalog/{mod,nominal,node,pins,metadata,primitive,tests}.rs`; removed an
    unused binding and a no-op validation block.
- **Inventory below** records what was deliberately left as-is, with locations
  and suggested follow-ups.

### Post-IDE-parity update (2026-12-28)

The IDE parity batches resolved or narrowed several items above; see
[IDE Parity Plan](IDE%20Parity%20Plan.md) and [Manual IDE Verification](Manual%20IDE%20Verification.md):

- **INV-15 (validation duplication): still open.** `saber-core` keeps its lightweight
  schema/type/intrinsic mirror; cross-repo conformance fixtures or a compiler catalog
  check command remain the recommended mitigation.
- **INV-16 (IDE UI coverage): largely resolved.** Node contract/new-node modals edit
  invocation, effects, typeParams, pin valueClass and typed error pins; catalog editor
  has inline metadata editing and a full structured `types` editor; primitive picker,
  inspector metadata, and structured diagnostics/Node Tests display landed. Remaining
  gaps: no type-ahead picker for nominal/generic pin types (free-form text with
  contextual validation), graph-node/abstract-script tests ineligible, check output
  modal still text-only, and no GUI visual verification in this environment.
- **INV-17 (IDE built-in list): partially resolved.** Primitive creation/picking now
  consumes `saber builtins --json`; the hardcoded `builtin_nodes()` list remains for
  canvas/project builtin semantics.
- **INV-18 (IDE default/mock coercion): still open** for nominal/generic/prelude
  defaults and mocks; scaffolding pin validation is now contextual (nominal/generic/
  prelude accepted).
- **INV-02/INV-19/INV-20 (run/report surface):** `saber-core` now parses structured run
  errors and test reports and surfaces structured diagnostics/test output; Run itself
  remains terminal-only by decision, and `check`/`test` CLI JSON stay legacy/additive.

## Module housing map

| Area | Where it lives | Notes |
|---|---|---|
| Canonical type/value grammar, nominal registry, casts | `saber-wire/src/{types,canonical,nominal,error}.rs` | Single source of truth for canonical boundary rules; other crates delegate here |
| Floor intrinsic semantics + reference provider | `saber-wire/src/semantics.rs` | Code registry documented in module docs; vectors in `tests/conformance/semantics_v1.json` |
| Wire payload/envelope + session frames | `saber-wire/src/{payload,envelope,proto}.rs` | Worker-side mirrors live in `rust_support/` and `runtime/src/python/saber_wire.py` |
| Worker-side Rust support (stateless + persistent ABI) | `saber-wire/src/rust_support/*.rs` | Concatenated into generated node harnesses; must stay standalone/dependency-free |
| Built-in intrinsic catalog | `schema/intrinsics.json` → `saber-schema::IntrinsicsIndex` | Compiler/IDE/runtime all read the embedded schema |
| `.saber` parsing, nominal types, primitive contract checks | `saber-compiler/src/catalog/{mod,builtin,parse/*}.rs` | Split by responsibility; `mod.rs` still holds `NominalRegistry`-adjacent declaration summaries |
| Catalog-specific value coercion helpers | `saber-compiler/src/catalog/mod.rs` | Candidate to move into a nominal/coercion submodule if `mod.rs` keeps growing |
| Generic monomorphization | `saber-compiler/src/bind/generics.rs` | Runs after node binding, before wire validation/ownership |
| Ownership/value-class verifier | `saber-compiler/src/bind/ownership.rs` | Post-bind, read-only over `BoundGraph` |
| Runtime structured errors | `saber-runtime/src/error.rs` | Runtime counterpart of `saber_wire::SemanticError` |
| In-process floor primitives | `saber-runtime/src/primitive.rs` | Logical canonical boundary + type-arg inference bridge |
| Persistent session transport | `saber-runtime/src/session.rs` | Dedicated worker process manager/thread + event channel |
| Persistent scheduler integration | `saber-runtime/src/interpreter/sessions.rs` | Session ownership, FIFO triggers, replies, teardown, parking |
| Persistent Python ABI | `saber-runtime/src/python/worker.py` | `Inbox`/`Message` live in the embedded worker |
| Persistent Rust ABI | `saber-wire/src/rust_support/session.rs` | `Inbox`/`Message`/`IntoOutputs` in generated harness scope |
| CLI commands | `saber-cli/src/{main,run,check,test_cmd,builtins,...}.rs` | `builtins` is a leaf command; report builders remain in their command modules |
| IDE schema/contract mirror | `saber-ide/gpui/crates/saber-core/src/{schema.rs,catalog/*}.rs` | Lightweight reimplementation for IDE validation/preservation; compiler remains authoritative |

## Pragmatic shortcuts and improvement candidates

| ID | Area | Shortcut / current state | Why acceptable now | Suggested follow-up |
|---|---|---|---|---|
| INV-01 | Runtime vs compiler generics | `runtime/src/primitive.rs` still contains runtime type-argument inference (including a `value.as<T>` tag fallback), duplicating part of the compiler's monomorphization solver | Needed for graphs built directly in runtime tests and as a bridge; compiler now specializes all bound graphs and its concrete pins take precedence | Also note primitive `.tests` suites decode generic pins through the dynamic shape in `node_tests/runner.rs`. Consider gating the runtime fallback to test-only construction or extracting a shared type-arg contract; remove tag fallback once every execution path is monomorphized |
| INV-02 | Runtime errors | Legacy `NodeRuntimeError`/`ExecutionError` string fields coexist with `StructuredError`; `run --json` has additive structured fields while `check`/`test` JSON and execution records/traces keep legacy error strings | Keeps IDE/CLI consumers working while they migrate; structured fields are stable and additive | Consolidate on `StructuredError` once IDE consumes structured fields; add structured error objects to records/trace events and `check`/`test` reports |
| INV-03 | Error-code registry | Wire/semantics codes are documented in `semantics.rs` and tested by conformance vectors, but runtime codes (`node.exception`, `handler.error`, `session.closed`, `intrinsic.type_args`, `input.missing`, …) are not in one machine-readable registry | Wire registry is covered by tests; runtime codes are few and documented in code comments/tests | Move the full stable error-code registry into `saber-schema` (or a versioned JSON file) with a test that every emitted code is registered |
| INV-04 | Worker protocol implementations | Envelope/session-frame codecs are hand-written three times (core Rust, embedded `rust_support`, Python `saber_wire.py`); golden vectors cover payloads but session frames and v4 request fields only have unit/round-trip tests, not shared golden vectors | Inherent to standalone embedded workers; parity tests and audit suite currently pass | Add versioned golden bytes for v4 session frames and persistent requests, run against core Rust, generated harness support, and Python |
| INV-05 | Persistent transport | Session manager uses a dedicated manager thread plus ~2 ms polling multiplexed with an event channel for commands/worker events | Simple, cross-platform, responsive enough; tests are fast | Replace polling with a blocking selector/`Condvar`/`poll(2)` when idle CPU efficiency or latency matters |
| INV-06 | Persistent Rust ABI ergonomics | `IntoOutputs` tuple replies implemented up to arity 8; numeric convenience is `i64`; `msg.op`/`msg.inputs`/`msg.args` are `SaberValue` with typed accessors | Covers canonical types and common replies with small macro surface | Add macro-generated wider tuples/typed `op` helpers if node authors need them; keep `SaberValue` as the canonical bridge |
| INV-07 | Persistent scope | Persistent graph nodes are rejected at catalog load (runtime keeps a defensive error); primitive-persistent entries are rejected by primitive rules; fire-and-forget is not supported | Frozen ABI only defines script-node bodies and request/reply; graph-level inbox primitives are undesigned | Design inbox/receive primitives if persistent graph nodes become desirable; add per-operation fire-and-forget as an additive message option |
| INV-08 | Persistent tests | Several lifecycle tests synchronize with short sleeps and worker PID marker files (bounded by 5–10 s timeouts) | Practical way to observe child-process teardown and cancellations without OS test hooks | Expose session lifecycle events/trace hooks (also useful for IDE) and wait on events instead of sleeps/PID files |
| INV-09 | Ownership verifier | Conservative: skips unresolved generics/unknown types; loop ordering uses DFS preorder within SCC as a heuristic; no must-consume-on-all-paths check; no runtime affine drop/cleanup; generic inner graphs are not re-verified after substitution | Sound for current tests and avoids false positives; frozen phases allow progressive enforcement | Add a fixed-point CFG must-consume analysis, re-run ownership on specialized subgraphs, and runtime drop/cleanup handlers for affine values |
| INV-10 | Ownership enforcement scope | Graph variables reject `job`/`callable`/affine/linear; return escapes of linear/affine values rejected; cancellation-as-consumption not modeled | Matches current resources (`queue` shared, `job` linear, `callable` immutable) | Revisit when new resource/service classes arrive |
| INV-11 | Generics provider depth | Generic primitives, nominal types, and generic graph nodes are fully monomorphized; direct generic script nodes are best-effort per-occurrence concrete specialization; inner graph template boundaries rely on the graph node's catalog registry | Frozen 1.4 explicitly leaves deep generic script providers for later; cross-catalog nominal libraries are future work | Define language-level generic script provider contract if needed; add cross-catalog nominal namespacing |
| INV-12 | Generics specialization | Each generic occurrence clones and specializes its `NodeSpec`/cloned subgraph; no sharing of specialized definitions/cache entries across occurrences | Keeps the transformation local and sound; artifact/cache keys include specialized metadata | Optionally intern specialized definitions to reduce compile/cache duplication for heavily reused generic graphs |
| INV-13 | Nominal in-memory shape | Decoded nominal records are canonical sorted `BTreeMap` values; declaration order is restored only when re-encoding through a registry-aware schema | Wire contract requires declaration-order emission, which encode guarantees; runtime equality is order-independent | If reflection or ordered record iteration becomes user-visible, add an ordered record representation or field-order accessor |
| INV-14 | Aliases in `less<T>` | `FloorProvider` checks the raw `TypeSpec` for `less<T>`; aliases rely on compiler substitution to their underlying type | Bound graphs are specialized before runtime; direct provider calls with aliases are uncommon | Resolve nominal aliases inside the provider when a registry is available |
| INV-15 | IDE validation duplication | `saber-core` has its own lightweight type parser, nominal registry, primitive validator, and schema mirror rather than importing compiler code | IDE must stay out-of-process and the IDE repo intentionally consumes only `schema/` + CLI contracts | Add cross-repo conformance fixtures (shared invalid/valid catalog corpus) or a compiler-provided `saber check-catalog` mode the IDE can call for authoritative validation |
| INV-16 | IDE UI coverage | New metadata (`types`, `typeParams`, `typeConstraints`, `effects`, `invocation`, `valueClass`) is parsed/validated/preserved but has no dedicated visual editors or pickers; inspector only shows `primitive · <intrinsic>` | UI work was out of scope and cannot be visually verified headlessly here; raw JSON editing preserves fields | Add visual editors/pickers, pin `valueClass`/effects badges, and consume `saber builtins --json` for a primitive picker |
| INV-17 | IDE built-in list | `saber-core` still has a hardcoded 19-node builtin-name list for project builtins, separate from the 40 embedded intrinsic specs used for primitive validation | The list serves canvas/project semantics (built-in node names), while intrinsics are floor catalog entries | Derive or reconcile the builtin list from the intrinsic catalog/schema where concepts overlap |
| INV-18 | IDE default/mock coercion | Nominal/generic/prelude pin defaults and mocks are preserved but not structurally coerced in `saber-core`; script scaffolding pin-type validation is canonical-only | Compiler is authoritative for catalog validation; IDE avoids false rejection while editing | Share coercion rules or defer diagnostics to compiler check output |
| INV-19 | CLI report versioning | `CLI_REPORT_VERSION` const exists but no JSON document emits a report version; `run --json` got additive fields without a version marker | Existing IDE contract preserved; additive fields are backward compatible | Emit `reportVersion` when the IDE consumer is updated to match, with a versioned report policy |
| INV-20 | `check`/`test`/preflight errors | Compile/load/preflight errors still use legacy flat JSON shapes; only runtime failures in `run --json` include `category`/`code`/`blame`/`details` | Exit codes and diagnostics contracts are unchanged for IDE | Map compile/load/preflight errors onto the structured error categories too, or document their diagnostic shape as separate from runtime `Error` |
| INV-21 | Reserved names | `catalog/parse/mod.rs::is_reserved_type_name` hardcodes `"any"` alongside schema-derived reserved names to prevent redefinition of the retired type; `saber-wire`/Python keep explicit `"any"` rejection hints | Intentional migration guard; tests assert `"any"` is rejected | Move retired type names into schema metadata if more accumulate |
| INV-22 | Catalog module size | `catalog/mod.rs` still holds declaration summary types and catalog-level JSON coercion helpers (~900 lines after the split) | Coherent enough and avoids churn; parser split already removed the worst hotspot | Move coercion helpers and `TypeDeclKind`/`TypeDeclarationSummary` into a nominal/types submodule if it grows |
| INV-23 | Duplicate-key visitor | `DuplicateKeyCheck` in `catalog/parse/mod.rs` has repetitive per-value visitor methods | Small, explicit, easy to audit | Optionally generate with a macro if more JSON value kinds are added |
| INV-24 | Nominal/semantics test placement | `saber-wire/src/nominal.rs` (≈1795 lines) and `semantics.rs` (≈1277 lines) keep large inline unit-test modules | Idiomatic Rust, tests are close to implementation | Split tests into `#[cfg(test)] mod tests;` files if those modules keep growing |
| INV-25 | Targeted clippy allows | A handful of private functions use `#[allow(clippy::too_many_arguments)]` / `#[allow(clippy::result_large_err)]` (recursive coercion context, error-builder args, test helpers) | Adding context structs or boxing public result errors would add churn without near-term value | Bundle `CoerceCtx` in `nominal.rs` and box `ExecutionError` in public runtime results if these surfaces expand |
| INV-26 | Conformance coverage | Vectors cover single-call pure floor semantics, representative nominal shapes, and all 40 intrinsics; no recursive/generic nominal vectors, persistent-session behaviour vectors, or backend-runner vectors yet | Core 1.2 semantics are exhaustively covered and already caught regressions during the audit | Add recursive/generic nominal cases, wire/session golden vectors, and let future backends run the same vector file |
| INV-27 | Local repo configuration | `saber-schema` main advanced locally with the sprint schema commits; submodule pointers match in compiler and IDE, but nothing was pushed to the remote. Local submodule URL overrides (`../saber-schema`) were needed to initialize checkouts in this environment | Offline sandbox; no remote credentials assumed | Push `saber-schema` main and ensure CI clones the submodule at `7bb613e`; keep all three repos' pointers aligned |
| INV-28 | Runtime builtins vs library | Kernel still implements `branch`/`fork`/`join`/`sequence`/queues/signals/callables/jobs/variables in the interpreter rather than as a generic resource model/library | Pre-existing design direction (see Language Design notes); changing it is a major architectural step | Continue questioning builtins vs library resources over a generic resource model when designing the next layer |
| INV-29 | Graph input defaults | Runtime defaults work on ordinary node bindings, but graph `start` pins have no default support in `bind/start.rs` (`has_default: false`) and the CLI requires every graph input up front | Graph inputs are explicit CLI arguments today; default semantics for node pins were the sprint target | Extend the graph signature/start binding and CLI argument parsing so omitted graph inputs can use declared defaults (and explicit null stays distinct) |
| INV-30 | Compiler helper duplication | `catalog/pins.rs` has structurally duplicated default/mock coercion blocks that differ mainly in diagnostic codes; `catalog/primitive.rs` has two similar pin-formatting helpers (intrinsic vs project pins) with fallback differences; value-class/resource error formatting overlaps in shape with pin checks | Each variant produces the intended diagnostics and is covered by catalog tests; merging them during the split would have risked message drift | Factor a shared coercion/formatting helper with an explicit diagnostic-code parameter, covered by existing tests |
| INV-31 | IDE unused public surface | Sprint-added public helpers/fields used only internally or by tests (`IntrinsicsSchema::contains`, `TypeSystemSchema::{primitives,resources,containers,is_prelude_type}`, `NodeInvocation::as_str`, `TypeDeclKind::as_str`, `IntrinsicSpec.partial` direct reads) are kept as public API | Likely consumers for the planned visual editors/pickers; keeping them avoids churn while the UI is pending | Trim or consume them when the metadata/intrinsics UI lands; re-evaluate visibility then |

## Guiding-principles review

Reviewed against `Documentation/Code Philosophy.md`, `Documentation/Self Representation.md`,
and the Language Design notes.

### What stayed on track

- **Explicitness & portability:** `Value` is the only dynamic type; nominal
  records/enums/aliases, `Result<T>`, and `Error` cross worker boundaries as
  declared structural shapes; resources never enter `Value`; errors are
  structured graph data on error pins, and pure failures short-circuit as
  data until a consuming exec node routes them. Nothing callable or
  resource-like crosses persistent message boundaries; `op` and args are
  canonical data.
- **Polyglot core / language workers:** floor semantics are language-neutral
  `intrinsic` IDs bound in the host provider; Python and Rust share the same
  contract/wire rules, with Python and Rust persistent ABI parity.
- **No vendor lock-in:** all metadata remains readable JSON (`.saber`,
  `schema/*.json`, conformance vectors); no proprietary binary formats.
- **Native self-representation:**
  - Floor primitives are declared as `.saber` `kind: "primitive"` nodes with
    portable contracts and a listable built-in catalog (`saber builtins`),
    rather than hardcoded script nodes.
  - Failures are graph data/control flow (typed `Error` pins), matching the
    self-representation rule that ordinary errors not be host-only exceptions.
  - `Inbox` is an explicit leading capability parameter and message payloads
    are portable canonical values; session state lives only for the live
    activation and never becomes hidden persistent node state.
  - Compile diagnostics (`generic-*`, `ownership-*`, `catalog-version`, …) are
    structured values in the compiler/model outputs, ready to be orchestration
    inputs later.
- **Performance-aware:** floor primitives run in-process with logical
  boundaries (no byte serialization), pure evaluation is memoized per scope,
  and monomorphization removes generic dispatch from worker boundaries.

### Gaps / risks to watch

- **Compiler and IDE validation are two implementations.** The IDE has a
  lightweight mirror of schema v1/type/intrinsic validation. It is intentionally
  out-of-process, but semantic drift is a real risk (INV-15).
- **Host orchestration remains the bootstrap seed.** The CLI and compiler
  pipeline are still Rust orchestration rather than a self-representation
  graph; new features (persistent session manager, parking loop) add host-side
  kernel/transport mechanics. These are execution mechanics, which the self
  representation rule permits in the kernel, but the orchestration layer has
  not moved into Saber graphs yet.
- **Visual-first surface is incomplete.** New catalog metadata and intrinsics
  have no visual editors/pickers yet (INV-16). `op` is a pin-name convention
  rather than a visually marked pin kind; a self-representation graph would
  benefit from an explicit operation-ID pin marker or catalog field.
- **Runtime kernel still owns several resources** (queues, signals, callables,
  jobs, variables) that the Language Design notes suggest questioning as
  library resources over a generic resource model (INV-28).
- **Error model consolidation** is only partially complete at the CLI/report
  edge (INV-02, INV-03, INV-19, INV-20); the runtime itself is structured.
- **Effects/capabilities** are metadata + purity enforcement only; no capability
  tokens or sandboxing yet, as frozen. The persistent ABI's `set_wakeup`
  callback executes on a worker I/O thread — documented and contained inside
  leaf worker code (allowed "library logic is still leaf code"), not hidden
  graph state.
