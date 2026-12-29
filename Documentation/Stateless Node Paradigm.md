# Stateless Node Paradigm

> **Status:** Canonical implementation on `stateless-nodes`; legacy runtime removed from this branch
> **Branch:** `stateless-nodes` (created from `current-system` at `e73b6c6`)  
> **Baseline:** `main` remains unchanged at `e73b6c6`; `current-system` holds the pre-paradigm system for comparison and regression testing.  
> **Related:** [Systems](Systems.md) · [Code Philosophy](Code%20Philosophy.md) · [Vision](Vision.md) · [Frozen Semantics](Language%20Design/Frozen%20Semantics.md)
>
> [Frozen Semantics](Language%20Design/Frozen%20Semantics.md) is authoritative where this document is older or conflicts (canonical value algebra, failure, catalog, and return semantics).

## 1. Motivation

The current system compiles and executes a graph as one coordinated activation. A large share of runtime and semantic complexity exists to support values living **between** node executions:

- execution scopes and per-context value frames,
- iteration contexts with lazy copy-on-read snapshots and copy memos,
- historical iteration frames,
- branch-tail merging and fork collision handling,
- pure-node result caches with value-version dependency validation,
- unfrozen callable inputs evaluated in an owner's live scope,
- suspended continuations and waiter lifecycles,
- cross-entrypoint dependency errors,
- return semantics across forks, loops, sequences, and events.

This complexity largely exists because the runtime treats the whole graph as one shared, stateful computation.

The proposed direction changes the unit of encapsulation:

> **Every node is a self-contained call. Nothing survives a node execution except its returned values or graph-level state that the node explicitly mutates.**

Graphs become straightforward orchestrators. Node implementations become ordinary functions in their host language. The interpreter compiles and runs the node it is about to execute rather than a monolithic graph program.

This also matches the existing node-test workflow: running one node suite and running a node inside a graph should use the same compile-and-invoke path.

## 2. Core Semantic Model

```text
node invocation:
    (node contract, input values) -> output values | structured error

graph activation:
    control flow + graph variables + queues/jobs/signals + execution tokens
```

### 2.1 Node invocation contract

Each node invocation:

1. Receives only its declared input values from the orchestrator.
2. Starts from fresh execution state.
3. Executes according to its node contract.
4. Returns declared canonical output values or a structured error.
5. Releases all local state before the next node begins.

A node must not depend on:

- module globals or class-level state surviving between invocations,
- retained closures, threads, open frames, caches, or object identity,
- another node's stack frame, scope, or live locals,
- values previously returned by other nodes unless they are passed in again.

A **graph node** follows the same rule at a higher level: invoking a graph node runs a fresh nested graph activation, receives its graph inputs, and returns only its graph return values. Its internal nodes, scopes, and variables do not leak to the caller.

### 2.2 What crosses a node boundary

At the boundary, only declared, portable values may cross:

- **Canonical values:** `bool`, `int`, `float`, `string`, `bytes`, `Value` (the prelude dynamic enum; `any` is retired), `list<T>`, `map<string, T>`, and catalog-declared nominal types mapped structurally to canonical shapes.
- **Structured errors:** failure information routed through the node's error interface or execution error path (error pins carry structured `Error` per Frozen Semantics 1.3; runtime structured errors, error-pin payloads, and pure failure short-circuit routing are implemented).
- **Resource handles:** `queue`, `callable`, and `job` remain orchestrator-owned opaque handles. Exact rules for passing handles into script nodes remain an open decision; the current system rejects handles at script/protobuf boundaries.

Live language objects, object identity, shared mutable structures, and references into another node's memory never cross a boundary.

Values are copied/materialized according to canonical semantics at each boundary. No copy-on-read history or alias-tracking between nodes is required.

### 2.3 What belongs to the orchestrator

The interpreter/orchestrator owns all long-lived activation state:

- execution tokens and control-flow scheduling,
- graph variables (`.vars`) and their typed validation,
- queue, callable, and job resources,
- signal channels and listener dispatch,
- budgets (`max_steps`, timeout, cancellation),
- tracing, execution records, and diagnostics,
- nested graph-node call state.

Nodes do not own scheduler state. When a node call finishes, the orchestrator has no reference to any frame or runtime object from that call.

### 2.4 Isolation scope

The first guarantee is **semantic isolation**:

- The language runtime starts each node invocation with fresh user-module state.
- User code must not rely on persistent globals, statics, or caches.
- The implementation may reuse worker processes or compiled artifacts for performance without promising persistent node state.

Physical sandboxing is a separate concern:

- External side effects (files, network, environment, clocks, OS state) are not automatically encapsulated by this model.
- Strong OS-process/security isolation, if required later, is an explicit capability/sandboxing layer.
- A process-per-node design would conflict with zero-copy same-language transfer; logical isolation and physical isolation should be treated as distinct choices.

### 2.5 Purity and side effects

The orchestrator still distinguishes pure data evaluation from exec-driven execution:

- Nodes with no exec pins may be evaluated on demand as data producers.
- Exec-triggered nodes may perform explicit effects and are invoked once per activation token.
- If script nodes are later allowed to mutate graph variables directly, those nodes must be treated as effectful and cannot be lazily cached as pure.

The cleanest first version keeps graph-state mutation in explicit orchestrator nodes (`var_set`, queue operations, signals) and passes values between script nodes through wires. Direct script access to graph variables is an open design decision.

## 3. First-Version Decisions

### 3.1 All node boundaries serialize through protobuf

**Decision:** In the first version of the new paradigm, **every node-to-node data transfer goes through the serialization/protobuf boundary, including same-language nodes.**

This applies to:

- Python → Python,
- Rust → Rust,
- Python ↔ Rust,
- graph-node input/output boundaries where appropriate.

Reasons:

1. **One semantic path.** Every pin obeys the same canonical value, type, and error rules regardless of language.
2. **Measure the real overhead first.** Same-language fast paths should only be added after establishing a baseline for serialization, compilation caching, worker overhead, and fresh-state cost.
3. **Simpler isolation story.** A node cannot accidentally rely on a live language object from the previous node.
4. **Simpler caching and debugging.** Boundary snapshots are explicit and traceable.

### 3.2 Same-language fusion is deferred

The discussion considered bypassing serialization for same-language chains by generating a buffer script (or fused segment) that holds node A's returns in-process and calls node B directly.

**Verdict:** viable as a later optimization, especially for Rust-to-Rust chains or future isolated workers, but not part of the first version.

Potential shapes for that later work:

- **Generated segment driver:** fuse a straight-line chain `A → B → C` in one language runtime, where native return values flow directly to the next call.
- **Per-language worker session:** a worker keeps an ephemeral orchestrator-owned value buffer and executes scheduled calls without marshalling between them.
- **Generated fusion harness for Rust:** compile a small crate containing the fused node functions and typed calls, cached by source/contract/wiring hashes.

Constraints identified for any future same-language fast path:

- It cannot fuse indiscriminately across interpreter control flow; branches, forks, sequence nodes, waits, events, queue operations, graph nodes, and cross-language edges split segments.
- Bypassing serialization must not bypass canonical type/contract validation or value ownership rules.
- Mutable values shared by fan-out branches or stored in variables/traces need copy/freeze/ownership semantics.
- Fresh-state isolation still has to be enforced per node invocation even inside a shared process.
- Compile error timing changes if a fused later node is compiled before an earlier node runs.
- Fused artifacts require cache invalidation on changes to any included node, contract, wiring, dependency, or compiler version.

This direction may eventually evolve the idea already sketched as the **Island Fusion System** in [Systems](Systems.md), but only after the baseline overhead is understood.

### 3.3 Per-node compile/execute

**Decision:** Execution compiles the node currently being invoked, not a monolithic graph program.

- **Whole-graph binding/validation** remains a separate step: resolve contracts, pins, wires, types, variables, signals, and catalog references; surface IDE diagnostics.
- **Node compilation** happens lazily on invocation or from an artifact cache.
- **Cache key** includes at least language, contract signature, source content hash, dependency hashes, compiler/runtime version, and any code generation options.
- **Optional preflight** may compile all reachable nodes before a graph run (useful for Run/CI/test diagnostics) without changing the runtime execution model.
- **Hot reload** invalidates artifacts for changed nodes/dependencies.

This split means node code failures may either be preflight errors or invocation-time errors; the semantics for compile-error timing must be made explicit and tested.

### 3.4 Graph variables remain explicit orchestrator state

Graph variables are the allowed cross-invocation state within one graph activation because they belong to the graph, not to any node.

First-version approach:

- `.vars` is initialized per graph activation.
- Values are accessed through typed orchestrator operations.
- Variable writes from concurrent fork branches need a clear rule: atomic operations, version-checked commits, serialized access, or an explicit conflict error.
- Graph node internal variables are local to that graph-node invocation unless explicitly passed out or shared through future capabilities.

## 4. Impact on Existing Complexity

| Current complexity | Under the stateless-node model |
|---|---|
| `_Scope` chains, per-context value frames, branch-tail scopes | No longer needed for node state; orchestrator only tracks flow/tokens and explicit graph stores. |
| Iteration snapshots, copy-on-read, copy memos | Removed: there are no persistent cross-node value histories to snapshot. Loop state must flow explicitly through variables/wires. |
| Historical iteration frame pruning | Removed: node invocations leave no retained frames. |
| Fork/sequence write merging and collision detection | Reduced to explicit variable/resource write semantics; no hidden branch-local value frames. |
| Pure-node cache dependency/version validation | Reduced to local per-activation evaluation or simple memoization; nodes have no hidden shared state. |
| Unfrozen callable inputs evaluated in owner live scope | Collapses: inputs must be captured values; shared mutable state requires explicit handles/resources. |
| Suspended continuations inside node frames | Node calls never suspend internally; orchestrator handles queue/job waits as scheduler-level operations. |
| Job ownership and dead-owner cleanup | Jobs are orchestrator-owned node-call records with captured inputs; eager cleanup/cancellation is straightforward. |
| Return semantics across nested scheduler contexts | Script `return` is a normal local function return; graph `return` is an orchestrator control node. |
| Cross-entrypoint dependency errors | Mostly structural: nodes cannot read another activation's output unless explicitly passed. |
| Node tests vs graph execution | Same single-node compile/invoke path. |
| Whole-graph code generation | Per-node lazy compilation and artifact caching. |

## 5. Architecture Sketch

```text
Graph file + catalog + sidecars
        │
        ▼
┌─────────────────────────────┐
│ Binder / whole-graph checks │  contracts, pins, types, variables, signals
└─────────────┬───────────────┘
              ▼
┌─────────────────────────────┐
│ Graph interpreter/orchestrator
│  - start/return/branch      │
│  - fork/join/sequence       │
│  - graph variables          │
│  - queues/jobs/callables    │
│  - signals/events           │
│  - budgets/cancellation     │
│  - trace/records            │
└──────┬───────────────┬──────┘
       │ node call     │ node call
       ▼               ▼
┌─────────────┐   ┌─────────────┐
│ Node compiler│   │ Node compiler│
│ + cache      │   │ + cache      │
└──────┬──────┘   └──────┬──────┘
       ▼                 ▼
┌─────────────┐   ┌─────────────┐
│ Python worker│   │ Rust worker │
│ fresh state  │   │ fresh state │
└──────┬──────┘   └──────┬──────┘
       └───── canonical ──┘
          values/protobuf
```

### 5.1 Node call protocol

A node invocation is a request/response exchange:

- Request: node identity, compile artifact/version, input values, capability/context metadata, cancellation/budget token.
- Response: declared output values and/or structured error, execution metadata, trace/record events.

The worker must:

- reset/instantiate fresh user code state for each invocation,
- enforce canonical value encoding/decoding,
- report per-node timing and errors,
- support cancellation at orchestration boundaries.

The orchestrator must:

- route exec tokens and data dependencies,
- enforce budgets and timeouts,
- record node inputs/outputs/errors,
- apply error exec paths,
- handle graph-node recursion.

## 6. Open Design Questions

1. **Isolation strength:** Is fresh module state per invocation sufficient, or do we need subprocess isolation? What guarantees are documented for stdlib/helper/global caches and Rust statics?
2. **Value ownership:** When are values moved, copied, or frozen? How should fan-out, aliasing, and trace snapshots behave?
3. **Canonical `Value` semantics (resolved):** What is allowed to cross a dynamic pin — Frozen Semantics 1.2/1.4 defines the prelude `Value` enum (`Null`, `Bool`, `Int`, `Float`, `String`, `Bytes`, `List`, `Map`), excludes resources/errors, and specifies checked casts (`any` is retired).
4. **Graph variable concurrency:** Under fork/parallel branches, what happens on conflicting variable writes?
5. **Direct script variable access:** Can script nodes mutate `.vars` through a host capability, or only via orchestrator `var_set`/queue nodes?
6. **Handle boundary rules:** Can script nodes receive `queue`/`callable`/`job` handles? Under what serialization/proxy rules?
7. **Classes and objects:** Confirm that user classes/objects live inside a node invocation unless modeled as explicit resources/services. What will graph-level object identity require later?
8. **Pure-node evaluation:** How should data-only nodes be triggered, memoized, or treated as effectful?
9. **Compile error timing:** Lazy invocation-time errors vs preflight compile-all? How do compile errors interact with earlier node side effects?
10. **Dependency invalidation:** How are imports/helper files tracked for compile cache invalidation?
11. **Cancellation granularity:** Can an in-flight node be interrupted, or only cancelled at node boundaries (or by killing a worker)?
12. **Signal/event semantics:** Which state belongs to the graph activation's signal bus, and how do listener activations share explicit variables/handles?
13. **Loop model:** How are back-edges/loop-carried values represented with no persistent node state?
14. **Performance target:** What overhead is acceptable per node call, and what benchmark graphs represent real workloads?

## 7. Migration Plan

### Phase 0 — Baseline and specification

- Land this document.
- Define node invocation protocol and value ownership rules.
- Build benchmark graphs for:
  - same-language linear chains,
  - same-language loops,
  - cross-language chains,
  - fork/join,
  - queue/job waits,
  - graph-node nesting.
- Record baseline latency/throughput/compile times on `current-system`.

### Phase 1 — Single-node invocation boundary

- Add fresh-state execution for Python nodes.
- Add per-node compile artifact/cache.
- Add canonical serialization at every node boundary (including Python→Python).
- Make node tests use the same invocation path.
- Add tests proving module/global/object state does not survive a node invocation.

### Phase 2 — Minimal stateless interpreter

- Implement `start → node → return` with the existing binder.
- Add literals, branch, and explicit graph variables.
- Keep the old runtime available behind a comparison/test oracle if practical.

### Phase 3 — Orchestration completion

- Add sequence and explicit loop/cycle semantics.
- Add fork/join with token scheduling and explicit variable-check rules.
- Add graph-node nested activations.
- Add queue, job/callable, and signal/event resources on the orchestrator.
- Preserve budgets, cancellation, tracing, and error routing per node.

### Phase 4 — Simplification and cleanup

- Remove obsolete execution-context machinery from the old runtime path.
- Align IDE diagnostics, test runner, and execution records with the new model.
- Run semantic parity and regression suites against `current-system` fixtures.

### Phase 5 — Performance work

- Profile the protobuf/canonical boundary overhead.
- Only then evaluate same-language segment fusion/buffer scripts as an optimization.
- Decide whether the optimization preserves the semantic and isolation contracts.

## 8. Success Criteria

- A node cannot observe any state from a previous node invocation unless passed as an input/value or stored in an explicit graph variable/resource.
- Node tests and graph execution compile/invoke nodes through the same path.
- Removing scope snapshots, iteration copying, live callable scopes, and suspended node frames does not break existing expected graph behavior.
- The canonical/protobuf path is the single observable behavior in the first version.
- Benchmark data quantifies the cost of universal serialization before any same-language bypass is added.
- The new runtime can explain every surviving piece of state as one of:
  - graph variable,
  - resource/queue/job/signal state,
  - control-flow token/activation metadata,
  - budget/observability metadata.


## 9. Implementation Progress

### Milestone 1 — Node boundary and minimal interpreter

- Bidirectional canonical protobuf payload codec (`saber_wire::NodePayloadSchema`).
- Standalone node invoker in `crates/saber-runtime/`:
  - Python nodes execute in a fresh module namespace on every call, with mandatory input/output protobuf round-trips through the embedded standalone worker.
  - Rust nodes compile through the host harness generator and run through the same protobuf worker protocol.
  - Structured `NodeCompileError`, `NodeSetupError`, `NodePayloadError`, and `NodeInvocationError` results.
  - The earlier Python host implementation is preserved on the `legacy-python-compiler` branch.
- Node tests now use the stateless invoker and interpreter rather than duplicate Python/Rust loaders.
- Minimal stateless interpreter supports `start → script node → return`, pure data nodes, literals, branch, and basic graph-node recursion.

### Milestone 2 — Orchestration state and CLI

- Explicit graph variables (`var`, `var_set`) and typed `queue<T>` variables with `add_to_queue` / `close_queue`.
- Event-component script nodes (v6 session protocol) and structured error-pin routing; callable/job/`await`/old queue machinery is retired (see `Documentation/Queues and Event Components.md`).
- Fork/join executes branches on concurrent worker threads with region-token join matching; sequence runs branch flows in order.
- **Cycles/back-edges** use latest-value node output slots; loop-carried state lives in explicit graph variables/queues. Pure data nodes are re-evaluated on demand rather than cached across reads.
- Signal `emit`/`listen` dispatch across shared activation channels with sequential/parallel listener execution; listener activations are separate fresh graph activations.
- Shared budgets (`max_steps`, `timeout_seconds`, cancellation) across nested activations/threads, plus per-node records.
- CLI: the stateless engine is the **only** `saber run` engine; legacy runtime selection/source was removed from this branch.

Strict semantic parity with the pre-paradigm runtime is intentionally not a goal; tests were migrated or removed with the legacy runtime.

### Milestone 3 — Node dependency boundary and loop authoring

- Exec inputs accept multiple incoming exec wires (exec outputs remain single-connection), allowing visual back-edges/cycles through the extractor, binder, IDE canvas validator/wiring, and interpreter.
- Script node catalog entries accept optional `files: ["helper.py", "lib/", "Cargo.toml"]` relative to the catalog directory. Paths are validated to stay inside the catalog directory; directories expand recursively; helper content hashes participate in node artifact caching.
- Python nodes load declared helper modules/packages in a fresh per-invocation module cache via a node-local importer; helper module state does not survive between calls. Standard library and installed third-party imports still delegate to the normal interpreter environment.
- Rust nodes compile declared helper files through Cargo. A declared `Cargo.toml` contributes `[dependencies]` (including path dependencies) to a generated per-node Cargo wrapper; nodes without files remain on the fast `rustc` harness path.
- The legacy `runtime.py` engine, `--engine legacy` CLI path, old eager Rust preflight helper, and legacy-only tests were removed.


### Milestone 4 — Canonical defaults and value coercion

- Added `canonical.py` as the single source of truth for canonical value coercion (canonical scalar bounds, finite floats, JSON-compatible dynamic values — then named `any`, now retired in favor of `Value` — list/map freshening, JSON bytes forms).
- `NodePayloadSchema` and `.vars` coercion now delegate to the same rules; graph-node input/output boundaries and top-level graph inputs validate canonical values.
- Catalog pin defaults are validated/canonicalized at load and binder time; defaults are input-only, invalid on resource types, distinguish absent from explicit `null` (allowed only for `any`, now `Value`), and `.tests` can omit defaulted inputs.
- IDE catalog parsing mirrors default validation/null semantics via `ide/src/lib/canonical.ts`.


### Milestone 5 — Preflight compilation and compiler cleanup

- Added shared `graph_loader.py` (`load_bound_graph`) used by CLI `run`, CLI `check`, and graph-node `.tests` loading so scene/extract/fragments/signals/resolve/variables/bind logic does not drift.
- Added `execution/compiler.py` (`compile_script_node`) and `execution/preflight.py` (`preflight_bound_graph`), centralizing per-node compilation and recursive graph-node preflight with artifact metadata.
- Python preflight syntax-compiles node scripts and declared `.py` helper files without executing them and warms the in-process compile cache. Rust preflight uses the normal Rust/Cargo artifact cache.
- Added `saber check <graph> [--root] [--json]` and `saber run --preflight`. Preflight failures abort before node execution with compile-phase errors and node attribution.
- Added `saber check-node CATALOG --node NAME [--json]` and switched the IDE from duplicated per-language syntax checkers to backend preflight compilation; IDE catalog validation now parses and checks declared `files` helper paths/existence relative to the catalog directory.
- Added the IDE **Check** toolbar action and Tauri `check_graph` command backed by `saber check --json`; the bottom dock reports compiled nodes, cache keys, diagnostics, and failures without executing the graph. Run and Check share save/prepare guards and cannot overlap.

### Milestone 6 — Execution visibility foundation

- Execution records now carry run-wide completion `sequence`, activation `context`, and measured `durationMs`; `saber run --json` exposes them.
- Added `run_stateless_graph(..., trace=...)` with `ExecutionTraceEvent` callbacks for run/node started, finished, failed, and run phase events; observer exceptions never affect graph execution.
- The IDE runs `saber run --json` and renders structured outputs, clickable execution records with inputs/outputs and timings, failure attribution/traceback, diagnostics, raw stdout/stderr, and canvas badges for executed/failed nodes; clicking a record selects and centers the node.

### Milestone 7 — Live trace streaming and runtime overlay

- Extended `ExecutionTraceEvent` and `run_stateless_graph(..., trace=...)` / `saber run --trace-jsonl` with edge-fired and data-delivered events, variable reads/changes, queue state changes/waits, activation suspended/resumed, fork branch/start/join lifecycle, and repeated-node loop iterations. Events carry camelCase `details` metadata and structured sequence/timing.
- Tauri `run_graph` optionally starts `saber run --json --trace-jsonl`, streams stderr trace lines as `saber-graph-trace` events keyed by run id, and still returns the final structured report.
- The IDE listens during run for live active/suspended/failed node states, active wire highlights with short fade, loop-count badges, queue state badges, and a compact live event feed; final records/badges replace live state on completion.


### Milestone 8 — Variable authoring QoL

- Added searchable recursive type pickers for language-agnostic canonical types (primitives, `list<T>`, `map<string,T>`, `queue`) and Rust supported primitive/container types, with canonical type previews.
- Python variable authoring now handles initial values as Python literals (`True`/`False`/`None`, strings, numbers, lists, tuples, dicts) and displays inferred types read-only; Rust/agnostic values remain JSON/canonical.
- `var`/`var_set` data pins are labeled with the variable name; `var_set` now has a typed output pin exposing the updated value after assignment. Backend binding/interpreter and IDE import/save normalize legacy `value` labels and legacy graphs without the setter output pin.
- The `a` insert menu now lists per-variable `get <name>` / `set <name>` entries (no setter for queues) and hides the generic builtins from the palette.


### Milestone 9 — Terminal panel and Run-in-terminal

- Added a Rust `portable-pty` terminal manager (`terminal.rs`) with `terminal_open`, `terminal_write`, `terminal_resize`, and `terminal_close` commands plus `terminal-output` / `terminal-exit` events. Sessions run a real interactive shell rooted at the project, clamp PTY dimensions, clean up on close, and emit streamed UTF-8 output.
- Added a per-process `saber` executable shim directory on the terminal `PATH` so `saber ...` in the shell invokes the resolved backend interpreter/PYTHONPATH. On Unix it is a `/bin/sh` launcher; on Windows a `saber.cmd` launcher.
- Added global `TerminalPanel.svelte` in the editor column using xterm.js + FitAddon: tabs, active session switching, new shell, close, hide, drag-resize, automatic fit/resize, exit notices, and input/output wiring. Shortcuts: `Ctrl+Backtick` toggles the panel; `Ctrl+Shift+Backtick` opens a fresh shell.
- Run now saves the graph, opens a fresh Run terminal tab rooted in the project, and visibly sends `saber run <relative graph>` once the shell is ready. The canvas Run output popup and live trace listener were removed from the Run path; Check keeps its existing bottom-dock popup. Structured run records/live trace streaming stay available in the CLI and Tauri backend for later side-channel integration with terminal runs.


### Milestone 10 — Type picker in node contract dialogs

- Reused `VariableTypePicker` for node contract input/output pin type fields in both `CreateNodeDialog` and `EditNodeDialog`, with an `allowResource` option so script pins offer canonical scalar/container types while excluding `queue`.
- Styled the picker to fill the pin-type grid cells and fixed-size matching the surrounding contract inputs.
