# Implementation Inventory

> **Date:** 2026-12-28
> **Scope:** cleanup passes after the [Frozen Semantics Implementation Sprint](Frozen%20Semantics%20Implementation%20Sprint.md) and [IDE Parity Plan](IDE%20Parity%20Plan.md)
> **Repos:** `saber-foundry`, `saber-ide`, `saber-schema`

This is an honest inventory of pragmatic shortcuts, duplicated or provisional
mechanisms, and module-placement decisions made during the sprint. It is not a
list of bugs: everything here passes the current test suite. Items are ordered
roughly by how likely they are to need attention as the system grows.

## Cleanup pass summary

### Cleanup pass 1 (post-sprint)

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

### Cleanup pass 2 (post-IDE-parity, 2026-12-28)

- **Formatting / clippy:** `cargo fmt --all -- --check` and clippy are clean in
  `saber-foundry`, and in `saber-ide` (`saber-core`, `saber-app`, `saber-host`).
- **Dead code removed (`saber-foundry`):** unused sprint helpers
  `PinSpec::with_default`, `NodeSpec::is_script`, `NominalRegistry::{with_prelude,
  register, record, lookup, decl, arity}`, `IntrinsicSpec::type_param_names`,
  `CanonicalValue::value_tag`, `TypeContext::with_nominal`,
  `IntrinsicsIndex::embedded_json`, `TypeSystem::embedded_json`,
  `ErrorCategory::to_semantic`,
  `StructuredError::{with_optional_blame, with_stack, with_optional_stack}`,
  `SessionFrame::{reply_ok, complete_error}`, and
  `ExecutionError::with_structured`; removed a no-op binding in
  `NominalRegistry::declare` and redundant
  `spec.is_primitive() || spec.kind == NodeKind::Primitive` checks; the
  persistent request path now uses `WorkerRequest::with_invocation`.
- **Persistent contract guard:** `parse_invocation` now rejects persistent
  invocation for primitive nodes with the same “only for script nodes”
  diagnostic as graph nodes; previously a dead nonzero-exec branch allowed it
  through to primitive contract checks.
- **IDE shared core helpers:** removed the duplicate `PinTypeParser` in
  `scaffold.rs` (≈230 lines) and extended the schema-driven parser in
  `catalog/nominal.rs` with an opaque-nominal mode for context-free stubs;
  extracted one duplicate-key JSON parser (`json.rs`) used by catalog and
  intrinsic-catalog parsing; moved pure contract/pin/intrinsic formatting out of
  `saber-app` into `saber-core` (`format.rs`,
  `IntrinsicEntry::{signature,hint}`); moved test/report detail formatting into
  `saber-core::report` (removing a `too_many_arguments` allow); moved value-class
  cycling to `catalog::metadata`; shared type-name validation, the list splitter,
  and report-field parsing between `diagnostics.rs` and `report.rs`; bundled
  primitive-contract validation arguments into `PrimitiveContractCheck`
  (removing two clippy allows); dropped unused `IntrinsicsDoc` version fields;
  collapsed repeated contract type-param normalization; removed unused IDE
  schema accessors and the test-only `CatalogState::validate_pin_value_class`
  method (moved into app tests).
- **Docs refreshed:** `AGENTS.md` (both repos), `README.md`, `TODO.md`,
  `Rust Port.md`, `Self Representation.md` snapshot, `Open Questions and
  Decisions.md`, `Type System.md`, `Manual IDE Verification.md`, and
  `Frozen Semantics Implementation Sprint.md` now match the implemented state.
- **Remaining inventory:** new entries INV-32…INV-39 record cross-module
  duplication and placement candidates found during this pass (alias expansion,
  type-param traversal, depth limits, catalog coercion, JSON conversion, prelude
  constants, IDE validation/formatting/UI surfaces, persistent ABI guards).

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
| Built-in intrinsic catalog | `schema/intrinsics.json` → `saber-schema::IntrinsicsIndex` | Compiler/IDE/runtime all read the embedded schema; IDE validation mirror is `saber-core/src/schema.rs` |
| `.saber` parsing, nominal types, primitive contract checks | `saber-compiler/src/catalog/{mod,builtin,parse/*}.rs` | Split by responsibility; `mod.rs` still holds `NominalRegistry`-adjacent declaration summaries and catalog JSON coercion (INV-35) |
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
| IDE schema/contract mirror | `saber-ide/gpui/crates/saber-core/src/{schema.rs,catalog/*}.rs` | Lightweight reimplementation for IDE validation/preservation; compiler remains authoritative (INV-15) |
| IDE shared formatting/JSON helpers | `saber-ide/gpui/crates/saber-core/src/{format.rs,json.rs,intrinsics.rs,report.rs}` | Pure display formatting, duplicate-key-checked JSON parse, report models/detail formatting; keep UI modules free of these helpers |
| IDE pin type parsing / scaffolding | `saber-ide/gpui/crates/saber-core/src/{catalog/nominal.rs,scaffold.rs}` | One schema-driven type parser (strict catalog mode + opaque mode for stubs); `scaffold.rs` wraps errors for stub validation |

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
| INV-16 | IDE UI coverage (resolved except listed gaps) | Node contract/new-node modals edit invocation/effects/typeParams/typeConstraints/pin valueClass/read-only `Error` pins; catalog editor has inline metadata and a structured `types` editor; `+ Add primitive` picker consumes `saber builtins --json`; inspector shows contract metadata, pin value classes, and catalog types; diagnostics and Node Tests render structured fields | Implemented in `saber-ide` main (`0dfa084`, `6cdf862`, `1f387d0`); GUI behavior was not visually driven in this environment | Remaining additive: full type-ahead picker for nominal/generic pin types, graph/abstract-script Node Tests, structured check output modal, Run report viewer (Run stays terminal-only), GUI verification per [Manual IDE Verification](Manual%20IDE%20Verification.md) |
| INV-17 | IDE built-in list | Primitive creation/picking now consumes `saber builtins --json`; `saber-core` still keeps a hardcoded 19-node builtin-name list for project builtins, separate from the 40 embedded intrinsic specs used for primitive validation | The list serves canvas/project semantics (built-in node names), while intrinsics are floor catalog entries; `catalog_editor` also treats builtin names as reserved keys when generating local primitive keys | Derive or reconcile the builtin list from the intrinsic catalog/schema where concepts overlap |
| INV-18 | IDE default/mock coercion | Nominal/generic/prelude pin defaults and mocks are preserved but not structurally coerced in `saber-core`; script scaffolding pin validation is now contextual (nominal/generic/prelude accepted) | Compiler is authoritative for catalog validation; IDE avoids false rejection while editing | Share coercion rules or defer diagnostics to compiler check output |
| INV-19 | CLI report versioning | `CLI_REPORT_VERSION` const exists but no JSON document emits a report version; `run --json` got additive fields without a version marker | Existing IDE contract preserved; additive fields are backward compatible | Emit `reportVersion` when the IDE consumer is updated to match, with a versioned report policy |
| INV-20 | `check`/`test`/preflight errors | Compile/load/preflight errors still use legacy flat JSON shapes; only runtime failures in `run --json` include `category`/`code`/`blame`/`details` | Exit codes and diagnostics contracts are unchanged for IDE | Map compile/load/preflight errors onto the structured error categories too, or document their diagnostic shape as separate from runtime `Error` |
| INV-21 | Reserved names | `catalog/parse/mod.rs::is_reserved_type_name` hardcodes `"any"` alongside schema-derived reserved names to prevent redefinition of the retired type; `saber-wire`/Python keep explicit `"any"` rejection hints | Intentional migration guard; tests assert `"any"` is rejected | Move retired type names into schema metadata if more accumulate |
| INV-22 | Catalog module size | `catalog/mod.rs` still holds declaration summary types and catalog-level JSON coercion helpers (~900 lines after the split) | Coherent enough and avoids churn; parser split already removed the worst hotspot | Move coercion helpers and `TypeDeclKind`/`TypeDeclarationSummary` into a nominal/types submodule if it grows |
| INV-23 | Duplicate-key visitor | `DuplicateKeyCheck` in `catalog/parse/mod.rs` has repetitive per-value visitor methods | Small, explicit, easy to audit | Optionally generate with a macro if more JSON value kinds are added |
| INV-24 | Nominal/semantics test placement | Large inline unit-test modules remain in `saber-wire/src/nominal.rs` (≈1800 lines), `semantics.rs` (≈1510 lines), and `saber-compiler/src/bind/generics.rs` (≈1450 lines) | Idiomatic Rust, tests are close to implementation | Split tests into `#[cfg(test)] mod tests;` files if those modules keep growing |
| INV-25 | Targeted clippy allows | A handful of private foundry functions still use `#[allow(clippy::too_many_arguments)]` (recursive coercion context, error-builder args, signals/graph binders); IDE primitive-contract allows were replaced by `PrimitiveContractCheck` this pass | Adding context structs or boxing public result errors would add churn without near-term value | Bundle remaining argument groups into private context structs if these surfaces expand |
| INV-26 | Conformance coverage | Vectors cover single-call pure floor semantics, representative nominal shapes, and all 40 intrinsics; no recursive/generic nominal vectors, persistent-session behaviour vectors, or backend-runner vectors yet | Core 1.2 semantics are exhaustively covered and already caught regressions during the audit | Add recursive/generic nominal cases, wire/session golden vectors, and let future backends run the same vector file |
| INV-27 | Local repo configuration | `saber-schema` main advanced locally with the sprint schema commits; submodule pointers match in compiler and IDE, but nothing was pushed to the remote. Local submodule URL overrides (`../saber-schema`) were needed to initialize checkouts in this environment | Offline sandbox; no remote credentials assumed | Push `saber-schema` main and ensure CI clones the submodule at `7bb613e`; keep all three repos' pointers aligned |
| INV-28 | Runtime builtins vs library | Kernel still implements `branch`/`fork`/`join`/`sequence`/queues/signals/callables/jobs/variables in the interpreter rather than as a generic resource model/library | Pre-existing design direction (see Language Design notes); changing it is a major architectural step | Continue questioning builtins vs library resources over a generic resource model when designing the next layer |
| INV-29 | Graph input defaults | Runtime defaults work on ordinary node bindings, but graph `start` pins have no default support in `bind/start.rs` (`has_default: false`) and the CLI requires every graph input up front | Graph inputs are explicit CLI arguments today; default semantics for node pins were the sprint target | Extend the graph signature/start binding and CLI argument parsing so omitted graph inputs can use declared defaults (and explicit null stays distinct) |
| INV-30 | Compiler helper duplication | `catalog/pins.rs` has structurally duplicated default/mock coercion blocks that differ mainly in diagnostic codes; `catalog/primitive.rs` has two similar pin-formatting helpers (intrinsic vs project pins) with fallback differences; value-class/resource error formatting overlaps in shape with pin checks | Each variant produces the intended diagnostics and is covered by catalog tests; merging them during the split would have risked message drift | Factor a shared coercion/formatting helper with an explicit diagnostic-code parameter, covered by existing tests |
| INV-31 | IDE unused/test-only public surface | Remaining surface without a production consumer: `IntrinsicCatalog::{namespaces, grouped_by_namespace}` (tests-only; picker groups filtered rows directly), `report::{parse_run_report, parse_run_error, RunReportSummary, RunFailure}` (parsed/tested ahead of the deferred run viewer), `report::parse_node_test_suite`, `TestReportSummary::failed_suites`, and `diagnostics::resolve_blame_target` (tests-only). Removed this pass: `IntrinsicsSchema::{contains, all}`, `TypeSystemSchema::{primitives, resources, containers}`. Kept with production consumers: `NodeInvocation::as_str` (agent prompt), `TypeDeclKind::as_str` (catalog types editor). | The retained APIs are small, tested, and map to the documented deferred run viewer / picker grouping work | Wire run summaries into a run surface when the viewer lands, or trim to the used subset; keep visibility aligned with actual consumers |
| INV-32 | Alias expansion duplication | Alias expansion is implemented three times with divergent error behavior: `saber-wire/src/payload/mod.rs::resolve_aliases` (errors on cycles/arity), `saber-runtime/src/invoke.rs::expand_alias` (silently leaves unresolved), and `saber-compiler/src/rust_harness/generator.rs::expand_aliases` (recursive, silently stops); all hardcode prelude stops `Value`/`Result`/`Error` | Each path is covered by its own tests and compiler-bound graphs generally pre-expand aliases; behavior matches current fixtures | Add one registry-aware alias resolver on `NominalRegistry`/`saber-wire` returning structured errors for cycles/arity and call it from payload, runtime contract derivation, and harness generation |
| INV-33 | Type-parameter traversal duplication | Containment traversal over types is copied in `saber-compiler/src/catalog/mod.rs::spec_contains_type_param`, `bind/generics.rs::contains_custom_type_param`, `saber-runtime/src/primitive.rs::contains_type_params`, and `saber-runtime/src/node_tests/runner.rs::type_contains_type_param` | Small recursive predicates; all agree on current canonical type shapes | Expose `TypeSpec::contains_type_param(&[…]` (or `&BTreeSet<String>`) next to `contains_nominal()` in `saber-wire/src/types.rs` and delete local copies |
| INV-34 | Depth-limit split | Core coercion/validation limits are `MAX_CANONICAL_DEPTH = 256` / `MAX_VALIDATION_DEPTH = 256`, while wire payload/proto, `rust_support`, and Python use `128`; direct registry coercion can accept nesting that payload encode/worker coercion reject | Wire audit tests cover payload depth boundaries; registry coercion paths are mostly compiler-internal and conformance vectors stay shallow | Use one shared depth constant (or document the split) and add parity tests for registry coercion vs payload decode/encode at the boundary |
| INV-35 | Catalog JSON coercion duplication | `saber-compiler/src/catalog/mod.rs::{coerce_json_in_catalog*, coerce_json_result}` re-implements record/enum/Result/Error/alias validation with its own depth limit (`128`) and error strings, duplicating `NominalRegistry::coerce_value`/`coerce_spec` in `saber-wire/src/nominal.rs` | Compiler catalog defaults/mocks validation works and is covered by catalog tests; wire registry coercion targets bound runtime values | Add a registry-aware JSON coercion entry point in `saber-wire` and delegate catalog nominal branches to it with unified diagnostics/limits |
| INV-36 | Runtime JSON-to-canonical duplication | `saber-runtime/src/error.rs::json_to_canonical` hand-rolls JSON→`CanonicalValue` and silently falls back out-of-range/unparseable numbers to `0.0` | Error `details` are best-effort diagnostic payloads; tests cover common shapes | Share a `saber-wire` JSON-dynamic conversion that returns structured errors for non-finite/out-of-range numbers; drop the lossy fallback |
| INV-37 | Prelude constants outside schema | `saber-wire/src/{nominal.rs,types.rs}` and `saber-compiler/src/catalog/mod.rs` hardcode `"Value" | "Result" | "Error"` names/arity and `any` rejection hints even though `schema/type-system.json` exposes `preludeTypes`/`dynamicType` (extends INV-21) | Fixed prelude contract is intentionally frozen for schema v1 and covered by tests | Centralize a schema-derived prelude helper in `saber-schema`/`saber-wire` (or move all retired names into schema metadata) before adding/changing prelude types |
| INV-38 | IDE validation/formatting/UI placement candidates | `node_contract.rs`, `scaffold.rs`, and `abstract_node.rs` repeat pin validation blocks; `node_authoring.rs` is a thin re-export facade alongside direct `catalog::*` imports (app mixes both paths); `RESERVED_NODE_NAMES` appears in `scaffold.rs`, `graph_node.rs`, `catalog/node.rs`, and `builtin_nodes()`; `widgets.rs::format_check_result` manually walks check JSON instead of the check parser; `saber-app` catalog files stay flat (`catalog_editor.rs`, `catalog_ui.rs`, `catalog_types.rs`, `catalog_rename.rs`) while core uses `catalog/`; picker renders filtered entries directly rather than the catalog grouping helpers | Pure formatting and the duplicate type parser were consolidated into core in this pass; the remaining duplication is small or tied to UI modal-specific validation feedback | Extract shared pin/contract validation helpers and reserved-name list, route check-modal formatting through structured check parsers, consider `saber-app/src/catalog/` grouping, and pick one canonical import path for authoring helpers |
| INV-39 | Persistent ABI guards / diagnostics | Rust generated harness `Message::reply`/`fail` panic on double reply (`rust_support/session.rs`) while Python raises `RuntimeError`; outer persistent failed-complete frames may carry an empty `error_code` matching the Python worker; `Inbox::clear_wakeup` and `Message::arg_value` remain public ABI helpers with no current callers | Misuse guards are documented/tested; empty outer error codes are fallback path behavior and structured inner failures carry codes; both ABI helpers are intentionally available to node authors | Add protocol tests for double-reply misuse and outer failure codes; document ABI helper visibility or trim if node authors do not need them |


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
- **IDE parity (2026-12-28):** the IDE now preserves and authors schema-v1/v2
  contracts (structured `types` editor, primitive cards/picker, contract
  metadata modals, persistent inbox scaffolds), consumes `saber builtins --json`,
  and renders structured diagnostics/test failures while remaining an
  out-of-process CLI/schema consumer. The cleanup pass moved its parser,
  formatters, report helpers, and value-class vocabulary into shared core
  modules.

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
- **Visual-first surface has remaining gaps.** Catalog metadata, nominal
  `types`, primitive selection, contract fields, and structured diagnostics now
  have visual editors/pickers, but pin types are still free-form text with
  contextual validation (no type-ahead picker), graph-node/abstract-script tests
  are ineligible in the IDE, the check output modal is text-only, and Run stays
  terminal-only (structured run parsing awaits a viewer). `op` remains a
  pin-name convention rather than a visually marked pin kind; a
  self-representation graph would benefit from an explicit operation-ID pin
  marker or catalog field.
- **Runtime kernel still owns several resources** (queues, signals, callables,
  jobs, variables) that the Language Design notes suggest questioning as
  library resources over a generic resource model (INV-28).
- **Error model consolidation** is only partially complete at the CLI/report
  edge (INV-02, INV-03, INV-19, INV-20); the runtime itself is structured and
  the IDE now parses/surfaces structured run, test, and check fields.
- **Effects/capabilities** are metadata + purity enforcement only; no capability
  tokens or sandboxing yet, as frozen. The persistent ABI's `set_wakeup`
  callback executes on a worker I/O thread — documented and contained inside
  leaf worker code (allowed "library logic is still leaf code"), not hidden
  graph state. Its misuse guards and public ABI helpers are noted in INV-39.
- **Cross-module semantic duplication remains** in alias expansion, type-param
  traversal, depth limits, catalog JSON coercion, JSON→canonical conversion, and
  prelude constants (INV-32…INV-37). These are the highest-value next refactors
  because they can drift silently between compiler, wire, runtime, and worker
  mirrors.
