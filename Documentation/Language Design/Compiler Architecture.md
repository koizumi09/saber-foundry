# Compiler Architecture

> **Status:** Conceptual architecture proposal; [Frozen Semantics](Frozen%20Semantics.md) is authoritative for frozen schema, value, failure, and runtime semantics.
> **Related:** [Low-Level Language Design Notes](README.md) · [Frozen Semantics](Frozen%20Semantics.md) · [Type System](Type%20System.md) · [Kernel and Floor](Kernel%20and%20Floor.md) · [Rust Port](../Rust%20Port.md)

## Goals

1. Support the current static compiler pipeline (scene → extract → catalog/resolver → bind → preflight) while adding typed/ownership/effect checking that the binder and IDE can use.
2. Make the same model able to lower graph-only programs to an executable target (interpreter now, bytecode/native/WASM later) without changing semantics.
3. Keep the compiler's stages separately testable and eventually expressible as Saber graphs over the floor (self-representation).

## Staged pipeline (borrowing Rust's layers + MLIR-style dialects)

```text
Excalidraw / .saber / .vars / .signals / .tests
        │  scene/geometry extraction
        ▼
Spatial graph (structured scene graph, existing extract)
        │  resolve + bind + surface typing
        ▼
Bound graph / surface IR  (typed pins, wire types, node contracts,
                           variables, signals, regions, interfaces)
        │  type + ownership + effect verification
        ▼
Checked graph IR / HIR-like
        │  monomorphize generics, elaborate high-level nodes to floor/ops,
        │  lower records/enums to canonical layouts, insert copies/drops,
        │  explicit loop-carried values and boundary box/unbox
        ▼
Core IR / MIR-like  (SSA-ish dataflow + CFG exec edges + region tree)
        │  optimizations (purity/effect-based, inlining/fusion, DCE, reuse)
        ▼
Executable target
  - reference interpreter (oracle / IDE live execution / tracing)
  - bytecode/IR VM (small portable kernel)
  - native / WASM AOT (Cranelift/LLVM/QBE or emit C/Rust/WASM)
  - foreign worker capabilities (Python/Rust/... behind canonical byte boundary)
```

Each IR level should have its own **verifier**, following the MLIR dialect approach: a dialect defines allowed ops, types, and invariants, and a verifier checks them before lowering. This keeps the type/region/linearity/effect rules explicit and testable at the right abstraction level.

## How graph constructs map to IR

- **Nodes** = typed functions/calls with contracts.
- **Wires** = SSA-ish value definitions; fan-out expresses sharing/cloning rules.
- **Exec edges/tokens** = control flow (CFG within a task; structured by regions).
- **`branch`** = conditional control split; exhaustive enum dispatch could lower to match/branch chains.
- **Cycles/back-edges** = loops with explicit carried values/variables, not implicit recursion; the current latest-value slots/graph variables can lower to explicit loop-carried variables.
- **`fork`/`join`/`sequence`** = structured concurrency region tree with cancellation/drop boundaries.
- **Activations / graph nodes** = nested functions/calls with fresh state and boundary boxing.
- **Signals/queues/callables/jobs** = kernel resources with protocol/typestate metadata, lowered to kernel operations.
- **Pure nodes** = pure expressions/calls eligible for inlining, CSE, constant folding, on-demand evaluation, and optional parallel evaluation.

## Verification passes

1. **Binding/shape validation** (existing binder): pins, wires, catalogs, variables, signals, region structure, graph-node recursion.
2. **Type checking:** wire type compatibility, generic instantiation/inference, exhaustive matching, record/enum construction, checked casts at `Value`/dynamic boundaries.
3. **Linearity/ownership checking:** move/consume/drop fixed points over CFG + region tree; fan-out rules; fork capture rules; join transfer; loop-carried consistency; cancellation/return cleanup; resource protocol/typestate checks.
4. **Effect/capability checking:** pure nodes only call pure nodes; capability effects propagate/are declared; generic effect polymorphism; no ambient authority; boundary contracts.
5. **Lowering verifiers:** generated core IR respects types, explicit conversions, drop placement, region/cancellation rules.

Diagnostics should carry stable codes and graph-location attribution (node/pin/wire/region), usable by CLI JSON reports and IDE overlays.

## Optimizations enabled by the graph model

Explicit topology + purity + effects + immutability make several optimizations unusually clean:

- constant folding / pure subgraph compile-time evaluation,
- dead code elimination and unreachable-region removal,
- common subexpression elimination/memoization of pure nodes (with correct scope/effect invalidation, like the current per-scope cache concept),
- inlining/fusion of pure chains and same-language node chains,
- uniqueness/reference-count elision and in-place reuse for immutable values (Perceus/Clean-inspired),
- unboxed primitive/record representation inside compiled code with boxing at `Value`/trace/boundary points,
- worker-call batching/marshalling reduction and canonical-boundary fast paths,
- optional automatic parallelization of independent pure data nodes (semantics permitting),
- hoisting/eliminating redundant validation when statically guaranteed by types.

The interpreter should stay simple and serve as the **semantic oracle**; optimizations must preserve its observable behavior (outputs, diagnostics, trace semantics, failure attribution).

## Static ↔ dynamic boundary design

- Canonical schema/type grammar remains the wire contract; foreign workers declare contracts and are validated at compile/preflight and request/response boundaries.
- `Value` and dynamic language interop use explicit **checked contracts** with blame (which node/side violated the contract); `any` is retired.
- Payload validation/coercion stays centralized in `saber-wire`/shared schema rather than duplicated per backend (preserve the current invariant).
- Worker envelope protocol stays versioned; contract metadata travels with requests, allowing generic workers and future interface/WIT-like definitions.

## Incremental and content-addressed compilation

Borrowing Unison/Salsa/rust-analyzer ideas:

- Make compilation stages **queries** (load scene, extract, parse catalog, resolve, bind, type-check, preflight node, generate harness, build artifact). Editing a scene or catalog invalidates only dependent queries.
- Keep definitions/artifacts **content-addressed** by source hash, contract signature, helper/dependency hashes, compiler/runtime version, and lowering options (extending the current Rust cache key).
- This benefits the existing IDE diagnostics/preflight loop immediately and becomes essential as type/ownership checking grows.
- Hot reload reuses unaffected artifacts; node source/dependency changes invalidate only that node's compiled artifact.

## Bootstrapping and self-representation

The compiler stages should be specified with portable types and explicit failure-as-data so they can eventually be expressed as Saber graphs over the floor:

- Stage contracts: `Scene`, `SpatialGraph`, `Catalog`, `BoundGraph`, `Diagnostic[]`, `Result<…>` as nominal/portable types.
- Compile vs execute stays separable: a graph compiler can emit bytecode/IR/source without executing the generated program.
- The host CLI eventually becomes a thin shell: install kernel/floor, supply graph inputs, run system graph, map graph outputs/status to process output/exit code.
- Bootstrap path: host compiler builds floor/kernel → graph-authored compiler stages produce parity results → compiler graph emits IR/source → small bootstrap toolchain builds self-hosted binary. Fixed-point self-build is a later milestone, not a prerequisite.

## Testing and conformance

- **Canonical algebra suite:** golden/property tests for every floor operation and failure case across interpreter/backends/workers.
- **Codec tests:** round-trips, malformed inputs, fuzzing, maximum-depth/size limits.
- **Differential testing:** interpreter vs compiled backends; Python/Rust workers vs canonical logic.
- **Kernel verification:** Miri/Kani for Rust kernel/floor; TLA+/Alloy models for scheduler/regions/waits/cancellation invariants.
- **Model-based scheduler tests:** randomized fork/join/sequence/queue/signal/wait runs check no orphan tokens, deterministic errors, deadlock reporting.
- **Wasm-spec-style frozen vectors:** define floor semantics versioned so future backends cannot drift.
