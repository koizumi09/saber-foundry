# Rust-Backed Floor Strategy

> **Status:** Pragmatic implementation strategy / proposed freeze boundary; [Frozen Semantics](Frozen%20Semantics.md) is authoritative for the finalized decisions.
> **Date:** 2026-12-27
> **Related:** [Low-Level Language Design Notes](README.md) · [Frozen Semantics](Frozen%20Semantics.md) · [Kernel and Floor](Kernel%20and%20Floor.md) · [Type System](Type%20System.md) · [Value Model and Ownership](Value%20Model%20and%20Ownership.md) · [Open Questions and Decisions](Open%20Questions%20and%20Decisions.md)
>
> Where this strategy's draft wording conflicts with [Frozen Semantics](Frozen%20Semantics.md), the frozen spec wins: `Value` replaces the retired `any`, catalog schema v1 fixes the document shape, and `kind: "primitive"` entries are validated against the built-in intrinsic catalog.

## Purpose

Freeze the **conceptual identity** of `.saber`, the native primitive floor, and the type/value/contract model now, while implementing them in Rust for the foreseeable future. Rust is treated as the first **provider** of the floor, not as the language identity. The floor primitives are designed so they can later be lowered to a bytecode VM, `no_std`/portable kernel, or native backend without changing project files or program meaning.

An important distinction:

- **Native floor primitives** — trusted built-ins implemented in Rust, conceptually part of the language.
- **User Rust script nodes** — user functions compiled with `rustc` behind the worker protocol.

They share the same node contract, port typing, statelessness, and canonical boundary rules, but a floor primitive should **not** be marked `"language": "rust"` in `.saber`: its identity is a language-neutral intrinsic operation, not "a Rust function." Rust is only its current provider.

The test for whether something should be frozen is:

> *Would a future alternative implementation of the floor/kernel, or a foreign language worker, need to know and reproduce this behavior to preserve program meaning?*

If yes, it belongs in the frozen spec. If no, it belongs in Rust for now.

---

## 1. Freeze now (language/semantic identity)

These are what programs, catalogs, tests, and the IDE mean. Changing them later should be a versioned breaking change.

### 1.1 `.saber` document identity and schema policy

- Stable catalog schema: nodes, pins (names, order, canonical types), exec contract, error pins, defaults, abstract-node/mock metadata, graph references, provider/implementation marker.
- Stable **primitive declaration** representation: intrinsic ID + contract, language-neutral. Conceptual shape (syntax not final):
  - kind: `primitive`
  - provider binding: `intrinsic: "int.add"`
  - pins, types, effects, value classes, failure contract
- Keep script-specific metadata (`language`, `script`, `files`, `languageVersion`) clearly separate from primitive/catalog semantics.
- Establish/document a schema **version + compatibility policy**: additive optional fields are backward-compatible; breaking changes bump the version and require migration. Leave extension points for future nominal types/interfaces/effects instead of inventing ad hoc keys.
- Pin order → boundary field mapping and worker protocol versioning are part of the external contract conceptually; keep the protocol version handshake.

### 1.2 Canonical value algebra and primitive semantics

This is the most important thing to freeze even while Rust implements it:

- Primitive type grammar (`bool`, `int`, `float`, `string`, `bytes`, `Value`, `list<T>`, `map<string,T>`) and resource kinds.
- Exact semantics of each floor operation and edge case:
  - integer width/range, overflow, division/modulo by zero, shifts;
  - float IEEE behavior and whether NaN/Inf produces a structured failure (currently non-finite canonical values are rejected);
  - equality/ordering, `int` vs `float` distinctness, map key order/duplicates;
  - string/bytes UTF-8 rules, indexing/length units;
  - container immutability/update semantics and `Value` restrictions;
  - failure form for partial operations.
- Stable **intrinsic operation IDs and signatures** (e.g. `int.add`, `string.concat`, `list.length`, `map.get`), independent of Rust module/function names.
- Exact list of floor primitives. Adding new ones is an additive capability; do not let accidental helper needs silently enlarge language semantics.

Do **not** let Rust decide these by default. `i64` wrapping/panicking, `f64` NaN, `HashMap` iteration order, or `serde` behavior are implementation accidents, not language semantics.

### 1.3 Node invocation and failure contract

- Stateless invocation: `(contract, inputs) → outputs | structured error`; fresh state per call.
- Input defaults (absent vs explicit `null`), error pins/error routing, exec vs pure distinction.
- Structured error taxonomy/categories (compile vs setup vs invocation; type mismatch; runtime failure; blame/attribution), with stable codes/fields.
- Boundary rule: only canonical values cross script/worker boundaries; resources are handles on graph interfaces; `Value` casts are checked contracts.
- The logical canonical boundary is preserved even when native floor primitives run in-process without byte serialization.

Leave error message text, stack/traceback formatting details, and human wording to the implementation as long as structured fields are stable.

### 1.4 Core type-system concepts and metadata representation

Freeze the *model and schema representation* now; enforce it in phases:

- Canonical types plus nominal declarations (records/enums/type aliases) and their wire mapping rules.
- Generic parameters on nodes/graphs; monomorphization/erasure policy at boundaries.
- Interfaces/trait contracts and abstract-node contract semantics.
- Value classes on pins/resources: copyable, immutable/shareable, shared resource, affine, linear/capability.
- Wire ownership rules: fan-out, fork capture/isolation, join transfer, loop-carried consumption, return/failure/cancel cleanup.
- Effect/capability annotation vocabulary at least in extensible form (even if initially only `pure` vs effectful and a few capabilities).
- Contract/blame semantics for `Value` and foreign-worker boundaries.
- Specify ownership/effect rules so the current binder/runtime can enforce the subset already implemented and the rest can be added without changing `.saber` meaning.

Advanced pieces (row-polymorphic effects, typestate/session types, refinements, modules/functors) can wait, but reserve schema/versioning space so they are additive.

### 1.5 Graph/runtime observable semantics

Already largely frozen by existing docs/tests, but worth being deliberate:

- Control flow/token rules, structured `fork`/`join`/`sequence`, cycles/back-edges, `return`/failure/cancellation behavior.
- Graph variables and sidecar semantics, queue/callable/job/signal semantics, listener activation isolation, determinism guarantees (stable ordering where promised).
- For floor primitives: pure nodes are side-effect free; effectful/capability nodes declare effects; on-demand pure evaluation must not observe hidden state.

---

## 2. Defer to the Rust environment (implementation details)

These should be explicitly marked implementation-defined, hidden behind interfaces, and replaceable later.

### 2.1 Value representation and memory management

- Whether canonical values are Rust enums, `Arc`-shared, cloned eagerly/COW, interned, arena-allocated, etc.
- Refcounting/GC/uniqueness optimizations (Perceus-style reuse) — as long as observable copy/immutability semantics hold.
- Rust collection choices (`BTreeMap`/`IndexMap`/etc.), hashing seeds, memory layout, option/NULL representation.
- Exact numeric type mapping in Rust (`i64`, `f64`, `Vec<u8>`) — keep it in schema's *Rust mapping metadata* for tooling, not as semantic identity.

### 2.2 Runtime/scheduler/worker internals

- Interpreter data structures, scope storage, pure memo cache implementation, task/region representations.
- Single-owner event loop mechanics, threads vs event sources, OS channels, thread pool sizing, scheduling order of independent ready tasks (unless semantics promise otherwise).
- Worker process transport: pipes/descriptor passing, Windows fallback, framing internals, timeout hard-kill/respawn mechanics, frame size constants (a protocol-level limit can be versioned if external workers depend on it).
- Worker discovery (`SABER_PYTHON`, `SABER_WORKER_*`), Python worker materialization/cache directory, `rustc`/Cargo invocation and harness generation.

### 2.3 Compiler/cache internals

- Rust module/type structure (`Catalog`, `BoundGraph`, etc.), IR internals when built, `serde` details, JSON key order/normalized file formatting.
- Hash algorithms, cache key byte layout, cache directory structure, artifact file naming/format; freeze invalidation *principles* (source/contract/dependency/compiler version), not cache bytes.
- Diagnostic wording/formatting beyond structured fields; trace event ordering details beyond what the CLI/JSONL contract guarantees.
- Compiler pass organization and incremental-query engine choice.

### 2.4 Native floor execution strategy

- How primitive nodes execute today: direct Rust dispatch, interpreter special-casing, inlining, fusion.
- Physical encoding: in-process canonical values for native primitives vs protobuf bytes for workers; boxing/unboxing choices.
- Optimization decisions (constant folding, CSE, uniqueness/reuse, parallel pure evaluation) and backend/codegen strategy.
- Performance numbers/thread defaults/memory footprints — implementation characteristics, not language identity.

### 2.5 Platform/toolchain assumptions

- Rust stable toolchain, Python 3.14+, POSIX-only Rust transport, OS paths/permissions, packaging layout.
- Which capabilities are available on a host (surface as structured errors or catalog capability info, not as `.saber` semantic changes).

---

## 3. Keeping the separation real in code

Practical disciplines that make the boundary enforceable rather than paperwork:

1. **Intrinsic registry/provider boundary.** Native floor nodes are looked up by stable intrinsic ID + contract and implemented behind a provider interface accepting/returning canonical values and structured errors. The interpreter does not hardcode families of Rust semantics across unrelated modules.
2. **One value-semantics module.** Canonical coercion/validation/arithmetic edge cases live centrally (extending `saber-wire` / canonical rules), and all providers/backends call them. Rust panics, integer wrapping, NaN, or `serde` quirks never escape as semantic behavior.
3. **Spec by conformance vectors.** Freeze and version executable tests for every primitive/value rule. The Rust implementation is the reference *implementation*, not the specification; future VM/compiled/worker backends run the same vectors.
4. **`.saber` primitive declarations never say "Rust."** The current provider binding can live in the host runtime/capability registry; the catalog describes the intrinsic contract. This keeps the file format honest and makes later lowering invisible to project files.
5. **Separate version boundaries.** `.saber` schema version, worker protocol version, canonical value/semantics version, and CLI JSON report version are distinct; an internal cache change must not force a language version bump.
6. **Lint for accidental leakage.** Watch for: integer overflow/wrapping, `usize` assumptions, NaN/Inf, hash iteration order, UTF-8 byte indexing without a defined rule, `unwrap`/panic as error handling, `Debug`/`Display` strings, filesystem/path normalization, and mutable aliasing hidden behind `Arc`/`Mutex`.

---

## 4. What to freeze first

Priority order:

1. **Canonical value algebra + floor primitive operation list/signatures/semantics.**
2. **`.saber` core schema + primitive declaration + versioning/compatibility policy.**
3. **Type-system core**: canonical types, nominal records/enums representation, generics, interfaces/abstract nodes, value classes/linearity rules, minimal effect/capability vocabulary, boundary contracts/blame.
4. **Node invocation/failure contract + observable graph/resource semantics.**
5. **Conformance suite and primitive provider interface** — so Rust is visibly just the first implementation.

Defer everything about representation, scheduler/worker plumbing, cache internals, optimizer/backend, and platform/toolchain mechanics.
