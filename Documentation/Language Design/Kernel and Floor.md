# Kernel and Floor

> **Status:** Conceptual exploration; [Frozen Semantics](Frozen%20Semantics.md) is authoritative for the canonical value algebra, initial floor operation set, and failure rules.
> **Related:** [Low-Level Language Design Notes](README.md) · [Frozen Semantics](Frozen%20Semantics.md) · [Value Model and Ownership](Value%20Model%20and%20Ownership.md) · [Compiler Architecture](Compiler%20Architecture.md) · [Systems](../Systems.md)

## The identity shift

Once the system has a small native primitive floor, Saber is no longer only an orchestrator for foreign language workers. It becomes a **standalone visual language with a polyglot extension mechanism**:

- **Kernel** — irreducible execution mechanics.
- **Floor** — a small set of trusted primitive nodes implementing the canonical value algebra.
- **Library** — standard algorithms, data structures, and eventually the compiler itself, authored as Saber graphs over the floor.
- **External language workers** — optional backends/capabilities, not a prerequisite for running a graph.

The same node contract, port typing, statelessness, and canonical boundary rules apply to a native arithmetic node and to a Rust or Python node. They differ only in provider and serialization cost.

## Kernel: irreducible mechanics

The kernel should own only what defines how a graph runs:

- **Activation** — an entry invocation with inputs, fresh activation-scoped state, and a completion result (including nested graph-node activations).
- **Tokens** — exec tokens sit at ports; nodes transform tokens into continuation tokens.
- **Data resolution** — pull values from wires, committed outputs, literals, defaults, or on-demand pure evaluation; no hidden node state survives a call.
- **Node invocation** — `(contract, input values) → output values | structured error` for any provider.
- **Structured regions** — `fork` creates child tasks with isolated scopes; `join` is a barrier; `sequence` orders branches; `return` and failure obey structured-region termination/cancellation rules.
- **Suspension and resources** — queues, jobs, callables, signals, waits, wakeups, deadlock/limits live in orchestrator state.
- **Observation** — budgets, cancellation, execution records, warnings, trace events, diagnostics.

Nothing here requires Rust, objects, exceptions, or OS threads. Fork/parallelism is *semantic* concurrency: tasks are scheduler data structures, and the host only supplies node invocation and event/wakeup delivery.

### Current built-ins: kernel mechanics vs. library resources

A key design exercise is asking of every current built-in: **is this irreducible kernel mechanics, or a protocol/library resource built on lower primitives?**

| Built-in area | Likely classification | Notes |
|---|---|---|
| `start`, `return`, exec token routing | Kernel | Entry/exit and control token flow |
| `branch` | Borderline/kernel | Could be a node over kernel token routing, but conditional control is primitive |
| `fork` / `join` / `sequence` | Kernel | Define structured concurrency, isolation, cancellation, determinism |
| failure routing / error pins | Kernel | Structured failure is part of activation/region termination |
| `literal` | Floor/library | Pure data node; could be a primitive literal op or typed constant node |
| `var`, `var_set` | Resource/library | Built on kernel-owned state, but should ideally be a resource/method model, not an interpreter branch per node |
| `queue_*`, `activation` | Resource/library (kernel-backed) | Wait/wake is kernel; queue policy/protocol should be resource operations |
| `callable` / `job` / `await` | Resource/library (kernel-backed) | Jobs are linear resources; ownership/cancellation may be kernel-enforced |
| `emit` / `listen` | Library resource | Signal bus over activation scopes; possibly a derivation of kernel channels/resources |
| graph nodes | Kernel + compiler | Nested activation mechanics; packaging/typing is compiler-level |

Generalizing resources/objects (so `Queue` methods become ordinary method nodes) is also what unlocks classes/objects and a smaller interpreter.

## A small Graph Abstract Machine

A useful target mental model is a small abstract machine rather than a language runtime:

```text
Kernel values:   canonical value | opaque resource handle | structured error
Kernel state:    activations, tasks/tokens, regions, scopes/ports, resources
Kernel ops:      enter/return | emit token | read pin | commit output
                 invoke node | open/close region | arrive/wait
                 spawn resource operation | fail
Host services:   allocator, invoke(language, contract, bytes) -> bytes/error,
                 wakeup/event source, clock, trace sink, worker spawn
```

The graph's semantic content is its topology plus node contracts. The ideal limit is roughly: **port-typed nodes wired by exec/data edges, executed by a token-trading + call + structured-region machine**. That is close in spirit to a dataflow/actor calculus or a typed Petri net.

## Floor: what a primitive basis needs

Two different questions must not be conflated:

- **Theoretical universality:** with graph cycles/back-edges, `branch`, explicit graph variables, and a few scalar ops (integer arithmetic, comparison, boolean logic, constants), the language is already computationally universal.
- **Practical self-hosting floor:** to manipulate the compiler's own world — scene JSON, catalogs, types, diagnostics, bound graphs, source text — the floor must cover the canonical value algebra:

| Type area | Primitive operations needed |
|---|---|
| `bool` | logic, equality |
| `int` / `float` | arithmetic, comparison, conversions; defined overflow/division/non-finite behavior |
| `string` / `bytes` | length, concatenation, indexing/slicing, encode/decode, comparison |
| `list<T>` / `map<string,T>` | construct, length, access, update/cons, equality; iteration via graph recursion/resources |
| `Value` | tag check and checked projection/cast (`value.tag`, `value.as<T>`; `any` is retired) |
| failures | partial primitives expose structured failure through graph routing rather than host traps |

The frozen initial operation set and exact semantics are in [Frozen Semantics](Frozen%20Semantics.md) 1.2 and listable via `saber builtins`. This basis is small enough to specify completely and reimplement in any substrate. Everything above it — JSON parsing, formatting, data structures, type checking, arithmetic libraries, convenience nodes — is a graph library.

Two cautions:

- **Semantic minimality ≠ clever encoding.** A single universal `eval` or tuple-encoding primitive would be technically tiny but destroy readability, statics, tooling, and optimization. The floor should be a clean typed basis, not a combinator puzzle.
- **Floor creep.** Every missing operation added to the floor becomes part of the language semantics. A derivation rule should decide whether something is a library graph over existing primitives or a new primitive with a correctness/performance justification.

## Standalone execution and compilation

A node-per-arithmetic-op graph interpreted through byte serialization per node would be far too slow. The resolution is to separate **logical canonical boundary** from **physical encoding**:

- Native floor nodes execute in-process over the kernel's canonical value representation. They still obey canonical validation, copy/ownership rules, and failure routing; they just do not encode to bytes.
- Pure nodes/subgraphs can be evaluated on demand, inlined, or fused when semantics allow (no waits, resources, or foreign calls in the fused segment).
- An interpreter remains the semantic oracle and development/IDE tracing path.
- A compiled path (bytecode VM, then native/WASM AOT) produces standalone graph-only programs that embed only the kernel + floor runtime, with no Python or Rust toolchain required at runtime.
- Foreign workers remain behind a capability call boundary with canonical byte payloads.

Performance comes from *compiling the graph*, not from enlarging the floor.

## How low can the implementation substrate go?

Ranked by what each step actually buys:

| Level | Shape | What it buys | Main cost |
|---|---|---|---|
| **A. Hosted Rust, services extracted** | Kernel as a library over a `Platform` trait (alloc, invoke worker, poll events, clock, trace) | Clarifies the kernel boundary; mostly a refactor; compiler remains hosted | Still depends on Rust `std` underneath unless services are minimal |
| **B. `no_std` / core-only kernel (Rust, C, Zig)** | Single-owner event loop; explicit allocator/canonical value representation; host shim for worker I/O; no threads required in kernel | Embeddable, deterministic, auditable core; no `std` collections/threads/JS/process assumptions | Own memory/ownership rules, value representation, platform layer, debugging tooling |
| **C. Tiny portable bytecode/IR VM** | Bound graph lowered to a small instruction/event format executed by a small VM | Stable low-level target; semantics testable independent of host; self-hosting compiler can target the same IR | Design an ISA, value/GC model, FFI/capability protocol; dispatch cost (small vs worker calls) |
| **D. WASM / capability runtime** | Kernel embedded as WASM component with explicit capability imports | Portability, sandboxing, deterministic execution, clean capability story | Worker process/fd passing lives outside WASM as host services; WASI threading/fd limits |
| **E. Bare metal / raw assembly / unikernel** | Kernel directly on minimal substrate | Almost nothing for full Saber | Loses OS process model needed for polyglot workers, Python interpreter, dynamic modules; must reimplement I/O/scheduling; only plausible for a constrained native-node deployment |

**Formal core aside:** the kernel rules can also be specified as a small formal calculus (token multiset, region/wait/failure rules) to prove properties such as determinism, no orphan tokens, and deadlock characterization. That is a specification/verification model, not necessarily the runtime.

**Realistic conclusion:** the lowest meaningful level for Saber is not assembly; it is a **graph abstract machine with an explicit canonical value ABI and small structured-concurrency primitives**, implementable as a `no_std`/portable kernel or small VM, with OS/worker/effects delegated to capability host services.

## Bootstrapping and self-hosting

The seed remains the host kernel + native floor. From there:

1. **Graph-only programs/libraries** exist without any self-hosting claim — the standalone visual-language proof.
2. **Compiler stages in graphs** — parser/extractor, catalog loader, binder, diagnostics, graph producer, all over floor primitives, with parity tests against the host compiler.
3. **Self-compilation** — a graph compiler emits kernel IR/bytecode or target source (string generation over the floor is enough to emit Rust/C/WASM/text), compiled by the host or a minimal bootstrap toolchain. Full fixed-point self-build is possible later, not required to validate the model.
4. **Keep compile and execute separable** so the compiler can inspect itself without recursively executing itself forever, as required by [Self Representation](../Self%20Representation.md).

The requirement is not zero host code; it is no hidden host architecture.

## Tradeoffs

| Decision | Gain | Cost |
|---|---|---|
| Small floor instead of rich builtins | Self-hostable, specifiable, portable, tiny trusted core | More graph libraries; risk of floor creep; ergonomics of expressing basics |
| Immutable canonical values | Simple stateless/copy semantics, tracing, concurrency, optimization | Allocation pressure; mutable data needs explicit resources or uniqueness optimization |
| Compiled execution plus interpreter | Speed, standalone binaries, real target for floor | Own optimizer/codegen; keep semantics identical across backends |
| Native floor nodes in-process | Performance without byte marshalling | Must preserve canonical copy/failure/type validation logically |
| Smaller kernel, generic resources | Honest self-representation; unlocks classes/objects | Kernel/resource redesign; migration of existing built-ins |
| Lower substrate (`no_std`/VM/WASM) | Embeddability, auditability, sandboxing, portability | Own memory/value/tooling/platform layer; polyglot I/O still needs host OS |
