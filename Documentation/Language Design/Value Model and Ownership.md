# Value Model and Ownership

> **Status:** Conceptual proposal; [Frozen Semantics](Frozen%20Semantics.md) is authoritative for locked decisions.
> **Related:** [Low-Level Language Design Notes](README.md) · [Frozen Semantics](Frozen%20Semantics.md) · [Type System](Type%20System.md) · [Kernel and Floor](Kernel%20and%20Floor.md) · [Stateless Node Paradigm](../Stateless%20Node%20Paradigm.md)
>
> Frozen Semantics 1.2–1.4 fixes the canonical value algebra, `Value` (replacing the retired `any`), the five value classes, failure routing, and metadata representation. This document records the rationale and the broader ownership exploration; where it explores alternatives, the frozen spec wins.

## Goal

Define a canonical value and ownership model that is part of the language spec rather than inherited from Rust or Python, and that keeps the stateless-node paradigm, structured concurrency, and cross-language boundaries sound.

Because values cross node boundaries by value and there are no references into another node's memory, most of Rust's borrow-checker complexity is unnecessary at graph level. Inside a node call, the host language remains responsible for its own memory safety (Rust statically, Python via isolation/process boundary, future languages via their own guarantees or a sandbox).

## Value classes

Rather than one uniform ownership model, types belong to a small number of value classes:

| Class | Duplication | Consumption | Sharing/concurrency | Examples |
|---|---|---|---|---|
| **Copy / value** | Free copy | Any | Shareable | `bool`, `int`, `float`, small scalars |
| **Immutable value** | Cheap shared/refcounted copy; compiler may COW | Any | Shareable read-only; no exposed identity | `string`, `bytes`, `list<T>`, `map<string,T>`, records, enums |
| **Shared resource** | Cloneable handle to orchestrator state | Any number of handles | Synchronized/atomic operations; explicit declaration that it may enter parallel branches | likely `queue`, service handles, signals if modeled as resources |
| **Affine resource** | At most once (may be dropped) | Optional, with defined cleanup/cancel on drop | Must follow sharing/transferability rules | open streams/files, subscriptions, owned workers |
| **Linear resource / capability** | No duplication | Must be consumed exactly once; not silently droppable | Not shareable unless explicitly split/cloned | `job` (awaited once), effect capability tokens |

This generalizes the existing rule that `queue`, `callable`, and `job` are orchestrator-owned handles allowed on graph interfaces but rejected at script/protobuf boundaries. It also explains why `job` already has a "may be awaited at most once" rule.

## Ownership on the graph

- **Wires transfer values.** An output wire carries an owned value to its consumer. Fan-out from a node output is explicit: immutable/copyable values can be shared/cloned cheaply; linear/affine resources require an explicit split/borrow/clone resource operation or are statically rejected.
- **Fork branches cannot share linear values.** Parallel branches receive independent copies/clones or explicitly shareable resources. This is the graph's `Send`/`Sync` boundary and is enforced statically by type/value-class rules, not by runtime races.
- **Join merges branches.** Branch outputs become visible after the join; ownership of values produced by one branch transfers through the join. Linear values consumed in a branch must satisfy ownership on every path to the join.
- **Loops/back-edges need fixed-point checking.** Loop-carried values and graph variables must have consistent ownership/state on every iteration and every path. This is where a MIR-style dataflow analysis over the graph is most needed: track move/drop/consumption state per wire and region, compute fixed points across cycles and `fork`/`join`/`sequence`.
- **Return/failure/cancellation is Drop.** Activation completion unwinds its region tree. Affine resources get deterministic teardown; linear resources need either static "must consume on all exits" checking or a defined runtime cancellation-as-consumption semantics.
- **No cross-node borrows.** Borrows/lifetimes stay inside a node implementation. Cross-node sharing is either immutable value sharing or an explicit resource handle with orchestrator-enforced operations.

### What Rust's borrow checking becomes here

The graph checker is closer to a **linear/affine dataflow verifier** than Rust's full region/lifetime borrow checker:

- no aliasable mutable references across nodes,
- no lifetimes to infer on wires (values are owned or immutable-shared),
- region scope = activation/fork/sequence/graph-node boundary,
- resource protocols and consumption checked with the same pass.

## Memory management and runtime representation

Immutable-by-default canonical values make deterministic memory management attractive:

- **Reference counting / `Arc`-like sharing** — cheap fan-out and trace snapshots; pure immutable values cannot form cycles, so there is no cycle-collector problem.
- **Copy-on-write** — mutation-like operations (e.g. building a new list) can share structure and copy only changed parts.
- **Uniqueness / Perceus-style reuse** — when the compiler proves a value is uniquely owned, an immutable update can be performed in place (refcount/reuse optimization) without exposing mutation. This borrows the core idea of Koka's Perceus and Clean's uniqueness types.
- **Arena/region allocation** — activation/region-scoped values can be arena-allocated in compiled graph-only code, with structured drop at region exit.
- **Worker isolation** — foreign workers run in separate processes; canonical values are byte-encoded at their boundary. Memory safety of the kernel does not rely on the foreign language's safety.

Deterministic cleanup (Rust `Drop`) plus explicit linear/affine types gives predictable resource lifecycle without a tracing GC. If a GC is ever desired for a compiled runtime, it stays behind the same semantics.

## Semantics that must be specified explicitly

Going standalone turns implementation-defined host behavior into language semantics. The canonical value algebra should define at least:

| Area | Questions to settle |
|---|---|
| Integer arithmetic | Width/range (`int` currently i64), overflow behavior (checked error / wrapping / saturating), division/modulo by zero, shifts, mixed int/float conversions |
| Float arithmetic | IEEE-754 behavior, rounding, NaN/Infinities (currently rejected as canonical values — does every operation producing them fail?), precision, conversions |
| Equality/ordering | Deep equality for records/lists/maps; `int` vs `float` distinctness; canonical map key ordering; bool vs int distinctness (`.tests` already strict) |
| Strings & bytes | UTF-8 string invariant, indexing by byte vs scalar/grapheme, slicing, encoding/decoding boundaries, length units |
| Collections | Immutability vs mutable operations; update semantics; map iteration order; duplicate keys; performance expectations |
| Failure | Which primitives can fail, how failure travels (error pin vs `Result` value vs both), error payload shape |
| `Value` | Resolved by Frozen Semantics 1.2/1.4: prelude enum variants (`Null`, `Bool`, `Int`, `Float`, `String`, `Bytes`, `List`, `Map`); operations `value.of<T>`, `value.tag`, checked projection `value.as<T>`; resource handles and structured error objects are forbidden inside `Value` |
| Resources | Handle identity/equality; ownership transfer; close/drop/cancel semantics; sharing across fork/listeners |
| Determinism | Stable ordering for maps, diagnostics, trace events; what is intentionally nondeterministic (parallel branch scheduling) |

These choices belong in one canonical spec shared by interpreter, compiler backends, and foreign workers.

## Concurrency safety typing

Following the explicit/graph philosophy, node contracts should expose enough information to check safety and enable optimization:

- **Value portability:** which types may cross script/worker boundaries (canonical data types only; resources only on graph interfaces).
- **Sharing capability:** which values/resources may enter parallel fork branches, be captured by unfrozen callables, or be shared across listener activations.
- **Effect capabilities:** what a node can do (pure vs. I/O/capability labels); pure nodes can be evaluated on demand, memoized, fused, or reordered safely.
- **Consumption discipline:** copy/shared/affine/linear as above.

Memory races are eliminated by value ownership and immutability. Logical races on graph variables remain a semantic question (currently last-writer-wins with `variable_conflict` warnings in fork regions); typed/synchronized resource ops or atomic operations can make those explicit later.

## Relation to current code

Current implementation anchors:

- Canonical types and validation live in `saber-wire` / schema (`schema/type-system.json`) and are already shared across Python/Rust boundaries and `.vars`.
- `.vars` already distinguishes language-agnostic canonical types, language-specific types, and `queue` resources.
- Validation already rejects resource handles at script/protobuf boundaries, restricts `job` consumption to `await`, and rejects job fan-out statically.
- The graph-level linearity/effect checker described here would extend the existing binder (`crates/saber-compiler/src/bind/`) and precede or direct interpreter changes (`crates/saber-runtime/src/interpreter/`).
