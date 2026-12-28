# Open Questions and Decisions

> **Status:** Working checklist; resolved items point to [Frozen Semantics](Frozen%20Semantics.md) and remain open only where noted.
> **Related:** [Low-Level Language Design Notes](README.md) · [Frozen Semantics](Frozen%20Semantics.md) · [Value Model and Ownership](Value%20Model%20and%20Ownership.md) · [Type System](Type%20System.md) · [Compiler Architecture](Compiler%20Architecture.md)

## Canonical value algebra

- [x] Exact integer semantics: resolved in Frozen Semantics 1.2 (signed 64-bit, checked arithmetic with structured failures, no wrapping/saturating/shifts in the initial floor).
- [x] Exact float semantics: resolved in Frozen Semantics 1.2 (IEEE-754 double, finite values only, non-finite results are structured failures).
- [x] Equality/ordering: resolved in Frozen Semantics 1.2/1.4 (strict deep equality, no int/float mixing, ordering for `int`/`float`/`string`/`bytes`, map key order; nominal equality same-type only).
- [x] String/bytes semantics: resolved in Frozen Semantics 1.2 (UTF-8 scalar indexing for `string`, byte indexing for `bytes`, half-open strict slicing, conversion rules).
- [x] Container semantics: resolved in Frozen Semantics 1.2 (immutable values with observable COW behavior, stable lexicographic map keys, deep order-independent map equality).
- [x] `Value` semantics (`any` retired): resolved in Frozen Semantics 1.2/1.4 (prelude enum `Null`/`Bool`/`Int`/`Float`/`String`/`Bytes`/`List`/`Map`; `value.of`/`value.tag`/`value.as<T>`; resource handles and structured errors excluded; structural wire encoding).
- [x] Failure model: frozen in Frozen Semantics 1.2/1.3 (partial floor ops return structured failures in `Result<T>`, pure failure short-circuit routing, error pins carry structured `Error`, catchable vs run-level). Runtime structured `Error` routing and error-pin payloads are implemented.
- [ ] Resource semantics: identity, ownership transfer, close/drop/cancel, sharing across fork/listeners, deterministic ordering.
- [x] Determinism contract: resolved in Frozen Semantics 1.5 (stable ordering for sequential/trace/map keys; parallel scheduling, variable-conflict winner, and timing unpromised).

## Kernel vs floor vs library

- [ ] Final classification of each current built-in as kernel mechanics / floor primitive / library resource (see table in [Kernel and Floor](Kernel%20and%20Floor.md)).
- [x] Exact primitive op list and typed signatures for the floor, including failure behavior: Frozen Semantics 1.2 table and `schema/intrinsics.json` (40 intrinsics, exposed by `saber builtins`); in-process floor primitive execution is implemented (`saber-runtime/src/primitive.rs`).
- [ ] Whether `var`/`var_set`, queues, signals, callables, jobs become generic resource/method nodes rather than interpreter node kinds.
- [ ] General object/class/resource model: identity, methods-as-nodes, attributes, serialization boundaries, scope.
- [x] Floor versioning and compatibility rules: Frozen Semantics 1.1/1.2 (stable intrinsic IDs, additive capabilities with versioning, schema and semantics versions independent).
- [x] Purity of floor ops: Frozen Semantics 1.3/1.4 (`exec 0/0` is pure and side-effect free; exec nodes are effectful/opaque until the effect vocabulary is enforced).

## Ownership, linearity, and regions

- [ ] Final value classes and which canonical types/resources belong to each.
- [ ] Fan-out rules for immutable/refcounted values vs resources; syntax/contract for explicit split/clone/borrow of affine/linear handles.
- [ ] Fork capture and branch isolation rules for each value class; listener activation sharing rules.
- [ ] Join transfer/merge rules for linear/affine values; behavior on branch cancellation/failure.
- [ ] Loop/back-edge and graph-variable fixed-point ownership/consumption rules.
- [ ] Return/failure/cancel semantics for linear resources: static "must consume on all exits" vs runtime cancellation-as-consumption; Drop behavior.
- [ ] Whether unique/uniqueness types are exposed to users or only internal compiler optimization.
- [ ] Static rejection vs runtime warning/error for graph variable conflicts under parallel branches.

## Type system

- [x] Nominal record/enum/alias declaration syntax and wire layout: frozen in Frozen Semantics 1.4 and implemented in `.saber` catalog schema v1 (structural record/enum/alias mapping).
- [x] Type definitions location: per-catalog top-level `types` in Frozen Semantics 1.4; cross-catalog namespacing/shared libraries remain additive.
- [x] Generics policy: Frozen Semantics 1.4 (static monomorphization; `typeParams` metadata declared in catalog schema v1); compiler monomorphization and inference are implemented (`saber-compiler/src/bind/generics.rs`), with deeper generic script providers and cross-catalog nominal libraries left additive.
- [ ] Interfaces/traits: satisfaction checking (nominal vs structural), generic constraints, associated types (later?), dynamic dispatch boundary. Formal interfaces are reserved as an extension and rejected as top-level `interfaces` in schema v1; the `abstract: true` modifier is frozen as a contract-only node modifier.
- [ ] Abstract nodes: evolve into interfaces/contracts? semantics of mocks/output mocks, error demotion, when they are allowed in production vs tests.
- [ ] Type inference scope and bidirectionality; how pin/wire type propagation appears in IDE and diagnostics.
- [ ] Row polymorphism for open records/effects: syntax/semantics or fixed records first?
- [ ] Modules/signatures/functors/packages design; abstract types and info hiding.
- [ ] Typestate/session protocol representation for resources; how states appear on pins/interfaces.
- [ ] Refinement types: syntax, static vs runtime checks, integration with contracts.
- [x] Error/optional idioms: Frozen Semantics 1.4 fixes `Value`/`Result<T>`/`Error` as prelude and `Option<T>` as library; exhaustive match integration remains follow-up work.

## Effects, capabilities, and contracts

- [x] Effect vocabulary: Frozen Semantics 1.4 initially uses open dot-namespaced labels (e.g. `fs.read`, `net`, `time`); catalog schema v1 validates `effects` metadata; row-polymorphic effects stay deferred.
- [x] Purity contract: Frozen Semantics 1.3/1.4 (`exec 0/0` is pure and must declare no effects; exec nodes default to opaque/effectful-undeclared).
- [ ] Capability token model: how capabilities enter a graph, pass through graph nodes, interact with serialization/fork, and sandbox workers.
- [x] Effect enforcement policy: Frozen Semantics 1.4 phases declaration validation first, with static checking/sandboxing additive later; enforcement is not implemented yet.
- [x] Gradual boundary contract rules: Frozen Semantics 1.1/1.3/1.4 (`Value` replaces `any`, checked casts `value.as<T>`, structured blame, catalog schema v1). Runtime structured `Error`/blame routing and error-pin payloads are implemented.
- [x] Effects/optimization interaction: Frozen Semantics 1.4 optimization freeze (only pure nodes may be evaluated on demand, memoized, constant-folded, fused, or reordered).

## Compiler and execution targets

- [ ] Order of implementation: typed graph IR + verifier first, or interpreter extensions first?
- [ ] Bytecode/IR design: stack vs register/S-expression/SSA, region/token representation, resource ops, verifier.
- [ ] Native/WASM backend choice and timing (Cranelift/LLVM/QBE/emit C/Rust/Wasm); how to avoid semantic drift.
- [ ] Standalone binary shape: embed kernel + floor VM? AOT compile graph + tiny runtime? What is the minimum runtime?
- [ ] Substrate scope: keep kernel hosted Rust first, or extract `Platform`/service trait now; when/whether to pursue `no_std`/WASM.
- [ ] Foreign worker ABI evolution (contract metadata, versioning, capability imports, WIT-like definitions, Windows transport).
- [ ] Incremental query architecture and content-addressed artifact identity; integration with existing IDE/CLI JSON contract.
- [ ] Trace/debug semantics across interpreter and compiled backends (step order, records, warnings).

## Self-representation and ergonomics

- [ ] Which compiler stages first become graphs over the floor, and what portable stage types (`Scene`, `Catalog`, `BoundGraph`, `Diagnostic[]`, `Result`) they need.
- [ ] Bootstrap chain: initial compiler emits IR/source; how a minimal toolchain builds the self-hosted kernel/compiler; fixed-point plan.
- [ ] Visual ergonomics for large graphs: abstraction/library nodes, parameterized graph nodes, namespaces/imports, higher-order callables, graph generation, canonical text/structured views.
- [ ] Keeping compile vs execute separable so the compiler can inspect itself without recursive execution.
- [ ] How diagnostics, ownership/effect violations, and type states are rendered on the canvas.

## Near-term priorities (useful even if Saber stays an orchestrator)

1. [x] Write the canonical value/arithmetic/failure algebra spec (Frozen Semantics 1.2/1.3; runtime structured `Error` routing implemented).
2. [x] Introduce nominal record/enum/alias types above canonical types, with wire mapping (Frozen Semantics 1.4; catalog schema v1 and wire mapping implemented; IDE/binder deep checks continue).
3. [x] Formalize static↔dynamic boundary contracts with blame for `Value`/foreign workers (Frozen Semantics 1.3/1.4; `any` retired; runtime structured `Error` routing implemented).
4. [ ] Upgrade linear/affine resource handle rules (fan-out/fork/loop/cancel) in binder and runtime.
5. [ ] Add purity/effect/capability annotations to node contracts and use them for checking/optimization (purity and `effects` metadata are frozen/validated in schema v1; enforcement and capability tokens remain deferred).
6. [ ] Evaluate turning `var`/queue/signal/callable built-ins into a generic resource/method model.
7. [ ] Refactor compiler stages toward query-based incremental compilation and content-addressed caches (Salsa/Unison-style), benefiting IDE diagnostics now.
8. [ ] Start the typed graph IR + verifier design; keep the interpreter as semantic oracle.
