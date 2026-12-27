# Open Questions and Decisions

> **Status:** Working checklist (all items open unless marked).
> **Related:** [Low-Level Language Design Notes](README.md) · [Value Model and Ownership](Value%20Model%20and%20Ownership.md) · [Type System](Type%20System.md) · [Compiler Architecture](Compiler%20Architecture.md)

## Canonical value algebra

- [ ] Exact integer semantics: width/range, overflow (checked error vs wrapping vs saturating), division/modulo by zero, shifts, mixed int/float conversions.
- [ ] Exact float semantics: IEEE behavior, rounding, NaN/Infinities (currently non-finite rejected as canonical — does every operation fail? how is error reported?).
- [ ] Equality/ordering: deep equality, `int` vs `float` distinction, `bool` vs int, map ordering, record/enum equality, resource handle equality.
- [ ] String/bytes semantics: UTF-8 invariant, indexing/length units (bytes vs Unicode scalars/graphemes), slicing, encoding/decoding.
- [ ] Container semantics: immutability vs mutable updates, COW/alias observability, duplicate map keys, map iteration order, representation/performance guarantees.
- [ ] `any` semantics: inhabitant set, allowed operations, checked casts, whether resource handles are forbidden inside `any`, JSON mapping.
- [ ] Failure model: which primitives fail, error pin vs `Result<T,E>` value vs both, error payload structure, propagation and catchability.
- [ ] Resource semantics: identity, ownership transfer, close/drop/cancel, sharing across fork/listeners, deterministic ordering.
- [ ] Determinism contract: stable map/diagnostic/trace ordering vs intentionally nondeterministic parallel scheduling.

## Kernel vs floor vs library

- [ ] Final classification of each current built-in as kernel mechanics / floor primitive / library resource (see table in [Kernel and Floor](Kernel%20and%20Floor.md)).
- [ ] Exact primitive op list and typed signatures for the floor, including failure behavior.
- [ ] Whether `var`/`var_set`, queues, signals, callables, jobs become generic resource/method nodes rather than interpreter node kinds.
- [ ] General object/class/resource model: identity, methods-as-nodes, attributes, serialization boundaries, scope.
- [ ] Floor versioning and compatibility rules; rule for adding primitives without floor creep.
- [ ] How pure data nodes without exec pins are triggered/evaluated and whether all floor ops are pure except explicit capability nodes.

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

- [ ] Nominal record/enum declaration and representation syntax in `.saber`/graph interfaces; canonical wire layout mapping rules.
- [ ] Type definitions location: per-catalog, per-graph, or shared library; namespacing/visibility.
- [ ] Generics: declaration syntax, monomorphization vs type erasure at boundaries, inference rules, recursion/parametric graph support.
- [ ] Interfaces/traits: satisfaction checking (nominal vs structural), generic constraints, associated types (later?), dynamic dispatch boundary.
- [ ] Abstract nodes: evolve into interfaces/contracts? semantics of mocks/output mocks, error demotion, when they are allowed in production vs tests.
- [ ] Type inference scope and bidirectionality; how pin/wire type propagation appears in IDE and diagnostics.
- [ ] Row polymorphism for open records/effects: syntax/semantics or fixed records first?
- [ ] Modules/signatures/functors/packages design; abstract types and info hiding.
- [ ] Typestate/session protocol representation for resources; how states appear on pins/interfaces.
- [ ] Refinement types: syntax, static vs runtime checks, integration with contracts.
- [ ] Error/optional idioms: `Option`/`Result` built into prelude vs library; exhaustive `branch`/match integration.

## Effects, capabilities, and contracts

- [ ] Effect vocabulary and granularity (`fs`, `net`, `time`, `random`, `trace`, `spawn`, ...); effect rows vs simple labels.
- [ ] Purity contract for nodes: inferred from lack of exec pins, explicitly declared, or both.
- [ ] Capability token model: how capabilities enter a graph, pass through graph nodes, interact with serialization/fork, and sandbox workers.
- [ ] Static vs runtime effect enforcement for foreign workers.
- [ ] Gradual boundary contract rules: representation of `any`, checked casts, blame reporting, catalog schema versioning.
- [ ] Interaction of effects with optimization: what may be cached/fused/reordered/parallelized/constant-folded.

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

1. [ ] Write the canonical value/arithmetic/failure algebra spec.
2. [ ] Introduce nominal record/enum types above canonical types, with wire mapping and IDE/binder checks.
3. [ ] Formalize static↔dynamic boundary contracts with blame for `any`/foreign workers.
4. [ ] Upgrade linear/affine resource handle rules (fan-out/fork/loop/cancel) in binder and runtime.
5. [ ] Add purity/effect/capability annotations to node contracts (starting minimal) and use them for checking/optimization.
6. [ ] Evaluate turning `var`/queue/signal/callable built-ins into a generic resource/method model.
7. [ ] Refactor compiler stages toward query-based incremental compilation and content-addressed caches (Salsa/Unison-style), benefiting IDE diagnostics now.
8. [ ] Start the typed graph IR + verifier design; keep the interpreter as semantic oracle.
