# Rust Port: Scope and Architecture Decisions

> **Status:** Phases 1–6 complete — Rust compiler/CLI/runtime is canonical on `main`; retired Python implementation preserved on `legacy-python-compiler`
> **Date:** 2026-12-26
> **Companion:** `AGENTS.md`, `Documentation/Stateless Node Paradigm.md`, `Documentation/Self Representation.md`

This document records the decision to port the Saber Foundry compiler, CLI, and runtime from Python to Rust, the scope of that rewrite, and the architectural decisions that shape it. The Python implementation remains the behavioral reference while the port is in progress, but the Rust CLI is intended to replace the Python CLI directly rather than run alongside it permanently.

---

## 1. Scope summary

The Python codebase is roughly **12,000 lines** across 25 modules, with about **8,800 lines / 226 tests** serving as the current behavioral specification.

| Area | Modules | Approx. LOC | Port difficulty |
| --- | --- | ---: | --- |
| Scene, geometry, extraction | `scene.py`, `geometry.py`, `extract.py` | 967 | Low — JSON + geometry |
| Catalog, fragments, schema, types | `catalog.py`, `fragments.py`, `type_system.py`, `types.py` | 1,603 | Low–medium — validation + type grammar |
| Graph loading, resolution, variables, signals, canonical values | `graph_loader.py`, `resolver.py`, `signals.py`, `variables.py`, `canonical.py` | 1,271 | Medium — sidecars, scopes, coercion |
| Binding and validation | `bind.py` | 2,261 | Medium — large but mostly deterministic graph validation |
| Node runtime, compiler, preflight | `execution/node_runtime.py`, `execution/compiler.py`, `execution/preflight.py` | 802 | High — Python node worker boundary |
| Interpreter | `execution/interpreter.py` | 2,230 | High — scheduling, concurrency, waits, signals, budgets |
| Rust node runtime | `rust_runtime.py`, `rust_support.rs` | 1,773 | Medium–high — harness generation + workers |
| Node tests | `node_tests.py`, `test_worker.py` | 690 | Medium — `.tests` runner + isolation |
| CLI | `cli.py` | 701 | Medium — exact CLI/JSON/JSONL contract |

The clean layering (`graph_loader.py` as shared pipeline, `canonical.py` as boundary rules, `type_system.py` consuming the shared `_schema/type-system.json`) should be preserved.

### Planned Rust shape

A single Rust CLI binary (`saber`) replacing the Python CLI. Internally, keep modules separated along the same boundaries, with a small number of workspace crates only where sharing is required:

- `saber-wire` (or a shared `wire` module) — canonical value type, type grammar, protobuf wire codec, worker envelope framing. Shared by the compiler host and generated Rust node harnesses.
- `saber-compiler` — scene/extract/catalog/bind/resolver/preflight checks.
- `saber-runtime` — scheduler/interpreter, worker management, runtime state (variables, queues, event-component sessions, signals), tracing.
- `saber-cli` — command-line parsing, JSON/JSONL reports, exit codes.

Exact crate splitting can be settled during implementation; the important boundary is that the wire codec and canonical types are not duplicated between the host and generated Rust worker code.

---

## 2. Agreed decisions

### Decision 1 — Language workers are subprocess workers

Non-Rust node languages execute in language-specific worker subprocesses. The runtime host owns graph orchestration; language workers own only the language-specific compilation and invocation of a node's code.

- **Python nodes** run in a dedicated Python worker subprocess (requiring Python 3.14+ or whatever the node catalog declares). Each request runs in a fresh module namespace with fresh helper-module state; no execution state survives between node calls. Compiled bytecode may be cached in the worker keyed by source content/path. To avoid shared-interpreter hazards, each Python worker process handles one in-flight request at a time; concurrency is obtained by running a pool of worker processes.
- **Rust nodes** continue to be compiled into standalone worker binaries (`rustc`, or Cargo when helper files/dependencies are declared) and invoked through the same request/response protocol. Compilation happens host-side during the compile/preflight phase and is cached outside the project tree.
- **Extensibility:** a language registry maps `language` (from `.saber`) to a worker provider/executable. The worker protocol is language-neutral and carries everything an invocation needs: node name, contract (pin names/types, exec specs as relevant), script path and declared helper files, canonical encoded inputs, and execution options such as timeout/cancellation scope. Workers return canonical encoded outputs or a structured error (type, message, stack). No worker reaches into host graph state; graph variables, queues, event-component sessions, and signals remain host-owned builtins/interpreter state.
- **Isolation and errors:** worker crash, protocol violation, or misconfigured executable is a structured setup/protocol error; workers can be restarted by the pool. A node invocation is a fresh call boundary; the host never passes opaque Python objects or resource handles across it.

The worker envelope may be revised from the current `WorkerRequest`/`WorkerResponse` shape to carry the full contract (the current Rust harness bakes schema knowledge into generated code, while a generic Python worker needs the contract at request time). Payload bytes use the canonical wire format described in Decision 3.

### Decision 2 — Explicit token/continuation scheduler with structured fork/join regions

**Preserving the current Python threading implementation is not a goal.** Concurrency is part of the graph semantics, not a property of host threads. The Rust runtime will model graph execution explicitly and keep orchestration single-owner.

#### Semantic model

- **Run** — one top-level execution of a graph, owning a shared budget (steps, timeout, cancellation), runtime services, and tracing.
- **Activation** — one invocation of a graph instance (root graph or nested graph node), with its own input bindings, variables/resources, signal scope, and completion result. A graph node call creates a fresh child activation and returns only declared boundary outputs.
- **Task** — an explicit control-flow strand. A task owns a continuation stack of steps/tokens and value scopes. Tasks are data structures scheduled by the runtime, not OS threads.
- **Token** — an exec-flow position on an edge/node input port. Control-flow builtins transform tokens into zero or more continuation tokens. `start` seeds the root task; `return` terminates the enclosing activation immediately and successfully, even with active/unjoined fork regions.
- **Region** — a dynamic instance created by a `fork` node. It owns the child branch tasks and its join barriers. Regions nest naturally inside branch tasks; loop/cycle traversal may create multiple region instances over time.
- **Scope** — the value environment for a task/path. Each branch receives an isolated snapshot/child scope of its parent at fork time. Branch-local mutations and outputs stay branch-local until a `join` merges them. A join continuation sees the merged outputs of the completed branches in its region.

#### Fork / join / sequence rules

These rules are designed around what the diagram means, not around host thread behavior:

1. `fork` consumes its incoming token, creates a child scope and one branch task per connected exec output, and starts those tasks within a named region. The fork's incoming continuation does not continue past the fork until the region produces joined tokens.
2. Each branch task runs to a `join` inside its region. Arriving at a join records a token arrival for that join input port and ends the branch task's current flow. Duplicate arrivals on the same port are an error.
3. A `join` waits for all of its declared/expected exec input ports to receive one arrival each. When complete, it fires once and emits its continuation token(s) in a merged scope. Branch outputs produced before the join are visible after the join; values not merged through the join are not visible to siblings or the parent.
4. Every branch opened by a fork must reach a matching join, and every join must receive one token from each branch it waits for. If all branches finish without satisfying a join, or a join is reached outside its fork region, the runtime reports a deterministic incomplete-region error rather than hanging.
5. Nested forks create independent inner regions. A join only closes barriers in its region. An inner region does not have to complete before a `return` from within a branch; the `return` terminates the enclosing activation and cancels/abandons all outstanding regions in its tree.
6. `sequence` is a sequential shell, not a concurrent region: it runs each connected branch in pin order to completion and merges each finished branch's resulting values into the shared scope so later branches can read them. A `return` inside a sequence branch terminates the enclosing activation immediately; remaining sequence branches are not started.
7. `return` is terminal for the activation and is allowed while fork regions are still active/unjoined. On return (or first unhandled failure), the runtime cancels/abandons remaining tasks in the activation tree: no new nodes are scheduled, outstanding fork branches are cancelled or abandoned, in-flight node invocations are allowed to settle (or are cancelled by workers that support it), their results are discarded, and regions/waiters/signals are cleaned up. A listener activation is its own activation, so `return` there completes only that listener activation, not sibling or parent/root activations.
8. The first unhandled error in a branch fails its region and then the activation. Sibling tasks stop at their next scheduler boundary; already-running node calls are awaited/abandoned according to worker capabilities; downstream nodes do not execute. Errors are values/diagnostics with trace context, not host exceptions leaking across node boundaries.
9. Loops and arbitrary cycles are token flow, not implicit recursion. Each token carries its context; re-entering a node creates a fresh invocation context under the current scope. Pure/data-only nodes are evaluated on demand within the current scope with cycle detection and memoization; evaluation never escapes the scope/activation that owns it.
10. Signals: `emit` dispatches listener activations structurally. Sequential mode awaits listeners in order; parallel mode spawns listener tasks in a structured region and awaits all before the emitter continues. Listener activations are separate entrypoint activations with boundary isolation, as in the current model.
11. Queues (`queue<T>` canonical data buffers) and live event-component worker sessions are explicit runtime state. Event-component exec-ins drain queue inputs into command frames and later signals wake the same session; live sessions count as external wakeup sources for parking/deadlock handling. When no task is runnable, no invocation is in flight, and no live session exists, the runtime reports deadlock with the suspended tasks and their reasons.

For this rewrite, exact quirks of the current copying/versioning implementation are not requirements. The contract is the explicit semantics above: fork branches are isolated, joins are barriers, sequence is ordered, return/error/cancellation are structured, and a diagram has one explainable execution model.

#### Runtime/scheduler architecture

**Decision:** use an explicit **single-owner scheduler loop** driving task state machines, with a **bounded worker pool** executing blocking node invocations.

- `RuntimeState` (variables, queues, event-component sessions, signal hub, budget/deadlines, trace session, activations, regions, tasks) is owned by the scheduler. Only the scheduler thread mutates it. This removes the `Arc<Mutex<...>>` graph-state soup and makes trace ordering and wakeup races explainable.
- A ready queue holds runnable tasks. The scheduler steps a task until it completes, suspends, or submits a node invocation. Fast host builtins/pure nodes execute inline as scheduler steps; script/graph node invocations are dispatched to worker backends as async requests and park the task with a `Waiting::Invocation` state.
- Worker completion, failure, or cancellation is delivered back to the scheduler as an event over a channel. The scheduler routes the result, records the trace event, updates runtime state, wakes any waiters, and enqueues newly runnable tasks. Worker threads never hold or mutate activation/region state directly.
- Budgets (max steps, wall-clock deadline, cancellation) are checked at scheduler steps and wait boundaries. Timeouts are scheduler deadlines (non-blocking), not sleeping host threads.
- Concurrency/parallelism for fork branches comes from independent node invocations overlapping on the worker pool (including external language worker processes). Builtin-only graph portions are logical concurrent tasks with deterministic scheduling. The graph engine does not spawn one OS thread per branch.
- The worker pool size/backends are configured by the runtime (`SABER_THREADS`-style setting). A language backend may itself pool subprocesses and route one request per worker process. Future external event sources (timers, sockets) can be added as additional event producers feeding the same scheduler loop without changing the task/region semantics; if a real reactor is needed later, it lives beneath this event boundary rather than defining graph semantics.

#### Alternatives considered and why not chosen

- **OS thread per fork branch + blocking locks/condvars** (closest translation of Python): unbounded thread creation, leaked/detached work on errors, shared mutable activation state behind locks, hard cancellation, and a model driven by host thread scheduling rather than the drawn graph. Rejected.
- **Tokio task per activation/branch as the primary interpreter model**: mature I/O and structured `JoinSet`/cancellation support, but it colors the interpreter `async`, forces `Send + 'static`/shared-state handling across graph structures, makes fork/join regions ad-hoc channel/future coordination, and reintroduces non-deterministic multi-thread interleavings into orchestration. Tokio or `mio` may still be used below the scheduler for process pipe I/O/timers if it simplifies the runtime, but tasks/regions remain explicit scheduler objects. The initial implementation can use standard threads/channels for worker backends and a plain scheduler loop.

This keeps fork/join true to the visual model (explicit regions, barriers, isolation, structured cancellation) and idiomatic Rust (owned state, explicit state machines, message passing at worker boundaries, errors as values).

### Decision 3 — Hand-written canonical protobuf wire codec

**Decision:** implement a small, schema-aware **canonical protobuf wire codec in Rust** shared by the host and generated Rust worker harnesses. Do not rely on `protoc`, generated Rust structs per node contract, or `prost-reflect` for the current feature set.

#### Why the current implementation is dynamic

Pin types are a closed, small grammar from `_schema/type-system.json`:

```
bool | int | float | string | bytes | Value
list<T>
map<string, T>
```

Catalog-declared nominal types and prelude `Result<T>`/`Error` are valid pin types as well; `any` is retired in favor of `Value` (Frozen Semantics 1.2/1.4).

plus the `queue<T>` input-only queue capability (delivered via event-component session queue batches, never as a serialized pin payload). A node's payload schema is derived at runtime from its catalog pin list, so every node can have a different `NodeInput`/`NodeOutput` message shape. The Python implementation builds a `FileDescriptorProto` per node contract and uses `google.protobuf` dynamic classes to encode/decode `NodeInput`/`NodeOutput`; the Rust node runtime (`rust_support.rs` + harness generator) already contains a hand-written protobuf wire reader/writer for these generated shapes.

#### Wire contract to preserve

Node payloads are protobuf wire-compatible with the following generated layout:

- `saber.NodeInput` and `saber.NodeOutput` have fields `pin_1` ... `pin_n` numbered `1..n` corresponding to catalog pin ordinal. Each field's type is lifted directly from the pin `TypeSpec`.
- Scalar wire types:
  - `bool` — varint (`bool`), default false omitted by proto3 encoders; decoders accept 0/1/presence.
  - `int` — `sint64` zigzag varint (signed 64-bit range enforced at canonical coercion).
  - `float` — `double` fixed64 (little-endian IEEE-754; non-finite rejected as canonical).
  - `string` — length-delimited UTF-8.
  - `bytes` — length-delimited raw bytes.
- `list<T>` — generated helper message with `repeated T values = 1`. Primitive repeated fields (`bool`, `int`, `float`) are encoded unpacked in the current schema while decoders accept packed and unpacked forms; string/bytes/message elements are length-delimited. Preserve that decode compatibility.
- `map<string, T>` — helper message with `repeated Entry entries = 1`, `Entry { string key = 1; T value = 2; }`, encoded deterministically sorted by key; duplicate keys follow protobuf map last-wins decoding.
- `Value` — tagged dynamic value tree (`null`, `bool`, `int`, `float`, `string`, `bytes`, `list`, `map`) using the dynamic value message fields `null_value=1` (bool true sentinel), `bool_value=2`, `int_value=3` (`sint64`), `float_value=4` (`double`), `string_value=5`, `list_value=6`, `map_value=7`, `bytes_value=8`; resource handles and structured error objects are not allowed inside `Value`. Missing `Value` is an error; missing list/map decodes as empty; proto3 scalar defaults apply for omitted scalar fields. (`any` is retired.)
- `WorkerRequest` / `WorkerResponse` envelope: fixed protobuf schema in package `saber.worker` with explicit `protocol_version = 4` and request ids in both messages (request carries node name, language/runtime metadata, script/helper paths, full node contract, canonical input bytes, and advisory `timeout_ms`; response carries protocol version, request id, status, canonical output bytes, and error type/message/stack). Frames are 4-byte big-endian length-prefixed; the current maximum frame is 256 MiB. Payload bytes remain canonical protobuf.

#### Codec design

- A Rust `CanonicalValue`/`Value` type represents canonical data: `Null`, `Bool(bool)`, `Int(i64)`, `Float(f64)`, `String(String)`, `Bytes(Vec<u8>)`, `List(Vec<Value>)`, `Map(BTreeMap<String, Value>)` (or ordered map). Runtime handles (`queue`, `callable`, `job`) are a separate interpreter value variant (live queue handle) and are never encodable by the wire codec. Keep canonical validation/coercion centralized (the Rust counterpart of `canonical.py`); the codec should reject out-of-range ints, non-finite floats, invalid UTF-8, resource types, and malformed payloads with path-aware errors such as `input 'x'[2]: ...`.
- Implement low-level protobuf primitives (`varint`, zigzag `sint64`, fixed64, length-delimited, tag/wire-type dispatch, skip unknown fields) once in `saber-wire`. Implement schema-aware encoders/decoders that walk a parsed `TypeSpec` and the node pin contract, rather than generating per-node Rust structs.
- Keep protections that the old Python dynamic messages gave by construction and add explicit limits: maximum nesting depth (e.g. 128), maximum frame/message size, varint overflow checks, strict wire-type checks for known fields, unknown fields skipped, and deterministic ordering on encode. Decode should mirror proto3 presence/default rules and enforce canonical value validation.
- Generated Rust node harness code should be a thin dispatch layer using the shared codec (decode `NodeInput` bytes into the node's typed Rust parameters, wrap outputs into `NodeOutput` bytes), removing the current per-type string-generated reader/writer functions. Simple Rust nodes still compile with `rustc` alone; the support code can be embedded via `include_str!`/generated source from the same shared wire module. Cargo-based nodes can depend on the shared crate if helpful. Keep a single source of truth so host and generated harness cannot drift.
- The fixed worker envelope can be encoded by the same primitives (or `prost` for the fixed structs if desired, but a manual codec is tiny and avoids build/codegen dependencies). Zero protobuf crate dependency is preferable initially; `prost-reflect` can be added later as an alternative schema backend if user-authored `.proto` message types become a requirement.

#### Alternatives considered

- **Static `prost` types generated with `protoc`**: cannot handle arbitrary per-project pin contracts without runtime codegen/compilation for every node, and adds a build-time toolchain dependency. Rejected.
- **`prost-reflect` dynamic messages**: workable and handles wire correctness/reflection, but introduces a descriptor-pool runtime and dynamic message API for a closed, tiny type grammar; still requires building descriptors from contracts. Worth keeping as a future extension point for user `.proto` support, not the primary path. Rejected for now.
- **JSON/`serde` for cross-language payloads**: easiest, but drops protobuf-standard compatibility, can blur int/float/string/bytes/`Value` semantics, is less efficient, and departs from the explicit protobuf boundary design. Rejected.
- **Keep Python/protobuf runtime in a helper process**: defeats the Rust rewrite and leaves Python as a boundary dependency. Rejected.

#### Verification

- Golden wire-vector tests: for every type shape (`bool`, `int` extremes, `float`, `string`, `bytes`, nested `list`, `map`, `Value` including null/empty/unicode/bytes, multi-pin messages), compare Rust encoding/decoding against the Python worker codec and freeze byte vectors.
- Round-trip/property tests and malformed-input tests (truncated varints, bad wire types, overlong lengths, invalid UTF-8, depth overflow, duplicate fields, unknown fields).
- Cross-language integration tests: Python worker ↔ Rust host and Rust worker ↔ Rust host in both directions, including `Value`, errors, and large frames.
- Document the positional field-number mapping (pin ordinal → `pin_N` field number) so future workers/languages can interoperate with standard protobuf libraries. Payloads are ephemeral runtime messages, not persisted project files; schema changes do not require wire migration of project assets.

### Decision 4 — New tests while porting; parity is not required

Exact parity with Python internals is not a requirement. The existing tests are coupled to Python modules/dataclasses and should not be treated as a line-by-line port contract. Port each subsystem with new Rust unit/integration tests focused on the agreed semantics, successful compilation, structured diagnostics, and the CLI contract. Reuse fixture projects and representative semantic scenarios as inputs; add differential CLI checks against the Python binary only where cheap and useful during migration, then retire them.

### Decision 5 — The Rust CLI replaces the Python CLI directly

The deliverable is a drop-in `saber` executable exposing `run`, `check`, `check-node`, and `test`, plus the JSON reports, JSONL trace events on stderr, diagnostics, exit codes (0 success, 1 compile/usage/input error, 2 runtime error), and sidecar handling that the IDE consumes. No permanent dual implementation or Python compatibility shim is planned. The IDE may need a documented launch-path change from `python -m saber_foundry` to the Rust binary; update the IDE contract tests when that switch is made.

---

## 3. Porting phases (provisional)

1. **Foundations:** shared schema loading, canonical type grammar/value/coercion, wire codec + golden vectors, diagnostics.
2. **Static compiler pipeline:** scene/geometry/extraction, catalog/fragments/signals/variables, resolver, bind/validation, preflight; verify through `check`/`check-node`.
3. **Worker protocol and backends:** language worker protocol v4, Python 3.14 worker, Rust harness generation/compilation/cache, worker pools and error mapping.
4. **Runtime:** single-owner scheduler, activations/tasks/tokens/scopes/regions, fork/join/sequence/cycles, builtin nodes, variables/queues/event-component sessions/signals, budgets/cancellation, trace events, `run`. **Implemented:** explicit owner loop in `saber-runtime/src/interpreter.rs` with persistent scoped values and join merging, scoped pure-node memoization and cycle detection, graph-node tuple activations, queues/event components, signal emit/listener activations, budgets/cancellation/timeouts, `variable_conflict` warnings and trace events, and `saber run` JSON/human/JSONL output including the documented `warnings` field.
5. **`.tests` runner and full CLI contract**, fixture port and new test suite; switch IDE launch path if desired. **Implemented:** `saber-runtime` discovers/validates/runs `.tests` suites (`node_tests.rs`), reusing the shared graph loader/catalog/fragments and stateless worker runtime, with graph-node inner graph invocation, defaults, strict output matching, structured failures/errors, and per-suite subprocess isolation/timeouts via the CLI's internal test-worker mode. `saber test` supports `--root`, repeated `--node`, `--timeout`, `--json`, matching human/JSON reports and exit codes; run failure JSON now also includes runtime `warnings`. IDE contract updates and launch-path switch are deferred while the IDE itself is ported.
6. **Parity spot-checks and cleanup**; retire Python implementation. **Implemented:** all five Rust crates are authoritative, the Python host package, its host tests, packaging, and migration-only golden generator were removed, the schema submodule moved to top-level `schema/`, CI runs `cargo test --workspace`, and documentation/AGENTS reflect the Rust layout. The retired Python compiler remains preserved on the `legacy-python-compiler` branch for reference; IDE launch-path work remains deferred while the IDE is ported.

## 4. Settled implementation decisions (2026-12-26)

These were the open items from the pre-implementation draft; they are now settled for the first port phase.

### 4.1 Worker envelope, transport, and discovery

- **Protocol v4** is the protobuf envelope in package `saber.worker`, with explicit `protocol_version = 6`, `event_component` flag, and `COMMAND`/`EVENT`/`COMPLETE`/`CANCEL`/`CLOSE` session frames for event components and a `request_id` in both request and response. No separate hello frame: the first request/response acts as the handshake; a missing/mismatched version is a structured protocol error. Responses with a stale `request_id` are discarded.
- **Request contents:** protocol version, request id, node name, language, language version, catalog root, script path, declared helper files, full node contract (ordered input/output pins with names and canonical type strings), canonical encoded input bytes, and an advisory `timeout_ms` (0 = none). **Response contents:** protocol version, request id, status (`0` ok, `1` node invocation error, `2` setup/protocol error), canonical encoded output bytes, and structured error type/message/stack.
- **Framing:** unchanged 4-byte big-endian length prefix, 256 MiB maximum frame. Payload bytes remain canonical protobuf `NodeInput`/`NodeOutput`, with pin ordinal → `pin_N` field numbering preserved.
- **Transport:** dedicated request/response pipes passed via `SABER_REQUEST_FD`/`SABER_RESPONSE_FD` on Unix; stdin/stdout fallback on non-Unix platforms, where the worker must keep user stdout off the protocol stream (redirect/capture user output). One in-flight request per worker process.
- **Discovery:** built-in `python` uses the bundled worker source and the configured Python 3.14+ interpreter (`SABER_PYTHON` override); `rust` remains a host-compiled worker backend, not a discovered language worker. External languages resolve to a worker executable via `SABER_WORKER_<UPPERCASE_LANG>`, otherwise `saber-worker-<lang>` on `PATH`. Missing executables/protocol mismatches are structured setup/protocol errors.
- **Python worker codec:** the Python worker ships with a standalone, dependency-free canonical type/wire module rather than importing a host Python package or requiring `google.protobuf`. Cross-language golden vectors keep it byte-compatible with `saber-wire`.

### 4.2 Scope representation and join merging

- **Scope is a parent-linked persistent value environment** owned by tasks, separate from `RuntimeState`. It stores node output values keyed by `(node_id, output_port)` using copy-on-write overlays with `Arc`-shared immutable values. Reading walks the parent chain; a fork creates a fresh child scope with an empty overlay in O(1), so sibling branches never see each other's writes.
- **Join merge:** starting from the pre-fork scope, apply each branch's overlay as a write set. Identical values on the same key from multiple branches dedupe idempotently. Differing values written by multiple branches to the same key are a deterministic structured error naming the scope key and branches. A key written by one branch overrides the parent value for the continuation; untouched parent keys remain visible. Merged scopes continue after the join; nested regions merge inner-to-outer. `sequence` branches share one scope in pin order instead of merging.
- **Graph variables are shared activation state**, not part of the branch-local scope. `var_set` takes effect immediately in single-owner scheduler order and is visible to sibling branches. If multiple branches within the same fork region write the same graph variable, the scheduler emits a non-fatal runtime warning (`variable_conflict`, once per region/variable, identifying the variable and branches). Warnings are emitted on stderr and as trace events, and are included in the run JSON report `warnings` array. This report field is a CLI contract addition and needs matching IDE support/tests.

### 4.3 Loop and pure-node memoization

- Pure/data-only nodes are evaluated on demand per scope with a per-scope memo cache keyed by `(node_id, scope_revision, variable_epoch)`.
- `scope_revision` increments on effectful/non-pure scope writes and scope merges; pure-node memo writes do not increment it, so repeated reads in the same revision reuse the cached value. `variable_epoch` increments on any graph variable mutation. Fork/merge creates a fresh cache/revision; caches never escape their scope or activation.
- Cycle detection is a per-evaluation stack checked before memo lookup and produces the structured pure-cycle diagnostic with the node chain. Loop re-entry writes new outputs, bumping the scope revision and naturally invalidating affected pure evaluations; loop-carried state remains explicit graph variables/queues.

### 4.4 Worker cancellation

- **Hybrid settle/kill:** on sibling error or activation return, the scheduler stops scheduling new work and lets already in-flight node invocations settle; their results are discarded. On run deadline or external cancellation, the host hard-kills the worker process, marks it dead, discards the pending result, and lazily respawns a replacement.
- Workers declare cancellation capability in the registry/handshake (`kill` is the baseline for all subprocess workers; cooperative cancellation may be added). The request's `timeout_ms` is advisory so a cooperative worker can bail early; host deadlines remain authoritative.
- Worker crash, protocol violation, oversized/invalid frame, or stale response is a structured setup/protocol error and the pool discards/restarts that process. Only the first unhandled activation error is reported.

### 4.5 Scheduler I/O foundation

- Initial implementation uses **`std` channels plus reader threads**: one scheduler thread owns `RuntimeState`, worker processes each get a dedicated response-reader thread that sends framed completion events into the scheduler's event channel, and the scheduler uses `recv_timeout` against the next deadline. No `tokio`/`mio` dependency initially.
- Worker process count is bounded by runtime configuration (e.g. `SABER_THREADS`-style pool sizing), and worker threads never touch activation/region/runtime state. Process I/O sits behind an event-source/backend boundary so `mio` or `tokio` can be adopted later beneath the event boundary without changing task/region semantics.

### 4.6 Workspace crates and packaging

- Cargo workspace with five crates under `crates/`: `saber-schema` (embeds/loads the shared `_schema/type-system.json` from the existing submodule path), `saber-wire` (canonical types/coercion, codec, envelope/framing, shared Rust worker support source), `saber-compiler` (scene/extract/catalog/fragments/signals/variables/resolver/bind/preflight), `saber-runtime` (scheduler, interpreter, worker backends/pools, state, tracing, `.tests` runner), and `saber-cli` (binary `saber`, JSON/JSONL reports, exit codes).
- Shared Rust worker support lives once in `saber-wire` and is embedded into generated `rustc` harnesses and staged Cargo harness modules; host and generated workers never duplicate the codec.
- The standalone Python worker (plus its minimal codec module) is embedded in the `saber` binary with `include_str!` and materialized into a content-hashed cache directory at runtime; it is not installed alongside the binary. The shared schema submodule lives at top-level `schema/` and is embedded by `saber-schema`; both compiler and IDE bump the same schema commit.
