# Borrowed Ideas and Prior Art

> **Status:** Research map / conceptual notes.
> **Related:** [Low-Level Language Design Notes](README.md) · [Type System](Type%20System.md) · [Compiler Architecture](Compiler%20Architecture.md)

This document records prior art worth borrowing from, why it fits Saber's graph model, and what to avoid. The goal is not to reinvent low-level language design — it is to select proven ideas that fit a 2D explicit-dataflow/structured-concurrency language.

## Type systems

### Rust

**Borrow:** ownership/move semantics, affine values with deterministic `Drop`, algebraic data types, generics monomorphized for static dispatch, traits as contracts, no null/`Option`, checked arithmetic/panics distinction, small `unsafe` core with safe language above, MIR-style dataflow/borrow analysis, layered compiler architecture, strong actionable diagnostics.

**How it fits:** graph wires are moves/shares and there are no cross-node mutable references, so Rust's hardest lifetime/borrow machinery largely disappears; its ownership discipline and ADT/generic design still anchor the language.

**Avoid inheriting:** lifetime annotations on graph wires, panic/unwind as normal control flow, complex trait coherence globally, proc-macro machinery, clone noise where immutable sharing can be default.

### ML / Haskell / OCaml

**Borrow:** algebraic data types + exhaustive matching; bidirectional/local type inference; row polymorphism (records and effects); ML modules/signatures/functors for libraries and parameterized graph packages; abstract types/information hiding; predictable inference.

**How it fits:** records/enums are the missing language types for compiler stages and diagnostics; ML signatures/functors map well to interfaces and generic graphs; row polymorphism fits open records and effect sets.

**Defer:** higher-kinded types, type families, GADTs, global typeclass inference/coherence.

### Linear logic, Linear Haskell, Clean, Granule

**Borrow:** linear/affine/quantitative typing; uniqueness types for in-place updates; graded modalities ("used 0/1/N times", shareable/erased). Graph topology is naturally a string diagram / symmetric monoidal structure: wires carry values, fan-out is copying (comonoid), linear resources cannot use the diagonal, `fork`/regions split/merge ownership. Borrow the categorical framing for the specification.

**How it fits:** exactly the resource/capability/ownership layer (`job` linear; streams affine; immutable values copyable; unique values optimizable in place).

### Pony, Verona, Erlang, Trio/Kotlin structured concurrency, Rust Send/Sync

**Borrow:** reference capabilities (`iso`/`val`/`ref`/`box`/`tag`) as deny/guarantee capabilities across concurrent branches; Verona regions matching activation/fork/join regions; Erlang immutability + process isolation + supervision/let-it-crash; structured concurrency (nurseries) validating fork/join/sequence/cancellation; Rust `Send`/`Sync` split generalized to transferability/shareability traits on values/resources.

**How it fits:** fork branches, listener activations, shared queues, unfrozen callables, and worker boundaries are all sharing/isolation questions; type-level capabilities make them statically checkable and data-race-free.

### Koka, Eff, Frank, F*, object-capability model, WASI

**Borrow:** effect rows/effect polymorphism on node/graph contracts; algebraic effects & handlers as conceptual model for suspendable operations (waits/events); capabilities as explicit unforgeable tokens with no ambient authority; sandboxing via imported capabilities.

**How it fits:** purity/effect annotations enable sound optimization and self-representation's "no hidden host superpowers"; external event sources/timers/sockets later become capability providers into the scheduler loop.

### Session types / typestate (Honda & Yoshida; Plaid; Obsidian; Rust typestate)

**Borrow:** behavioral protocols for resource handles; typestate state machines; linear/affine session channels; multiparty session types (later) for shared queues/signals.

**How it fits:** queues, jobs, streams, signals have lifecycle states; lightweight typestate rules out double-await/use-after-close/ordering mistakes and can be displayed on pins.

### Gradual typing & contracts (Siek & Taha; Racket/Findler–Felleisen; TypeScript; Typed Racket)

**Borrow:** explicit static↔untyped boundary; runtime contracts; blame attribution; incremental typing per module/worker.

**How it fits:** foreign workers are dynamic boundaries. Catalog contracts + checked casts from `Value` (which replaces the retired `any`) + blame give soundness/attribution without requiring every language to be statically typed.

### Refinement / dependent types (Liquid Haskell, Dafny, F*, Idris, Agda)

**Borrow:** refinement contracts for `NonEmptyList`, ranges, valid identifiers, schema validity; static where provable, runtime otherwise.

**Defer:** full dependent-type core, theorem-proving ergonomics. Use targeted refinements at library/stage boundaries.

### Cross-language interface typing: WIT / WebAssembly Component Model / Protobuf

**Borrow:** language-neutral interface definitions, canonical ABI mapping, explicit resource handle ownership/borrow rules, interface versioning/capability imports; keep current dynamic protobuf payload layout as the wire contract.

**How it fits:** Saber already has structural schema + protobuf; WIT's discipline informs resource-aware contracts and cross-language evolution.

## Semantic / resource / runtime models

### Synchronous dataflow (Lustre, Signal, SCADE, Ptolemy)

**Borrow:** static causality/cycle analysis, clock/instant discipline, deterministic dataflow typing. Saber's pure-node on-demand evaluation and explicit effect tokens are adjacent; borrow cycle/memoization analysis techniques.

### Perceus / Koka reference counting with reuse; Cyclone / MLKit region memory

**Borrow:** static uniqueness/reuse optimization turning immutable functional updates into in-place operations; region-based allocation/lifetime planning for activation/region-scoped values in compiled graph-only code.

**How it fits:** keeps immutable canonical values practical at runtime without exposing mutation or requiring a tracing GC.

## Compiler engineering

### Rust MIR / dataflow analysis

**Borrow:** CFG/dataflow framework for initialization/move/linearity/borrow checks, region-aware analysis, diagnostics tied to spans (here: graph elements/wires).

### MLIR-style layered IR and verifiers

**Borrow:** progressive lowering through typed dialects, each with its own verifier; allows graph/binding IR → control/region IR → ownership/effect-checked IR → canonical-value IR → bytecode/native without one monolith. Well suited to graph dialects and self-hosted compiler stages.

### LLVM / Cranelift / QBE / Wasm validation & spec tests

**Borrow:** codegen backends (don't write a native backend early); validated typed bytecode/Wasm as a trustable execution target; Wasm-style conformance/spec test suites for floor ops and backends.

### Content-addressed code (Unison) + incremental query compilers (Salsa/rust-analyzer, Adapton)

**Borrow:** content-addressed definitions/artifacts for deterministic cache invalidation/hot reload (extending current per-node content hashes); query-based incremental recomputation so scene/catalog edits re-run only affected extraction/binding/type-check/preflight stages. High-value for the current IDE/compiler even before standalone execution.

### Diagnostics UX (Elm, Rust)

**Borrow:** structured error codes, actionable messages, suggestions, exhaustive-match hints, typed holes for incomplete graphs; attach diagnostics to graph elements/wires/regions in the IDE.

## Verification and testing

- **TLA+ / Alloy** — model scheduler/region/wait/failure rules, deadlock and cancellation invariants.
- **Miri / Kani** — verify the Rust kernel/floor implementation for undefined behavior and targeted properties.
- **QuickCheck/proptest + differential fuzzing** — canonical value algebra, codec round-trips/malformed inputs, interpreter vs compiled backend conformance.
- **Model-based/state-machine testing** — scheduler/queues/signals/waiters over randomized stepped executions.
- **Wasm-spec-style conformance vectors** — freeze behavior of floor primitives and compare all backends/language workers.

## Priority map

| Priority | Idea | Where |
|---|---|---|
| Now (even as orchestrator) | Nominal records/enums + boundary contracts/blame | Compiler/catalog/binder/IDE |
| Now | Linear/affine handle rules across fan-out/fork/loops | Binder/runtime |
| Now | Effect/purity annotations on contracts | Catalog/binder/optimizer |
| Now | Incremental query compiler + content-addressed caches | Compiler/IDE |
| Next | Generics/monomorphization, interfaces/abstract nodes | Compiler/type checker |
| Next | Typed graph IR + verifier (MIR/MLIR style) | Compiler architecture |
| Next | Bytecode VM/compiled path, Perceus/unique reuse | Runtime/compiler |
| Later | Typestate/session protocols, modules/functors/packages | Resource/type system |
| Later | Row-polymorphic effects, targeted refinements | Type system |
| Later | WASM/`no_std` substrate, full self-hosting | Kernel/bootstrap |
| Defer | Dependent core, HKT/GADTs, full multiparty session types | — |
