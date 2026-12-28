# Type System

> **Status:** Proposed charter / design exploration (see [Frozen Semantics](Frozen%20Semantics.md) for locked decisions).
> **Related:** [Low-Level Language Design Notes](README.md) · [Frozen Semantics](Frozen%20Semantics.md) · [Value Model and Ownership](Value%20Model%20and%20Ownership.md) · [Borrowed Ideas and Prior Art](Borrowed%20Ideas%20and%20Prior%20Art.md) · [Open Questions and Decisions](Open%20Questions%20and%20Decisions.md)
>
> [Frozen Semantics](Frozen%20Semantics.md) is authoritative where this charter differs: `Value` replaces the retired `any` as the explicit dynamic type, the canonical floor algebra is fixed in 1.2, catalog schema v1 implements per-catalog nominal declarations and metadata in 1.4, and failure/ownership/effects rules follow 1.3/1.4. Items below not recorded there remain proposals or deferred work.

## Why this is the priority

The type system is the most important independent piece to decide: it is needed **even if Saber stays an orchestrator with external workers**, and it becomes the foundation if Saber grows into a standalone compiled visual language. It determines:

- what can cross a pin/wire and what needs a contract at a foreign boundary,
- what the IDE can check before running,
- whether values/resources can be shared across fork/join and stored in variables,
- what optimizations are sound (purity, in-place reuse, fusion),
- whether the compiler itself can be expressed with portable typed stage contracts.

## Current baseline

Today's type system is the closed canonical grammar from `schema/type-system.json`:

```text
bool | int | float | string | bytes | Value
list<T>
map<string, T>
resource handles: queue | callable | job
prelude nominal types: Value | Result<T> | Error
per-catalog nominal types: record | enum | alias
```

It is structural, language-neutral, and carried by catalogs, pins, `.vars`, `.signals`, worker contracts, and the dynamic protobuf codec. Catalog schema v1 adds per-catalog nominal record/enum/alias declarations with structural wire mapping, `Value` (replacing the retired `any`) as the only dynamic type, and metadata for generics/value classes/effects; generic monomorphization and the ownership verifier are implemented, while effect enforcement/capabilities remain phased work below.

## Proposed layers

The design should separate **runtime/wire types** (canonical, closed, portable) from **language types** (expressive, statically checked, lowered to canonical representations at boundaries).

### 1. Canonical / runtime types

Keep the existing closed value algebra as the lowest common denominator:

- primitives `bool`, `int`, `float`, `string`, `bytes`, `Value` (`any` is retired),
- parametric `list<T>`, `map<string, T>`,
- prelude nominal `Value`, `Result<T>`, and `Error`,
- resource handle kinds (opaque, never serialized),
- structured failure values (control values, not inhabitants of `Value`).

This is what every worker boundary, trace, and `Value` can carry. Its arithmetic/equality/representation rules are frozen in [Frozen Semantics](Frozen%20Semantics.md) 1.2 (with rationale in [Value Model and Ownership](Value%20Model%20and%20Ownership.md)).

### 2. Nominal language types above canonical

Add declared, nominal types compiled onto canonical value shapes:

- **Records/product types** — named fields, nominal declarations for diagnostics/contracts (structural mapping underneath).
- **Enums/sum types** — variants with typed payloads; exhaustive matching; natural basis for `Option<T>`, `Result<T,E>`, AST/stage data, diagnostics.
- **Type aliases/abstract types** — libraries may hide representation while exposing an interface; abstract types enforce invariants (e.g. a validated `Identifier`).
- **No null by default** — optionality is explicit via `Option`/enums (`Option<T>` is a library type, not prelude); `Value` is the only explicit boundary/dynamic type, never a normal language type.

Wire mapping must be defined (e.g. record layout, enum tag representation) so foreign workers can share contracts without knowing the language type's name.

### 3. Generics and parametric graphs

- Parametric nodes and graph nodes with type parameters, statically **monomorphized** (like Rust) for the compiled path.
- Generic containers and algorithms are authored once; canonical erasure/type-erased representation appears only at foreign/dynamic boundaries.
- Generic graph nodes can be reused for compiler-style code over `Scene`, `Graph`, `Catalog`, etc.
- Keep inference local/predictable; avoid higher-kinded types and GADTs initially.

### 4. Interfaces, traits, and abstract nodes

- **Interfaces/contracts** describe required ports/types/effects without prescribing an implementation. A catalog node or graph node satisfies an interface structurally/declaratively; generic graphs can be parameterized over interfaces (ML signature/functor analogue).
- **Abstract nodes** (the recent catalog feature with `abstract: true`, output `mock` values, and non-fatal errors) are an early placeholder/interface seed. Formalizing them as contracts/interfaces could make mocks/test doubles a first-class typed mechanism.
- Dispatch is **static** by default via monomorphization. Explicit dynamic dispatch uses the `callable` resource (type-erased function/handle) only where needed.
- Trait coherence complexity should be avoided initially; interfaces are declared contracts, not an open-ended global typeclass solver.

### 5. Value classes, linearity, and resource ownership on pins

Pins carry a value class in addition to a type (see [Value Model and Ownership](Value%20Model%20and%20Ownership.md)):

- copyable/value,
- immutable/shareable,
- shared resource,
- affine resource (drop allowed, with cleanup),
- linear resource/capability (must consume exactly once).

The binder checks fan-out, fork isolation, join transfer, loop-carried consistency, and return/failure/cancel cleanup. This generalizes `job`/`queue`/`callable` rules and enables future general resource/class models.

### 6. Effects and capabilities

Attach effect/capability information to node contracts and graph interfaces:

- **Purity:** pure data nodes (no exec pins) are guaranteed side-effect free and safe for on-demand evaluation, memoization, constant folding, fusion, and optional parallel evaluation.
- **Effect labels/rows:** e.g. `fs.read`, `fs.write`, `net`, `time`, `random`, `trace`, `spawn`, `filesystem`; generic nodes can be effect-polymorphic (row polymorphism borrowed from Koka/Elm-style records).
- **Capabilities as explicit tokens/inputs:** no ambient filesystem/network/clock access. This expresses [Self Representation](../Self%20Representation.md)'s "no hidden host superpowers" in types, supports sandboxing/WASM capability imports, and tells the optimizer what may be moved/fused/cached.

### 7. Typestate / session protocols for resources

Lightweight behavioral types for resource handles, especially built-ins:

- e.g. a job is `pending → awaited | cancelled`; queues have open/full/closed states; a stream follows `open → read* → close`.
- Static checks rule out double-await, use-after-close, enqueue-after-close, and invalid ordering where feasible.
- Full multiparty session types are deferred; start with linear handles + typestate state parameters/protocol descriptions on resource contracts.

### 8. Gradual boundary contracts with blame

Saber is inherently polyglot, so the static/dynamic boundary must be explicit and principled (borrowing gradual typing and Racket-style contracts):

- Catalog/interface declarations are the typed side; foreign worker internals may be dynamically typed.
- Crossing into `Value` / out of `Value` is a **checked cast/contract**, with structured failure and **blame** naming the violating node/side.
- Boundary contracts are validated at compile/preflight where possible and at runtime where necessary; they are not ad hoc type checks.
- This allows incremental typing per node/language rather than forcing all-or-nothing.

### 9. Modules, signatures, and packages

Borrowed from ML modules and Rust crates, scaled for graphs:

- namespaced node/catalog/graph libraries,
- interface signatures with abstract types (information hiding and capability confinement),
- graph functors/parameterized packages over interfaces,
- versioning/compatibility for shared node libraries and contracts (WIT-like discipline for polyglot interfaces).

### 10. Refinements (later, targeted)

Use refinement/contract-style properties where they pay off, not as a dependent core:

- `NonEmptyList<T>`, `IntInRange(lo, hi)`, valid identifier/type names, schema-validated values, open/resource state invariants.
- Static where provable, runtime contract otherwise. Useful for compiler stages and base-node boundaries.

## Type checking strategy

- **Explicit at boundaries, inferred locally.** Catalog pins, node contracts, graph interface ports, and variable declarations carry explicit types. Inside a graph, propagate types along wires with **bidirectional** checking; local helper expressions may infer.
- **Graph-wide dataflow checking.** Type, linearity, region, and effect constraints are solved over the bound graph (a CFG + region tree + dataflow edges), with fixed points for cycles. Diagnostics attach to specific wires, pins, nodes, and regions for IDE/canvas display.
- **Exhaustiveness and totality checks** for enum matching/branching.
- **Row polymorphism** for open records and effect sets where needed; avoid global Hindley–Milner-style inference errors and complexity.
- **Deterministic diagnostic ordering** and stable error codes, matching the existing CLI/JSON contract expectations.

## Phased adoption / complexity budget

**Phase 0 — Canonical spec + boundary contracts (frozen and partly implemented):**
canonical value/arithmetic algebra; nominal record/enum/alias types in catalogs and pins with structural wire mapping; `Value` checked casts/contracts at dynamic/foreign boundaries with blame; clearer resource handle rules. Catalog schema v1 and `saber-wire` semantics cover the schema/wire/cast foundation; runtime structured `Error` routing, pure failure propagation, and generic monomorphization are implemented; deeper effect/ownership enforcement is additive.

**Phase 1 — Static graph types:**
generics/monomorphization for nodes/graphs; interfaces/abstract node contracts; exhaustive matching; schema/JSON mapping; IDE diagnostics.

**Phase 2 — Ownership/effects:**
value classes on pins; linear/affine resource checking across fan-out/fork/join/loops/cancel; purity/effect annotations and capability tokens; sound pure-node optimization.

**Phase 3 — Advanced/later:**
typestate/session protocols for resources; modules/functors/packages; row-polymorphic effects if not already; targeted refinements; general object/class/resource model.

**Defer:** full dependent types, higher-kinded types, GADTs, full multiparty session types, algebraic effect handlers, global typeclass coherence, full Rust-style lifetime annotations on wires. Borrow the ideas that shape representation and safety; add heavy machinery only for concrete needs.
