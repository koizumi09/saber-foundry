# Low-Level Language Design Notes

> **Status:** Working design exploration, not an implementation spec.
> **Date:** 2026-12-27
> **Related:** [Vision](../Vision.md) · [Code Philosophy](../Code Philosophy.md) · [Stateless Node Paradigm](../Stateless%20Node%20Paradigm.md) · [Self Representation](../Self%20Representation.md) · [Rust Port](../Rust%20Port.md)

This folder records a conceptual exploration that started from a simple question:

> How low-level can Saber Foundry realistically be made, and what changes if it can stand alone as a visual language rather than only orchestrate external language workers?

The central conclusion is that Saber's graph model already contains most of the hard parts of a language — control flow, dataflow, structured concurrency, explicit state, and isolated node calls — so the missing piece is a **small, complete semantic core**:

```text
Kernel mechanics  +  a small typed primitive floor  +  graph libraries
        ↓                        ↓                           ↓
   tokens, calls,          arithmetic, strings,        standard algorithms,
   regions, waits,         collections, failure        data structures, and
   resources, failure      routing, capabilities       eventually the compiler
```

External languages (Python, Rust, future workers) become optional capability backends rather than the definition of the runtime. A graph can be a standalone program with no foreign worker involvement.

## Documents

Read in this order:

1. **[Kernel and Floor](Kernel%20and%20Floor.md)** — the three-layer architecture (kernel / floor / library), the minimal graph abstract machine, what a standalone floor must contain, bootstrapping/self-hosting stages, and how low the implementation substrate can realistically go (hosted Rust → `no_std`/portable kernel → bytecode VM → WASM; why bare metal is not useful for full Saber).
2. **[Value Model and Ownership](Value%20Model%20and%20Ownership.md)** — the canonical value algebra, value classes (copyable, immutable, shared, affine, linear), ownership on graph wires, fork/join/loop rules, memory management options, and the semantics a standalone language must make explicit.
3. **[Type System](Type%20System.md)** — the proposed type-system charter: canonical types, nominal records/enums, generics, interfaces/abstract nodes, linear resources, effect/capability annotations, typestate/session protocols, gradual boundary contracts with blame, modules, and a phased adoption plan. This is the most important independent piece: it improves the current orchestrator even if nothing else changes.
4. **[Borrowed Ideas and Prior Art](Borrowed%20Ideas%20and%20Prior%20Art.md)** — what to borrow from Rust, ML/Haskell/OCaml, linear/quantitative type theory, Pony/Verona/Erlang, Koka/effect systems, session types, gradual/contract systems, refinement types, WIT/Wasm, synchronous dataflow, Perceus, MLIR/MIR, Unison/Salsa, and formal verification/testing practice.
5. **[Compiler Architecture](Compiler%20Architecture.md)** — the staged compiler/IR pipeline borrowing Rust's layered approach and MLIR-style dialects, verifier/linearity checks, lowering, optimizations unlocked by graph purity and explicit effects, backends, conformance testing, and incremental/content-addressed compilation.
6. **[Open Questions and Decisions](Open%20Questions%20and%20Decisions.md)** — the checklist of concrete semantic and design decisions still to make, organized by area, plus near-term priorities that make sense even if Saber stays an orchestrator.
7. **[Rust-Backed Floor Strategy](Rust-Backed%20Floor%20Strategy.md)** — pragmatic freeze boundary: what to freeze now as language/semantic identity (`.saber` schema, canonical value algebra, primitive IDs, type/ownership/effect metadata, invocation/failure contract), what to defer to the current Rust implementation (representation, scheduler/worker plumbing, compiler/cache internals, execution strategy, platform assumptions), and how to keep the separation enforceable in code.
8. **[Frozen Semantics](Frozen%20Semantics.md)** — living record of locked conceptual decisions as they are finalized (starting with the canonical value algebra and floor primitive semantics).

## What is already clear vs. still open

**Emerging direction (proposal):**

- The runtime's semantic kernel should shrink toward explicit orchestrator mechanics; built-in nodes such as `var`/`var_set`, queues, signals, and callables should be questioned as *kernel mechanics* vs *library resources* over a generic resource model.
- A standalone language is realistic with a small **typed primitive floor** plus graph libraries, and performance can be recovered by treating the canonical boundary as logical (in-process canonical values for native floor nodes) while compiling pure subgraphs to bytecode/native/WASM rather than by enlarging the floor.
- The graph model eliminates most cross-node memory/borrow complexity that makes Rust hard: values are owned/immutable and cross boundaries by value, scopes are structured regions, and mutable aliasing is confined to explicit resources. Rust's ownership/affine types still inform the design, extended with linear/quantitative resource classes.
- The most valuable immediate work is the **type system**: nominal ADTs, generics, interfaces, linear resource checking, effect/capability annotations, and explicit static↔dynamic boundary contracts.

**Frozen and implemented/phased:** [Frozen Semantics](Frozen%20Semantics.md) locks catalog schema v1, the `Value` dynamic type replacing `any`, the canonical arithmetic/value algebra and initial finite floor operation set (40 intrinsics, listable via `saber builtins`), failure routing/taxonomy, nominal record/enum/alias declarations and their structural wire mapping, and value-class/effect metadata; see README for implementation status.

**Still open:** see [Open Questions and Decisions](Open%20Questions%20and%20Decisions.md) for remaining design questions such as the generic resource/object model, formal interfaces, ownership/effect enforcement details, compiler IR/target ordering, and self-hosting stages.

## Relationship to existing documents

This is a continuation of [Stateless Node Paradigm](../Stateless%20Node%20Paradigm.md) and [Self Representation](../Self%20Representation.md):

- Stateless nodes define the invocation contract and orchestrator-owned state. The floor/kernel split makes the kernel's irreducible part explicit.
- Self Representation requires portable boundary types, failures as graph data/control flow, and no hidden host superpowers. The type-system charter and capability/effect annotations are the typing counterpart of that rule.
- The Rust port chose a hosted Rust runtime for the bootstrap. The substrate ladder here describes how that seed can shrink later without changing the semantic model.
