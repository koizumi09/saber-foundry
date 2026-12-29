# Saber Foundry Compiler

Saber Foundry is a visual polyglot orchestrator: you describe program logic as Excalidraw flowcharts, implement nodes as ordinary functions, and compile/run the graph with a small Rust runtime. Its design is inspired by Unreal Engine Blueprints, Excalidraw, and system design diagrams.

This repository contains the compiler, CLI, runtime, and compiler test suite. The desktop IDE lives in the separate sibling `saber-ide` repository and consumes this compiler through its CLI/JSON and process boundary.

![Saber Foundry Introduction Flowchart](Documentation/Diagrams/visual_polyglot_orchastrator.png)

## V1 scope

V1 is a Rust compiler and headless CLI with first-class Python and Rust node workers, plus a separate desktop IDE:

- Standard `.excalidraw` graph files (no vendor-specific semantic metadata)
- Node catalog in `.saber` files, with single-node `<node_name>.saber` fragments merged on first compilation
- Nodewise unit tests in sibling `.tests` files
- Python and Rust base nodes and reusable graph nodes
- Polyglot edges use dynamically generated protobuf payloads between languages
- CLI run with named graph inputs, JSON outputs, and structured errors
- Built-in floor primitive catalog via `saber builtins`
- Process-level IDE integration through `saber run`, `check`, `check-node`, `test`, `builtins`, and structured JSON/trace reports

## Requirements

- Rust stable toolchain (`cargo`, `rustc`) for building the compiler and executing Rust nodes
- Python 3.14+ interpreter for executing Python nodes (the embedded Python worker is dependency-free)

## Install

Build the compiler from the repository root:

```bash
cargo build --release
# optional: cargo install --path crates/saber-cli
```

Verify:

```bash
target/release/saber --help
```

## IDE integration

The separate `saber-ide` repository spawns this compiler out of process and consumes the `saber` CLI JSON/JSONL contract. Point the IDE at the built Rust binary when wiring that launch path.

Shared semantic definitions such as canonical types and Rust mappings live in the `saber-schema` repository, mounted at `schema/` as a git submodule and embedded by `saber-schema` at build time. Example projects live under `examples/` and `tests/fixtures/project/`.

## Project files

A project is a directory tree:

- `*.excalidraw` — graphs
- `**/.saber` — node catalogs in the directory they belong to
- `**/<node_name>.saber` — pending single-node fragments next to the `.saber` they will merge into
- `**/.tests` — nodewise test suites next to the `.saber` that defines the nodes

### Pending `.saber` fragments

A fragment such as `scripts/add.saber` is a normal catalog document containing exactly one node, and its filename stem must match the node key:

```json
{
  "nodes": {
    "add": { "language": "python", "languageVersion": "3.14", "script": "add.py", "...": "..." }
  }
}
```

- The IDE renders and uses pending fragment nodes immediately (marked `pending merge`), including wiring and `.tests` association.
- On first compilation (`saber run`, `saber test`, or IDE run/test), the compiler validates all fragments under the search root, merges them into the sibling `.saber` file atomically, and removes the consumed fragment files. If no sibling `.saber` exists, the compiler creates one.
- Invalid fragments, name mismatches, or conflicts with an existing node fail compilation without modifying `.saber` or removing any fragments. An already-merged identical fragment is cleaned up idempotently.
- The frontend never merges fragments itself; it refreshes after backend compilation so consumed fragments disappear from the tree.

`.saber` only contains node catalog metadata:

```json
{
  "nodes": {
    "add": {
      "kind": "script",
      "language": "python",
      "languageVersion": "3.14",
      "script": "scripts/math.py",
      "exec": { "in": 0, "out": 0 },
      "inputs": [
        { "name": "x", "type": "int" },
        { "name": "y", "type": "int" }
      ],
      "outputs": [
        { "name": "sum", "type": "int" }
      ]
    }
  }
}
```

By default the script function is named after the node key (`add`); script nodes may set optional `"function"` to execute a differently named top-level function in `script`, and optional `"displayName"` supplies a human-facing label (spaces allowed) while the node key remains the graph/tests/trace identity. Pins map to inputs/outputs positionally by catalog order and by name in tests/CLI. `language` must be `python` or `rust`; `languageVersion` is catalog metadata recorded for the project.

Script node entries may also declare local dependencies:

```json
{
  "files": ["scripts/helpers.py", "scripts/lib/", "Cargo.toml", "depcrate/"]
}
```

`files` accepts project-local files or directories relative to the catalog directory (paths must stay inside it). Directories are expanded recursively, cached artifacts hash all declared file contents, and changing a helper invalidates that node's compiled artifact. Python nodes can import declared helper modules/packages using normal Python imports; those node-local modules are loaded fresh for every invocation (third-party/stdlib imports use the active Python environment normally). Rust nodes can use declared `.rs` helper modules, and including a `Cargo.toml` in `files` enables per-node Cargo dependencies (`[dependencies]`; relative `path` dependencies are resolved from that manifest).

### Catalog schema (`.saber` v1)

`.saber` documents implement schema version 1 of [Frozen Semantics](Documentation/Language%20Design/Frozen%20Semantics.md):

- `version` is optional on read and defaults to `1`; if present it must be `1` (writers emit it). Unsupported versions produce a structured `catalog-version` diagnostic; there is no silent migration.
- Top-level fields are `nodes` (required object) plus optional `version`, optional `types` (nominal declarations), and the reserved `extensions` object, whose contents loaders ignore. Unknown fields on the document or any entry/pin are rejected strictly. Top-level `interfaces` is reserved and rejected in schema v1. Single-node fragments cannot declare top-level `types`.
- Every node has a contract (`exec`, `inputs`, `outputs`, optional `error`, `abstract`, `comment`, `displayName`) plus an implementation kind. Script nodes also accept optional `function` (defaults to the node key). `inputs`/`outputs` array order is canonical boundary field order. Pins are `{ "name", "type" }` with optional input `default`, abstract-output `mock`, and `valueClass`. Inputs bind by name; an absent input uses its declared default, while an explicit `null` is a real value allowed only for `Value`.
- Node kinds:
  - `script` (default for existing entries): Python/Rust function; requires `language`, `languageVersion`, `script`, and may declare `files`.
  - `graph`: reusable subgraph; requires `graph` (relative `.excalidraw` path) and exec `0/0` (pure) or `1/1`.
  - `primitive`: language-neutral floor operation; requires `intrinsic` and contract/metadata fields only (no `language`, `languageVersion`, `script`, `files`, or `abstract`; no error pin or pin defaults/mocks). The local node key may be an alias; `intrinsic` is the canonical identity. The full contract is validated against the compiler's built-in intrinsic catalog (`saber builtins`), and unknown or modified contracts fail with structured compile diagnostics.
- `abstract: true` is a contract-only modifier on script/graph nodes with output `mock` values, not a separate kind.
- `types` declares per-catalog nominal types keyed by PascalCase name: `{"kind":"record","fields":[{"name","type"}]}`, `{"kind":"enum","variants":[{"name","fields"?:[...]}]}`, or `{"kind":"alias","type"}`, each with optional `typeParams`. Declarations may be recursive. Wire shapes are structural: records are maps keyed by the declared fields, enums are `{"tag":"<Variant>","fields":{...}}` (unit variants omit/empty fields), and aliases are transparent; nominal names stay in contracts/diagnostics and do not travel in payloads. Prelude `Value`, `Result<T>`, and `Error` cannot be redefined; `Option<T>` is intentionally a library type, not prelude.
- Node metadata: `displayName` (optional UI label), `function` (optional script entry-point function; script nodes only), `typeParams`, `typeConstraints`, `effects` (dot-namespaced labels; pure `exec 0/0` nodes must declare none), optional `queue<T>` input pins, optional `execIn`/`execOut` exec-pin name arrays, output-pin `emitsOn` ownership (`"<execOutName>"` or index; omitted = output group 0), and pin `valueClass` (`copy`, `immutable`, `shared`, `affine`, `linear`, validated against the pin type). Error pins are typed `Error` per Frozen Semantics 1.3; legacy `"string"` error pins in existing catalogs are accepted and normalized to `Error`. The retired `"invocation"` metadata, `callable`/`job` resources, and bare `queue` type are rejected.

```json
{
  "version": 1,
  "types": {
    "Point": {
      "kind": "record",
      "fields": [{ "name": "x", "type": "int" }, { "name": "y", "type": "int" }]
    }
  },
  "nodes": {
    "int_add": {
      "kind": "primitive",
      "intrinsic": "int.add",
      "exec": { "in": 0, "out": 0 },
      "inputs": [{ "name": "x", "type": "int" }, { "name": "y", "type": "int" }],
      "outputs": [{ "name": "sum", "type": "int" }]
    }
  }
}
```

### Rust nodes and cross-language data

A Rust node is a `.rs` script containing a top-level function named after the catalog node key by default, or by the node's optional `function` alias. Pin types use the same portable grammar on both sides of the boundary:

```
bool | int | float | string | bytes | Value
list<T>
map<string, T>
```

Catalog-declared nominal types, prelude `Result<T>`/`Error`, and node `typeParams` are also valid pin types (generic node pins are monomorphized to concrete types before execution). Records/enums/aliases travel structurally on the wire; Rust script pins map nominal/prelude shapes to `SaberValue`, and Python workers parse nominal/prelude pin types as structural dynamic shapes, with the core validating nominal shapes at the boundary. `any` is retired; use `Value` for dynamic data.

Catalog types map to Rust types as follows:

| Catalog type | Rust type |
| --- | --- |
| `bool` | `bool` |
| `int` | `i64` |
| `float` | `f64` |
| `string` | `String` |
| `bytes` | `Vec<u8>` |
| `Value` | `SaberValue` |
| `list<T>` | `Vec<T>` |
| `map<string, T>` | `HashMap<String, T>` |

`Value` is the prelude nominal enum for dynamic data, with variants `Null`, `Bool(bool)`, `Int(i64)`, `Float(f64)`, `String(String)`, `Bytes(Vec<u8>)`, `List(Vec<SaberValue>)`, and `Map(HashMap<String, SaberValue>)` (stable tags `null`, `bool`, `int`, `float`, `string`, `bytes`, `list`, `map`). Its Rust mapping is `SaberValue`, available directly in node scripts; catalog-declared nominal types and prelude `Result<T>`/`Error` also map structurally to `SaberValue` on Rust script pins. Integers and floats stay distinct; non-finite floats and arbitrary objects are rejected. Single-output functions return the output value directly, multi-output functions return a tuple `(T1, T2, ...)`, and zero-output functions return `()`.

Non-abstract Python script nodes may also use the top-level pin type `dynamic` (input or output; fixed value class `immutable`). It is not allowed on Rust script nodes, graph or primitive nodes, abstract nodes, error pins, `.vars`, `.signals`, type declarations/constraints, defaults/mocks, or nested containers. On the wire and inside the Python worker, `dynamic` behaves like `Value` (canonical value encoding): write `Value` explicitly when a concrete contract should accept any canonical data. A concrete canonical output may feed a Python `dynamic` input, and a `dynamic` output may feed a concrete input or `Value` only when both endpoint owners are non-abstract Python script nodes; `dynamic -> concrete` edges are validated and coerced at the target boundary at runtime (for example `int` widening to `float`), failing with `type.mismatch` before the target runs. Reaching Rust/primitives/graphs/builtins/resources/start/return or an error pin requires a concrete annotation and is rejected statically. `dynamic` never binds generic type parameters; if another concrete wire binds `T`, the dynamic edge into the specialized pin is runtime-checked.

```rust
pub fn add(x: i64, y: i64) -> i64 {
    x + y
}
```

Rust node scripts are synchronous functions. A node can declare local `.rs` helper files via `files`; including a `Cargo.toml` in `files` enables external crate dependencies through Cargo for that node, while nodes without helper/dependency files continue to compile directly with `rustc`. A `panic!` becomes a node failure with exception type `panic` and its message, and is routed through the error output pin when the catalog declares one. Compilation errors are reported during the compile phase (CLI exit code `1`); missing functions or type errors in the Rust wrapper are shown with compiler diagnostics. Each script is compiled into an app-side cache outside the project:

- `SABER_RUSTC` — compiler executable (default `rustc`)
- `SABER_RUST_CACHE` — cache directory (default `<system temp>/saber-foundry-rust-cache`)

**Data across language boundaries** is encoded with canonical protobuf messages derived dynamically from the node contract (no `.proto` files or `protoc` codegen in the project). Every script-node boundary — including same-language edges — serializes through canonical input/output payloads; `Value` uses the tagged dynamic value message (`null_value=1` true sentinel, `bool_value=2`, `int_value=3` as `sint64`, `float_value=4`, `string_value=5`, `list_value=6`, `map_value=7`, `bytes_value=8`). Structured error objects are not canonical data and cannot inhabit `Value`; `queue<T>` is an input-only capability handle, never serialized as a pin payload. The worker protocol is v6 (`protocol_version = 6` with request ids, node identity plus resolved script function name, full node contract metadata including exec names and output groups, an `event_component` flag, and queue-batch session frames), carried in a length-prefixed protobuf envelope over dedicated pipes on Unix (with a stdin/stdout fallback elsewhere), and worker stdout/stderr are forwarded to the host's stdout/stderr. Python and Rust pin types are validated against the shared type system when the catalog loads.

### Queues and event components

- **Queues** are Saber-native shared runtime resources configured as `queue<T>` in `.vars`. State is canonical data (`VecDeque<CanonicalValue>`), capacity, `closed`, revision, and FIFO order. Optional `language` (`python`/`rust`/omitted neutral) controls which script nodes may receive the handle and how the element type is presented (`queue<Value>` for Python, typed Rust queue for Rust; neutral queues are graph-level only). One draining script component per queue is enforced.
- `var` returns the live queue handle. `add_to_queue(queue, item)` coerces/validates the canonical item against the queue's actual element type and enqueues when not full/closed. Full or closed queues route a structured `Error` (`category: "invocation"`, `code: "queue.full"` / `"queue.closed"`, blame on the add node/queue pin, `details.job` carrying the rejected canonical item) to the error exec/data pins. `close_queue(queue)` marks the queue closed and continues on its exec output. `onFull` accepts only `"error"` (blocking `"wait"` is removed). `queue_pop`, `queue_wait`, `queue_add`, `activation`, `callable_runner`, `await`, callables, jobs, and persistent session/inbox machinery are retired.
- **Event components** are script nodes with a `queue<T>` input, any `emitsOn` output, or multiple exec pins (`execIn`/`execOut`). The drawn node instance is at most one live worker session per activation, keyed by `(activation_id, drawn_node_id)`.
  - The first exec-in starts a dedicated worker (`event_component = true`), drains every queue input pin atomically into `QueueBatch` items (validated/encoded via `NodePayloadSchema::encode_queue_item`) with `closed` flags, and sends a `COMMAND` frame with the exec-in ordinal/name plus regular encoded inputs. The triggering owner task waits for the component body to complete.
  - Later exec-ins to a live component drain queues again and send another `COMMAND` frame to the same worker without spawning a second instance; the signaling task is consumed and continues only along its own surrounding flow (no exec-out fires for a signal). If no instance is live (prior body completed/failed/cancelled), a later exec-in starts a fresh instance.
  - Component scripts use the v6 context ABI instead of ordinary positional inputs: Python `def name(ctx): ...` with `ctx.recv()`/`try_recv()`/`set_wakeup(cb)`/`emit(event, value)`/`emit_at(ordinal, value)`; Rust `fn name(ctx: &mut ComponentContext) -> Group0Outputs` with `ctx.recv()`/`try_recv()`/`set_wakeup`/`clear_wakeup`/`emit`/`emit_at`/`resolve_event`, `Command::{exec_in, exec_in_name, queues, inputs, args, queue, typed_queue, input, arg}`, and `QueueBatch::typed::<T>()`. Plain script nodes (single exec in/out, no queue input, no `emitsOn`) keep the one-shot positional ABI with `event_component = false`.
  - Worker `EVENT` frames name an exec-out ordinal/name and carry only the data outputs owned by that output group; the host validates ordinal/name/payload, atomically commits only that group's data outputs (last-committed values replace prior group values; other groups retain their values), and fires that exec-out's wire asynchronously. Emitting a repeated event replaces that group's values; per-emission payload tokens are out of scope. Reading a data output whose owning group has never fired fails with structured `boundary` / `output.missing` blaming the source node/pin.
  - `COMPLETE` fires exec-out 0 (default/end group) with group 0 data; error status routes to the node's error exec/data pins when present, otherwise fails the activation. Malformed `EVENT` frames/payloads are protocol/boundary errors. Cancel/close/timeout/failure/activation teardown hard-kills the session worker. A live component counts as an external wakeup source so the scheduler parks instead of reporting deadlock; closed sessions are removed.

Node tests in `.tests` work for Rust nodes too: `raises` expects type `"panic"` for panics, wrong input types surface as `TypeError`, and graph-node tests can cover inner graphs containing mixed Python/Rust nodes.

### Graph semantics

- Node titles are Excalidraw bound text on the node rectangle
- Exec pins are diamonds; data pins are circles
- Wires are Excalidraw arrows with bindings to pins
- `start` data output pins declare graph inputs, labelled `name: type`
- `return` data input pins declare graph outputs, labelled `name: type`; any graph may use `return`
- `literal` is a pure built-in node with an inline Python-literal text input
- `branch` routes exec flow using a boolean condition
- `sequence` runs its exec output branches one at a time to completion, in pin order
- `fork` / `join` run multithreaded branches (see Concurrency below)
- `fork`, `join`, and `sequence` have variable exec arity (minimum 2) configured from the right-hand panel
- `emit` / `listen` are typed signal portals declared in a `<graph>.signals` sidecar (see Signals below); legacy `event` name configs remain supported as single `payload: Value` signals
- Event portal configuration is stored in a standard bound Excalidraw text element using a `@saber-config:` prefix, never `customData`
- Free-floating `#` text elements are free-label comments
- Rectangles with a bound `#` title are visual area comments; the compiler ignores both comment styles

### Sidecar files (`.vars` and `.signals`)

Graph variables and signals live in JSON sidecars next to each `.excalidraw` graph. Missing sidecars mean the graph declares none; both files are versioned with `version: 1`.

**Schema versioning and migration:** `version` is optional and defaults to `1`. Loaders report `vars-version` / `signals-version` diagnostics for unsupported versions, and there is no automatic migration yet. Additive optional fields are backward compatible within version 1; breaking schema changes must bump the version and add an explicit migration path in the loaders.

**`<graph>.vars`** declares graph-scoped variables. There are two primary categories:

1. **Language agnostic** variables use canonical Saber types (`bool`, `int`, `float`, `string`, `bytes`, `Value`, `list<T>`, `map<string, T>`) or `queue<T>` queue variables. They can be passed to any node with a compatible pin type; neutral queue handles are graph-level operations only.
2. **Language specific** variables follow a language's typing rules. Python variables infer their canonical type from the initializer value (no explicit `type` needed) and Python queues must be `queue<Value>`. Rust variables require an explicit Rust type at declaration time (`i32`, `String`, `Vec<T>`, `HashMap<String, T>`, `queue<i64>`, etc.), which is mapped to the canonical pin/storage type.

```json
{
  "version": 1,
  "variables": [
    {
      "id": "v-jobs",
      "name": "jobs",
      "type": "queue<Value>",
      "initializer": { "kind": "queue", "capacity": 64, "onFull": "error" }
    },
    {
      "id": "v-count",
      "name": "count",
      "type": "int",
      "initializer": { "kind": "value", "value": 0 }
    },
    {
      "id": "v-py-state",
      "name": "py_state",
      "language": "python",
      "initializer": { "kind": "value", "value": { "items": [1, 2] } }
    },
    {
      "id": "v-rs-state",
      "name": "rs_state",
      "language": "rust",
      "type": "i32",
      "initializer": { "kind": "value", "value": 0 }
    }
  ]
}
```

- `id` is stable and unique; `name` is unique within the file and is what `var`/`var_set` node configs reference (`{"variable": "jobs"}`).
- `language` is omitted for language-agnostic variables, or `"python"` / `"rust"` for language-specific variables.
- Language-agnostic value variables declare a canonical `type` and `initializer.value` (JSON; `bytes` initializers use a UTF-8 string or an array of byte values). Queue variables require explicit `type: "queue<T>"` (bare `queue` is rejected), optional `language`, with `capacity` (positive integer, default `64`) and `onFull` (`"error"` only; `"wait"` is rejected).
- Python variables omit `type`; the canonical type is inferred from `initializer.value` (for example `0` → `int`, `"x"` → `string`, `[1, 2]` → `list<int>`, `{"a": 1}` → `map<string, int>`). If `type` is present it must match the inferred type (or be `"Value"`).
- Rust variables require `type` in Rust syntax. Supported mappings include integer types → `int`, float types → `float`, `String`/`&str` → `string`, `Vec<u8>` → `bytes`, `Vec<T>` → `list<T>`, and `HashMap<String, T>`/`BTreeMap<String, T>` → `map<string, T>`.
- Value variables are mutable shared state for the lifetime of one graph activation; they are instantiated per activation and are not persisted across runs. `var` reads the current value (a snapshot copy for mutable values); `var_set` replaces it and validates the value against the variable's canonical type. Queue variables are live handles mutated with `add_to_queue` and `close_queue` (`var_set` rejects queues).
- Queue state retains `capacity`, `closed`, `revision`, and FIFO item order; every successful add, drain, or close increments `revision`. Trace `queue_changed` details expose `state` (`empty`, `partial`, `full`, or `closed`), `length`, `revision`, `capacity`, and `onFull`.
- In the IDE, the left sidebar **Variables** panel groups variables into **Language specific** (Python, Rust) and **Language agnostic** sections. The **Variables** manager creates, renames (cascading `var`/`var_set` references), edits, and deletes variables. Type fields use searchable type pickers: language-agnostic variables support nested canonical `list<T>`/`map<string,T>`/`queue<T>` choices, Python variables have no type field (the type is inferred from Python-literal initial values such as `True`, `None`, strings, lists, and dicts), and Rust variables choose from the supported Rust primitive/container types with a canonical type preview. Referenced variables cannot be deleted; deleting the last variable removes the `.vars` file.

**`<graph>.signals`** declares typed signals:

```json
{
  "version": 1,
  "signals": [
    {
      "id": "sig-order-ready",
      "name": "order_ready",
      "passthrough": true,
      "outputs": [
        { "name": "order", "type": "int" },
        { "name": "ready", "type": "bool" }
      ]
    },
    { "id": "sig-ping", "name": "ping", "outputs": [] },
    { "id": "sig-legacy", "name": "legacy" }
  ]
}
```

- `id` is stable and written by `emit`/`listen` node configs (`@saber-config:{"signal":"sig-order-ready",...}`); the IDE displays the signal `name`.
- `outputs` is 0..N named typed outputs. Zero outputs is a pure notification. Omitting `outputs` preserves the legacy single `payload: Value` contract; legacy node configs with `{"event":"name"}` and no sidecar also remain valid as implicit single-payload signals.
- `passthrough` defaults to `false` (local to the registering graph). `true` makes the signal visible to the registering graph and all transitive descendant graph-node definitions. Local declarations shadow inherited signals with a `signal-shadowed` warning.
- Signal scope instances follow root graph activation instances and listeners are collected across active graph-node instance paths. Unresolved listeners stay inactive and unresolved emit nodes error only when executed.
- Listener activations are separate entrypoints from `start`: reading `start`-origin data in a listener or `listen`-origin data in a start activation raises a `dependency error`.

### Visual event-loop pattern

A typical queue/event-component graph creates a `queue<T>` variable in `.vars` and passes its `var` handle to an event-component script node's queue input. Producers call `add_to_queue(queue, item)` (and optionally `close_queue(queue)` when done), then trigger the component's exec-in (for example from a loop driven by explicit counter state). The first exec-in starts the component and drains queued items; later exec-ins signal the same live worker and drain any newly queued items. The component processes batches, consumes items internally or emits named exec-out events (`ctx.emit("event", ...)` / `ctx.emit_at(...)`), and returns to fire its default/end exec-out group. A component waiting in `ctx.recv()` counts as a live wakeup source until its activation ends or returns.

### Concurrency (multithreading)

Concurrency is a graph-runtime concern; node scripts stay ordinary synchronous functions and do not use language-specific thread APIs.

- **`fork`** has 1 exec input and 2+ exec outputs. It launches all output branches concurrently, labeled in pin order.
- **`join`** has 2+ exec inputs and 1 exec output. It waits until one token has arrived from each branch of the matching fork, then continues once.
- **`sequence`** has 1 exec input and 2+ exec outputs. It runs each output branch activation to completion before starting the next.
- `fork`, `join`, and `sequence` pin counts are editable in the node details panel; removing a pin disconnects its wires.
- **Signals**: `<graph>.signals` declares signals with stable `id`, display `name`, optional `passthrough` (default `false`), and `outputs` (0..N named typed outputs; omitted `outputs` means legacy single `payload: Value`). Zero outputs is a pure notification. Node configs store the signal id (or legacy `event` name) as standard Excalidraw text (`@saber-config:...`), never `customData`.
- **`emit`** has 1 exec input, 1 exec output, and one typed data input per declared signal output. All declared outputs are required (except legacy single `payload: Value` may be omitted as `None`); firing broadcasts to listeners in the active signal scope and continues. Invalid/missing payloads fail only when the emit node is reached.
- **`listen`** has no exec input, 1 exec output, and one typed data output per declared signal output. Each matching emission runs the listener path as an independent activation; listeners are roots for reachability and may return independently.
- Signal scope instances follow root graph activation instances. A `passthrough: true` declaration is visible to the registering graph and all transitive descendant graph-node definitions; `passthrough: false` stays local. Local declarations shadow inherited passthrough declarations with a `signal-shadowed` warning; conflicting declarations resolve toward the local graph.
- Unresolved signal references keep a graph runnable standalone: unresolved listeners stay inactive and unresolved emits error only if executed. Each active graph-node instance path contributes one listener target per matching signal.
- Emit listener dispatch is either `sequence` (listeners run one after another) or `parallel` (listeners run concurrently). The emitter continues after listener activations finish, and listener errors propagate after dispatch.
- Entry points are isolated: a listener activation reading data originating from `start`, or a start activation reading data from a `listen` node, raises a traced `dependency error` instead of falling back to a default.
- Fork branches run on a runtime worker pool when the graph contains script or graph nodes; builtin-only fork branches run on the cooperative inline scheduler. `SABER_THREADS` overrides worker count; the default is `max(2, min(32, cpu_count + 4))`.
- Rust nodes run in separate worker processes per call, so two Rust branches execute with native parallelism. Python nodes run in a pool of isolated worker processes, so branches can overlap across worker processes while each invocation still starts from fresh state.
- After `join`, both branches have completed and their data outputs are available to nodes on the parent path. Reading another active branch's data directly fails; merge concurrent branches with `join`.
- Data inherited by a branch from an enclosing scope is isolated: each branch gets a private copy on first read. Branches may mutate their own branch-local values (including those private copies) and later nodes in the same branch see those mutations; parent and sibling branches do not. Values produced in a branch are isolated when read after the join.
- `return` terminates the enclosing graph activation immediately, including from inside cycles, loops, and `sequence` branches, and even while parallel fork regions or branches are still active/unjoined. Outstanding fork branches are cancelled/abandoned as part of activation termination, remaining scheduled work in that activation is discarded, and no further nodes from it are scheduled. A listener activation is its own activation: `return` in a listener completes only that listener activation, not sibling or parent/root activations.
- The first unhandled failure in any branch fails the run fast. Already-running node calls are allowed to settle and their results discarded, queued work is cancelled, and downstream nodes are not executed; run deadlines and external cancellation hard-kill worker processes.
- A fork with a branch that never reaches its join fails with an incomplete-parallel-region runtime error instead of hanging.
- Event portals are immediate static fan-out; queues, event components, and graph variables are described below.
- Execution contexts are activation/iteration scoped: fork branches, sequence branches, and loop iterations own isolated value frames. Loop iterations inherit a lazy snapshot of previous values with copy-on-read isolation for mutable data; pure caches are scoped per context and invalidated by value versions.


### Queues, event components, and graph variables

- Graph variables live in a sidecar `<graph>.vars` JSON file next to `<graph>.excalidraw`; missing `.vars` means no graph variables. Variables are language agnostic (canonical value types or `queue<T>`) or language specific (Python inferred types / `queue<Value>`, Rust explicit types / `queue<T>`), and are instantiated once per graph instance/activation. Malformed `.vars` files and missing/unknown variable references are reported as canvas diagnostics.
- `var` is a pure reference node returning the live queue handle or current value of a variable; its output pin is labeled with the variable name. `var_set` is an exec node that replaces a value variable's current value (type-checked against the variable's canonical type) and exposes the updated value on its typed output pin; it rejects queue variables. Queue variables are mutated with `add_to_queue` and `close_queue`.
- `add_to_queue(queue, item)` validates/coerces the item against the queue's actual element type, appends it to the FIFO when not full/closed, and continues on its normal exec output. Full or closed queues route a structured `Error` (`category: "invocation"`, `code: "queue.full"` / `"queue.closed"`, blame on the node/queue pin, `details.job` with the rejected canonical item) to the error exec/data pins. `close_queue(queue)` marks the queue closed and continues; draining still drains remaining items and reports `closed` so a component can decide to exit.
- Queue handles are input-only script capabilities (`queue<T>`); neutral queues are graph-level operations only, and language-configured queues may only enter script nodes of the same language. Outputs cannot be `queue<T>`. One consuming script component per queue is enforced.
- Event-component script nodes use a dedicated live worker session keyed by `(activation_id, drawn node id)`. The first exec-in starts the worker and drains all queue inputs atomically into batches delivered in a `COMMAND` frame (exec-in ordinal/name, drained canonical items + closed flags, and regular encoded inputs). Later exec-ins to the live component send another `COMMAND` and are consumed without emitting an exec-out; if the body has ended/failed, a later exec-in starts a fresh instance.
- Component scripts receive a context capability (Python `ctx`, Rust `&mut ComponentContext`) with `recv`/`try_recv`/`set_wakeup` and `emit`/`emit_at`. A worker `EVENT` frame carries only the data outputs owned by the named exec-out group (`emitsOn` or default group 0); the host validates the frame and commits only that group, retains all other outputs' last values, and fires that exec-out asynchronously. Repeated emissions replace that group's values. Reading a never-fired output group fails with structured `boundary` / `output.missing` blaming the source node/pin.
- A normal component body return fires exec-out 0 with group 0 outputs and closes the session; an error return routes to the node's error exec/data pins when declared, else fails the activation. Malformed event frames/payloads are protocol/boundary errors. Cancellation, timeout, activation return/failure, and teardown hard-kill live session workers; live sessions count as external wakeup sources for idle/deadlock parking, while closed sessions do not.
- `queue_pop`, `queue_wait`, `queue_add`, `activation`, `callable_runner`, `await`, callable references/frozen inputs, and callable/job resources are removed. `break_tuple` remains a general pure unpacking builtin.
- Arbitrary exec cycles are allowed. `return` terminates the enclosing graph activation/cycle/loop immediately, including while an unjoined fork region is active; outstanding fork branches and live component sessions are cancelled/torn down.

### Choosing between signals, queues, and graph variables

- **Portal signals (`emit`/`listen`)** are immediate, unbuffered fan-out. Firing waits for the matching listeners in the active signal scope to finish (sequentially or in parallel) before the emitter continues. Listeners are separate entrypoints with cross-entrypoint data isolation. Use signals for notifications and in-process events where every currently registered listener should react immediately; use `passthrough: true` to make a signal visible to descendant graph-node definitions.
- **Queues and event components (`queue<T>`, `add_to_queue`, `close_queue`, event script nodes)** are buffered, decoupled work and long-lived event-driven handlers. Producers enqueue canonical items and trigger exec-ins; the component drains batches FIFO, handles them internally or emits named exec-out events, and returns to end. Use typed queues (`queue<T>`, catalog nominal records, or `queue<Value>` for dynamic Python payloads) for work queues, UI/event loops, and asynchronous results.
- **Graph variables (`.vars`)** are shared mutable state for one graph activation, not an event channel. Use `var`/`var_set` for values (counters, accumulators, configuration) and `var` plus queue builtins for queue handles. Pair variables/queues with explicit exec triggers when a component needs to wake.

### Queue and event-component defaults and errors

- **Input defaults:** catalog input pins may declare a `default` value. Defaults are validated and canonicalized when the catalog loads and again during binding: only input pins may declare defaults, resource-typed pins (`queue<T>`) cannot have defaults, and an explicit `null` default is valid only for `Value`. JSON bytes defaults use the documented UTF-8 string or `0..255` byte-array forms; numeric `float` defaults are coerced to `float`; list/map/`Value` defaults follow the same canonical value rules as runtime payloads. Defaults are used when an input has no wire, are freshly snapshotted per read, and can be omitted in `.tests` cases.
- **Structured errors:** error pins take structured `Error` per Frozen Semantics 1.3. `add_to_queue` full/closed errors use `category: "invocation"`, `code: "queue.full"`/`"queue.closed"`, and `details.job` containing the rejected canonical item. Event-component `COMPLETE` errors route to the error pin when present (otherwise fail the activation); invalid event frames/payloads produce protocol/boundary errors; never-fired output groups produce `boundary` / `output.missing` blaming the source node/pin.
- **Cancellation and ownership:** run budgets, timeouts, and cancellation are shared with child graph/listener activations; activation return, failure, cancellation, or timeout tears down live component workers. In-flight plain worker calls settle on sibling failure and are hard-killed on run deadlines or external cancellation.

### Graph comments

Comments are standard Excalidraw elements and never affect compilation:

- **Free comment:** an unbound text element whose text starts with `#`. It renders as an editable, draggable note anywhere on the canvas.
- **Area comment:** a rectangle with a bound title text starting with `#`. It renders behind the graph as a tinted region with a title and can enclose nodes without becoming a graph node.

Create comments with `c` (free comment at cursor) and `Shift+C` (area around the current selection), or via the `a` insert menu entries **Add note here** / **Add area comment**. Double-click a comment to edit it, drag its title or corner grip to move it, use the corner handle on an area to resize it, and hover to reveal the delete button. Select a comment to edit its stroke/background colors in the right-hand panel; area comments can also enable **Stick nodes** so dragging the area moves nodes centered inside it. Area comments render beneath graph nodes and edges. The compiler extractor ignores comment areas and `#` labels.

## Running graphs from the CLI

```bash
saber run examples/reference.excalidraw
saber run graph.excalidraw --input x=21 --input name=Alice
saber run graph.excalidraw --input x=21 --json
saber check graph.excalidraw
saber check graph.excalidraw --json
saber check-node path/to/.saber --node add --json
saber builtins
saber builtins --json
```

- The stateless engine in `crates/saber-runtime/` compiles/invokes only the current node through the canonical protobuf node boundary, executes Python nodes in fresh namespaces per invocation, and supports explicit graph variables, typed queues/event components, fork/join, cycles, budgets/cancellation, and signal emit/listen built-ins
- Exec inputs accept multiple incoming wires so cycles/back-edges can reuse an entry node; exec outputs remain single-connection
- `--input NAME=VALUE` is repeatable; values use Python literal syntax with a raw-string fallback
- Graph inputs are the `start` data output labels
- Graph outputs are the `return` data input labels
- `--json` emits one JSON document with `ok`, `outputs`, captured `stdout`/`stderr`, `diagnostics`, `error`, execution `records`, and total graph `durationMs`; each record includes `sequence`, `context`, `durationMs`, canonical inputs/outputs, and any error. Human (non-`--json`, non-`--trace-jsonl`) runs print `Execution time: <ms> ms` to stderr so stdout output stays machine-readable; graph execution also reports its duration on failure.
- `saber check GRAPH` loads/binds the graph and preflight-compiles every reachable script node without executing it, recursing through graph-node subgraphs. Python preflight syntax-compiles the node script and declared `.py` helpers without executing top-level code; Rust preflight builds the node artifact into the normal cache. `--json` emits a machine-readable report.
- `saber check-node CATALOG --node NAME [--json]` validates one catalog entry and preflight-compiles its node (including declared `files` helpers and Rust Cargo dependencies) without loading sibling nodes or executing node code. The IDE uses this backend compiler path for project-wide compile diagnostics.
- `saber run --preflight` runs the same preflight pass before execution and aborts with compile-phase errors before any graph node side effects if preflight fails.
- `saber builtins` lists the compiler-provided built-in primitive catalog (40 floor intrinsics from shared `schema/intrinsics.json`); `--json` emits `{ "version", "semanticsVersion", "nodes": { "<intrinsic>": { "kind": "primitive", "intrinsic", "exec", "inputs", "outputs", "typeParams", "typeConstraints", "partial", "effects", "abstract": false } } }`.
- `saber run` also accepts `--max-steps N` (fail with `step limit exceeded` after N node/activation steps) and `--timeout SECONDS` (run deadline). `--trace-jsonl` streams structured execution trace events (run/node lifecycle, edge/data delivery, variable, queue, activation suspend/resume, fork/join, loop-iteration, and runtime warnings) to stderr. On run deadlines or cancellation, in-flight worker processes are hard-killed and replaced lazily.
- `--trace-jsonl` writes newline-delimited trace event JSON to stderr while the graph runs; node stdout/stderr remain captured in the final `--json` report or stdout output as usual.
- Exit codes: `0` success, `1` compile/usage/input error, `2` runtime error
- Runtime failures include the failing node and the user-code traceback on stderr (and in `error.traceback` in `--json` mode)

## Nodewise unit tests

Tests live in `.tests` beside the `.saber` catalog:

```json
{
  "nodes": {
    "add": [
      {
        "name": "adds two ints",
        "inputs": { "x": 2, "y": 3 },
        "outputs": { "sum": 5 }
      },
      {
        "name": "rejects bad input",
        "inputs": { "x": "2", "y": 3 },
        "raises": {
          "type": "TypeError",
          "messageContains": "unsupported"
        }
      }
    ]
  }
}
```

Case expectations are exactly one of:

- `outputs`: expected normal output values keyed by output pin name
- `raises`: exception type name or `{ "type": ..., "messageContains": ... }`
- `error`: error-pin failure expectation for nodes with an `error` output (`{ "messageContains": ... }` or a substring)

Comparison is strict (`True` is not `1`). Graph nodes are tested through their start/return interface; script nodes call the named function directly. Each node suite runs in an isolated worker process with a timeout.

Run suites from the CLI (`--root` defaults to the current directory):

```bash
saber test
saber test --root examples
saber test --node add --json
saber test --timeout 10 --json
```

`saber test` exits nonzero if any suite fails or errors. In the IDE, select a node and use the **Tests** section in Node Details to add/edit/run cases; failing nodes are highlighted orange on the canvas. Test results are session state (not persisted into graph/catalog files) and are invalidated when tests are edited.

## Development tests

```bash
cargo test --workspace
```

Compiler tests are Rust unit/integration tests under `crates/`; they use frozen fixtures under `tests/fixtures/` so the `examples/` directory can remain a local playground. IDE tests and fixtures live in the separate IDE repository.

## Frozen semantics implementation status

[Frozen Semantics](Documentation/Language%20Design/Frozen%20Semantics.md) is authoritative where older design notes differ.

See [Frozen Semantics Implementation Sprint](Documentation/Frozen%20Semantics%20Implementation%20Sprint.md) for the sprint report and [Implementation Inventory](Documentation/Implementation%20Inventory.md) for pragmatic shortcuts, module placement, and improvement candidates.

- **Implemented:** `Value` replaces `any` (nominal prelude enum; shared type-system schema; CLI/catalogs/workers/fixtures migrated); canonical floor semantics and `Value` wire encoding with worker protocol v6 (event-component flag, queue batches, `COMMAND`/`EVENT`/`COMPLETE` session frames); `.saber` catalog schema v1 (version policy, strict unknown fields, `types` nominal declarations/wire shapes, primitive declarations validated against the built-in intrinsic catalog, node `typeParams`/`effects`/exec names/`emitsOn`/pin `valueClass` metadata, `queue<T>` input capabilities); `saber builtins`; `return` semantics (immediate activation termination with active forks and live component sessions cancelled/torn down; listener isolation); structured runtime `Error` model, typed `Error` error pins, pure failure short-circuit routing, absent-vs-`null` input handling; nominal/record/enum/`Error`/`Result` payload encoding across Rust and Python workers; in-process floor primitive execution; static generic monomorphization with compile-time inference diagnostics and concrete specialized contracts; value-class ownership verifier (fan-out, fork capture, join/branch crossing, variables, loop back-edges, return escapes); typed `queue<T>` runtime with `add_to_queue`/`close_queue` and live event-component sessions for Python and Rust (queue drain, named output groups, teardown); executable floor-semantics conformance suite in `tests/conformance/`. See [Queues and Event Components](Documentation/Queues%20and%20Event%20Components.md) for the authoritative queue/event model.
- **Pending / additive:** formal interfaces (reserved extension); deeper effect enforcement/capabilities beyond declaration validation/pure-only optimization safety; fire-and-forget persistent operations; graph persistent nodes; graph input defaults; deeper generic script providers/cross-catalog nominal libraries. IDE parity is complete except the deferred items listed in [IDE Parity Plan](Documentation/IDE%20Parity%20Plan.md) (type-ahead pin type picker, graph/abstract-script node tests, structured check output modal, Run report viewer, manual GUI verification, shared compiler/IDE validation corpus).

## Known V1 limitations

- Node languages are Python and Rust; other languages are not supported yet
- Fragment merging runs during backend compile/test operations, not on plain project open; merged `.saber` files are rewritten with normalized JSON formatting
- Rust workers currently require POSIX descriptor passing (Linux/macOS); Windows Rust node transport is a follow-up
- Multithreading uses binary `fork`/`join` with an explicit single-owner scheduler and branch-local scopes; waits suspend cooperatively, but external async event sources/timers are not implemented yet
- Rust scripts are single-file synchronous functions; separate Rust `mod` files and async functions are not supported
- Protobuf messages are auto-generated from the scalar/collection type grammar; user-authored `.proto` message types are not yet supported
- Tests are declarative input/output/error cases (no native pytest sidecars)
- Orthogonal wire routing is deterministic but not obstacle-avoiding
- Inner-graph editing is available as nested overlays; editing a graph node's catalog contract itself still happens through the catalog/node dialogs
- Undo/redo covers the open graph document; filesystem/catalog operations and test-file edits are not in the graph undo stack
