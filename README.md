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
- Node metadata: `displayName` (optional UI label), `function` (optional script entry-point function; script nodes only), `typeParams`, `typeConstraints`, `effects` (dot-namespaced labels; pure `exec 0/0` nodes must declare none), `invocation` (`stateless` default; `persistent` script nodes with `exec {in: 1, out: 1}` opt into a long-lived serialized session — see below), and pin `valueClass` (`copy`, `immutable`, `shared`, `affine`, `linear`, validated against the pin type). Error pins are typed `Error` per Frozen Semantics 1.3; legacy `"string"` error pins in existing catalogs are accepted and normalized to `Error`.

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

**Data across language boundaries** is encoded with canonical protobuf messages derived dynamically from the node contract (no `.proto` files or `protoc` codegen in the project). Every script-node boundary — including same-language edges — serializes through canonical input/output payloads; `Value` uses the tagged dynamic value message (`null_value=1` true sentinel, `bool_value=2`, `int_value=3` as `sint64`, `float_value=4`, `string_value=5`, `list_value=6`, `map_value=7`, `bytes_value=8`). Resources and structured error objects are not canonical data and cannot inhabit `Value`. The worker protocol is v5 (`protocol_version = 5` with request ids, node identity plus resolved script function name, full node contract metadata, an invocation mode, and bidirectional session frames for persistent nodes), carried in a length-prefixed protobuf envelope over dedicated pipes on Unix (with a stdin/stdout fallback elsewhere), and worker stdout/stderr are forwarded to the host's stdout/stderr. Python and Rust pin types are validated against the shared type system when the catalog loads.

### Persistent invocation sessions

Nodes are stateless by default. A **script** node with `"invocation": "persistent"` and `exec { "in": 1, "out": 1 }` opts into the locked persistent ABI (Frozen Semantics 1.3; graph nodes cannot be persistent):

- The script function takes an extra leading `inbox` parameter: Python `def server(inbox, op, value): ...`; Rust `fn server(inbox: &mut Inbox, op: String, value: i64) -> ...`.
- The first exec trigger in an activation scope starts the node body with that trigger's inputs in a dedicated long-lived worker session and owns it; when the body returns, the session closes and that activation completes with the body's outputs.
- Later triggers in the same scope (including sibling fork branches) snapshot their inputs and enqueue FIFO messages to the live session; each triggering activation suspends until that message is answered. Nested graph activations get their own session.
- `inbox.recv()` blocks the node's loop thread until the next message; `inbox.try_recv()` polls; `inbox.set_wakeup(callback)` signals an external event loop from the worker I/O thread. A message exposes `id`, `op` (the canonical value of an input pin named `op`, else null), `inputs` by pin name, and `args` in pin order. `msg.reply(...)` (Rust: `IntoOutputs` for values/tuples up to arity 8; typed access via `msg.input::<T>("name")`/`msg.arg::<T>(i)`) completes the triggering activation; `msg.fail(message)` routes a catchable `handler.error` to that trigger's error pin while the session stays alive.
- An exception/panic escaping the body is fatal: the session closes and the owner plus waiting triggers fail. Triggers after closure fail with catchable `session.closed`. Scope return/failure/cancel/timeout hard-kills the session worker.
- A live session counts as an external wakeup source, so the scheduler parks instead of reporting deadlock while work is suspended on it.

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

1. **Language agnostic** variables use canonical Saber types (`bool`, `int`, `float`, `string`, `bytes`, `Value`, `list<T>`, `map<string, T>`) or the `queue` resource type. They can be passed to any node with a compatible pin type.
2. **Language specific** variables follow a language's typing rules. Python variables infer their canonical type from the initializer value (no explicit `type` needed). Rust variables require an explicit Rust type at declaration time (`i32`, `String`, `Vec<T>`, `HashMap<String, T>`, etc.), which is mapped to the canonical pin type.

```json
{
  "version": 1,
  "variables": [
    {
      "id": "v-jobs",
      "name": "jobs",
      "type": "queue",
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
- Language-agnostic value variables declare a canonical `type` and `initializer.value` (JSON; `bytes` initializers use a UTF-8 string or an array of byte values). Queue variables keep `type: "queue"` with `capacity` (positive integer, default `64`) and `onFull` (`"error"` default or `"wait"`).
- Python variables omit `type`; the canonical type is inferred from `initializer.value` (for example `0` → `int`, `"x"` → `string`, `[1, 2]` → `list<int>`, `{"a": 1}` → `map<string, int>`). If `type` is present it must match the inferred type (or be `"Value"`).
- Rust variables require `type` in Rust syntax. Supported mappings include integer types → `int`, float types → `float`, `String`/`&str` → `string`, `Vec<u8>` → `bytes`, `Vec<T>` → `list<T>`, and `HashMap<String, T>`/`BTreeMap<String, T>` → `map<string, T>`.
- Value variables are mutable shared state for the lifetime of one graph activation; they are instantiated per activation and are not persisted across runs. `var` reads the current value (a snapshot copy for mutable values); `var_set` replaces it and validates the value against the variable's canonical type. Queue variables are live handles mutated with queue nodes.
- Queue state is an atomic snapshot `(state, length, revision)` where `state` is `empty`, `partial`, `full`, or `closed`; every add, pop, close, or dead-item prune increments `revision`.
- In the IDE, the left sidebar **Variables** panel groups variables into **Language specific** (Python, Rust) and **Language agnostic** sections. The **Variables** manager creates, renames (cascading `var`/`var_set` references), edits, and deletes variables. Type fields use searchable type pickers: language-agnostic variables support nested canonical `list<T>`/`map<string,T>`/`queue` choices, Python variables have no type field (the type is inferred from Python-literal initial values such as `True`, `None`, strings, lists, and dicts), and Rust variables choose from the supported Rust primitive/container types with a canonical type preview. Referenced variables cannot be deleted; deleting the last variable removes the `.vars` file.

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

A typical queue/event loop graph combines: `start` -> `fork`; one branch creates a queue variable handle with `var` and feeds a producer loop (`queue_add` -> `await` -> `queue_close` -> `join`); the other branch enters an `activation` gate. `activation` `run` -> `queue_pop` -> `callable_runner` -> back to `activation`; `wait` -> `queue_wait` -> `activation`; `exit` -> `return/join`. Expose the worker node's `callable_ref` and pass it to `queue_add`; `await` receives the returned job handle and unpacks the ordered result list with `break_tuple` when multiple outputs are needed. Close the queue on the producer branch so the activation `exit` path can drain and finish.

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
- Event portals are immediate static fan-out; queues, callables, and cooperative wait nodes are described below.
- Execution contexts are activation/iteration scoped: fork branches, sequence branches, and loop iterations own isolated value frames. Loop iterations inherit a lazy snapshot of previous values with copy-on-read isolation for mutable data; pure caches are scoped per context and invalidated by value versions.


### Event queue, callables, and graph variables

- Graph variables live in a sidecar `<graph>.vars` JSON file next to `<graph>.excalidraw`; missing `.vars` means no graph variables. Variables are either language agnostic (canonical value types or `queue`) or language specific (Python inferred types, Rust explicit types), and are instantiated once per graph instance/activation. The left sidebar **Variables** panel lists variables by category/language, and the **Variables** manager creates, renames (cascading `var`/`var_set` references), edits, and deletes them. Deleting a variable still referenced by a `var` or `var_set` node is blocked; deleting the last variable removes the `.vars` file. Malformed `.vars` files and missing/unknown variable references are reported as canvas diagnostics.
- `var` is a pure reference node returning the live queue handle or current value of a variable; its output pin is labeled with the variable name. `var_set` is an exec node that replaces a value variable's current value (type-checked against the variable's canonical type) and exposes the updated value on its typed output pin, also labeled with the variable name. Queue variables are mutated with `queue_add`, `queue_pop`, `queue_close`, `queue_wait`, and `activation` instead. Legacy graphs using the older `value` pin label and graphs without a `var_set` output pin remain loadable and are normalized on IDE import/save.
- `queue_add(queue, callable)` snapshots callable inputs when the callable is frozen (default), enqueues the job, and returns a single-consumer `job` handle. Full/closed/snapshot-failure routes to the error exec output and exposes the failure reason on the `error` data output. With `onFull: "wait"`, a full queue suspends the activation cooperatively until a `pop` frees space. Unfrozen callables evaluate inputs when run in the still-live owner scope.
- `queue_pop(queue)` atomically removes the first live job or routes empty queues to the error exec output with the reason on the `error` data output. Multiple independent `queue_pop`/`callable_runner` loops may consume from the same queue; each job is delivered exactly once.
- Queue state is revisioned: every successful add, pop, close, or dead-owner prune bumps `revision`. Snapshots expose the atomic `state` (`empty`, `partial`, `full`, or `closed`), `length`, and `revision`. `queue_wait(queue)` suspends until work or closure and emits those outputs; `activation(queue)` emits them alongside its `run`, `wait`, and `exit` exec outputs.
- `callable_runner(callable)` invokes a popped callable job (a single script/graph node computation) in a fresh activation, resolves the job with its ordered list of declared outputs, and continues the loop.
- `await(job)` is the only legal consumer of a job handle; it outputs a structured result (ordered list of callable outputs) on success and routes failure to its error exec output. A job may be awaited at most once; static validation rejects job fan-out and non-`await` consumers, and runtime rejects dynamic double-await. `break_tuple` unpacks structured results into ordered outputs.
- Resource handle types (`queue`, `callable`, `job`) are allowed on graph-node interfaces but rejected on script/protobuf boundaries; the runtime also blocks passing opaque handles into or out of script nodes.
- Any script/graph node can enable **Expose callable reference** in the node panel, adding a `callable_ref` output pin; the **Frozen inputs** toggle controls snapshot timing.
- Arbitrary exec cycles are allowed. `return` terminates the enclosing graph activation/cycle/loop immediately, including while an unjoined fork region is active; outstanding fork branches are cancelled/abandoned.
- `queue_wait`, `queue_add` backpressure, and `await` suspend cooperatively: the activation is parked and its scheduler worker/task slot is freed until a queue/job wakeup resumes it. Deadlock is reported when suspended activations remain with no runnable work.

### Choosing between signals, queues/callables, and graph variables

- **Portal signals (`emit`/`listen`)** are immediate, unbuffered fan-out. Firing waits for the matching listeners in the active signal scope to finish (sequentially or in parallel) before the emitter continues. Listeners are separate entrypoints with cross-entrypoint data isolation. Use signals for notifications and in-process events where every currently registered listener should react immediately; use `passthrough: true` to make a signal visible to descendant graph-node definitions. Signal payloads use canonical runtime values across nested graph/listener activations.
- **Queues and callables (`queue_add`/`queue_pop`/`callable_runner`/`await`)** are buffered, decoupled work. Producers enqueue callable jobs and receive `job` handles; consumers pop and run jobs, and `await` retrieves ordered results. Queues support capacity/backpressure (`onFull: "wait"`), revisioned state, and multiple independent runners. Use them for work queues, event loops, and asynchronous job results.
- **Graph variables (`.vars`)** are shared mutable state for one graph activation, not an event channel. Use `var`/`var_set` for values (counters, accumulators, configuration) and `var` plus queue nodes for queue handles. Pair variables with queues or signals when other nodes need to be woken or notified; values are not persisted across runs.

### Callable lifecycle and structured results

- **Exposing a callable:** enable **Expose callable reference** on a script or graph node (`expose_reference: true` in node config). This adds a `callable_ref` output pin that can be passed to `queue_add`. The callable target is a single script or graph node; wrap multi-node work in a graph node.
- **Frozen inputs (default):** with `frozen: true` (the default), `queue_add` snapshots the target node's inputs at enqueue time. Mutable values are deep-copied, while opaque handles are shared. Later changes to the producer's values do not affect the queued job.
- **Unfrozen inputs:** with `frozen: false`, `queue_add` does not snapshot inputs. When `callable_runner` runs the job, it evaluates the target node's inputs in the owner runtime's still-live scope. Concurrent mutation of owner values can therefore be observed; do not rely on deterministic values when producers and consumers run in parallel.
- **Input defaults:** catalog input pins may declare a `default` value. Defaults are validated and canonicalized when the catalog loads and again during binding: only input pins may declare defaults, resource-typed pins (`queue`, `callable`, `job`) cannot have defaults, and an explicit `null` default is valid only for `Value`. JSON bytes defaults use the documented UTF-8 string or `0..255` byte-array forms; numeric `float` defaults are coerced to `float`; list/map/`Value` defaults follow the same canonical value rules as runtime payloads. Defaults are used when an input has no wire (including callable snapshots), are freshly snapshotted per read, and can be omitted in `.tests` cases.
- **Ownership and cancellation:** a queued callable retains a reference to its owner runtime. If the owner runtime is no longer alive when a runner picks up the job, the runner resolves the job with an `owner graph is no longer alive` error. Dead-owner jobs are currently pruned lazily during queue operations. Run budgets, timeouts, and cancellation are shared with child graph/listener runtimes; cancellation stops scheduling and discards results completed after cancellation; in-flight worker calls settle on sibling failure and are hard-killed on run deadlines or external cancellation.
- **Structured results:** `callable_runner` resolves a job with the ordered list of the target's declared outputs (a single output is still a one-element list). `await` exposes that list as `result: Value` on success, or routes failure to its error exec output. Error pins take structured `Error` per Frozen Semantics 1.3; built-in error pins (`await`, `queue_add`, `queue_pop`, graph nodes) are typed `Error` and failing nodes deliver the structured `Error` record to them. A job may be awaited at most once. `break_tuple` unpacks the ordered list into its output pins; it errors if fewer values are present than pins and ignores extra values.
- **Callable errors:** exceptions raised by a callable are captured on the job by `callable_runner`, which records the error and continues the runner loop. The error surfaces when the job is awaited; unawaited job errors do not terminate the runner loop.
- **Graph-node callables:** each invocation of a graph node as a callable creates a fresh runtime/activation, so that graph's variables and queues are instantiated per invocation. Lifecycle tests for this behavior remain deferred.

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

- The stateless engine in `crates/saber-runtime/` compiles/invokes only the current node through the canonical protobuf node boundary, executes Python nodes in fresh namespaces per invocation, and supports explicit graph variables, queues/callables/await, fork/join, cycles, budgets/cancellation, and signal emit/listen built-ins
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

- **Implemented:** `Value` replaces `any` (nominal prelude enum; shared type-system schema v2; CLI/catalogs/workers/fixtures migrated); canonical floor semantics 1.2 and `Value` wire encoding with worker protocol v4; `.saber` catalog schema v1 (version policy, strict unknown fields, `types` nominal declarations/wire shapes, primitive declarations validated against the built-in intrinsic catalog, node `typeParams`/`effects`/`invocation`/pin `valueClass` metadata); `saber builtins`; `return` semantics 1.5 (immediate activation termination with active forks cancelled/abandoned; listener isolation); structured runtime `Error` model, typed `Error` error pins, pure failure short-circuit routing, absent-vs-`null` input handling; nominal/record/enum/`Error`/`Result` payload encoding across Rust and Python workers; in-process floor primitive execution; static generic monomorphization with compile-time inference diagnostics and concrete specialized contracts; value-class ownership verifier (fan-out, fork capture, join/branch crossing, variables, loop back-edges, return escapes); persistent invocation sessions for Python and Rust (worker protocol v4, inbox/message ABI, scheduler parking, teardown); executable floor-semantics conformance suite in `tests/conformance/`. IDE is aligned with schema v2 (`Value`), catalog schema v1, the built-in intrinsic catalog (`saber builtins`), persistent/primitive authoring, and structured diagnostics/test output (see [IDE Parity Plan](Documentation/IDE%20Parity%20Plan.md)).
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
