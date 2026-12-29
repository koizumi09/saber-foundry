# Queues and Event Components

> **Status:** Frozen design decisions and implemented model for queues and long-lived script components (implemented in `saber-foundry` `f957fb9`/`e6c1e6a`, `saber-ide` `02bd32e`/`bdf631c`, `saber-schema` `456eb9d`).
> **Date:** 2026-12-29
> **Repos:** `saber-foundry`, `saber-ide`, `saber-schema`
> **Supersedes:** persistent invocation metadata/session inbox ABI, callable/job queue machinery, queue pop/wait/activation builtins, and the script/queue resource boundary for queues.
> **Related:** [Frozen Semantics](Language%20Design/Frozen%20Semantics.md) · [Implementation Inventory](Implementation%20Inventory.md)

This document records the replacement model agreed for queues and long-lived event-driven
nodes. It intentionally does not preserve reverse compatibility with the old
stateless/persistent toggle or callable-job queue machinery.

## 1. Node lifetime and instance identity

- There is no `persistent`/`stateless` invocation toggle and no `"invocation"` node
  metadata. Persistence is not a node contract mode.
- The drawn node instance in a graph is the process/component identity within an
  activation; the catalog definition is not the identity.
- One drawn node instance is at most one live component per activation. Independent
  parallel instances are expressed by drawing separate nodes.
- First exec-in reaching a dead instance starts it. Exec-in reaching a live event
  component signals/wakes it rather than spawning a hidden second instance.
- When a component body returns, fails, or exits, it dies. A later exec-in starts a
  fresh instance.
- Component lifetime is bounded by its activation. Activation return, failure,
  cancellation, or timeout tears down live components and their workers.

## 2. Queues

- Queues are **Saber-native** resources owned by the orchestrator/runtime. They store
  immutable canonical Saber values with copy-on-write semantics.
- A queue is configured with a canonical element type `T` as `queue<T>`.
- A queue may optionally be configured with a language (`python`, `rust`, or future
  registered languages). The language config controls:
  - which script nodes may receive the queue handle: only nodes of that language;
  - how declared element types are parsed/presented to that language:
    - unconfigured / Saber-neutral: canonical `T`; graph-level operations only, not
      passed into script nodes;
    - `python`: dynamic presentation via canonical `Value`; declarations use
      `queue<Value>`;
    - `rust`: the type expression inside `queue<...>` is a Rust type `T` mapped to its
      canonical storage type; Rust script nodes receive owned typed `T` values (or
      `SaberValue` for `Value`).
- Canonical values are stored literally; language configuration affects type
  parsing/presentation and script capability access, not storage.
- Multi-value queue items use a single canonical value type: a catalog nominal record
  for typed product items, or `Value` (typically a map/list tree) for dynamic payloads.
  No positional tuple type is introduced initially.
- Queue state retains `capacity`, `closed`, `revision`, and FIFO semantic ordering.
- Queues are data buffers, not callable-job schedulers. One queue item can represent a
  job/batch payload, but the queue itself only stores canonical data.
- One consuming component per queue is the initial model. Producers may be many;
  drains are owned by one persistent component. Passing the same queue handle to
  multiple draining script components is rejected.
- Drain semantics:
  - Exec-in to a component drains configured queue input(s) until currently empty.
  - Items are removed atomically one at a time as consumed; unprocessed items remain in
    the queue if the component fails/cancels mid-drain.
  - A consumed item is never automatically requeued; the in-flight item is lost/failed
    with the component activation on failure.
  - “Currently empty” is distinct from “producer done”; `closed` marks producer
    completion.
- `close_queue` marks a queue closed. `add_to_queue` on a closed queue fails. Draining
  drains remaining items and reports `closed` so a component can decide to exit.

## 3. Queue nodes

- `add_to_queue(queue, item)`:
  - enqueues one canonical item matching the queue's element type;
  - one exec-out fires immediately after successful enqueue;
  - one exec-error pin fires on failure (full or closed); the structured `Error`
    carries `category: "invocation"`, code `queue.full`/`queue.closed`, and the
    rejected item in `details.job` (canonical data);
  - no job handle, no await completion, no return-address continuation;
  - full behavior for v1 is error only; blocking `onFull: "wait"` is removed.
- `close_queue(queue)` marks the queue closed and continues on its exec-out.
- Batch wakeup “every N additions” is **not** part of `add_to_queue`. It is expressed
  externally with explicit graph state/counter nodes and a wake call/exec connection.
- `queue_pop`, `queue_wait`, `activation`, old callable `queue_add`, `callable_runner`,
  `await`, callable references, callable/job resources, and old persistent-session
  inbox/reply machinery are removed. `var` still returns the live queue handle.

## 4. Event components and exec/data pin groups

- Script node contracts expand to support multiple exec pins and explicit ownership of
  data output pins by exec output pins.
- Contract representation:
  - `exec` retains `{ "in": n, "out": m }` counts;
  - optional `"execIn": [names...]` and `"execOut": [names...]` name exec pins
    (lengths must match counts; unique identifiers);
  - a data output pin may declare `"emitsOn": "<execOutName>"` or an explicit exec
    output index. Each data output belongs to at most one exec output. Data outputs
    without `emitsOn` belong to the node's default/legacy output group (exec output 0).
- Exec wires stay ordinary exec wires; there is no special event-wire type.
- When an exec output fires:
  - only the data outputs owned by that exec output are committed/snapshotted;
  - all other data outputs of the node retain their previous committed values;
  - downstream activations resolve current committed values when they execute.
- Undeclared/unfired data outputs: reading a data output whose owning exec group has
  never fired is a structured `boundary`/output-missing failure blaming the source
  node/pin. No implicit null/default is inserted.
- Repeated emissions of the same exec output replace that group's data outputs; the
  initial model uses last-committed values rather than per-emission payload tokens.
  Per-token snapshots can be added later if a concrete need appears.
- Persistent script event components:
  - first exec-in starts the component body and drains its queue input(s);
  - later exec-in signals wake the live component and drain queue input(s) again;
  - each drained item may be consumed internally without graph output (e.g. GUI update)
    or processed and emitted via a named exec-out plus its owned data outputs;
  - the component can emit multiple events over its lifetime;
  - normal body return/failure completes the component and fires its default/end exec
    output group (exec output 0 unless a named end group is declared);
  - a live component waiting for future signals/external events counts as an external
    wakeup source for deadlock/idle handling.
- Script ABI:
  - runtime drains queue input(s) into typed batches and delivers exec-in signals to
    the running component (Python/Rust context/emitter capability);
  - component scripts can emit events by exec-out name with values for that exec-out's
    owned data pins; event names and payloads are validated against the node contract;
  - plain script nodes with a single exec-in/out, no queue inputs, and no `emitsOn` keep
    the simple one-shot call shape; component/event scripts use the event-component
    context ABI.

## 5. Declaration syntax

Queue variable in `<graph>.vars`:

```json
{
  "id": "v-jobs",
  "name": "jobs",
  "type": "queue<JobRequest>",
  "language": "rust",
  "initializer": { "kind": "queue", "capacity": 64, "onFull": "error" }
}
```

- `language` is omitted for Saber-neutral queues.
- Python queues use `queue<Value>`; Rust queues parse the inner type with the Rust
  mapping and resolve to canonical storage; language-neutral queues use canonical
  nominal/canonical types resolved against the graph's catalog types.
- Old `type: "queue"` callable queues are no longer accepted; diagnostics explain the
  replacement.

Node contract example for an event component:

```json
{
  "language": "python",
  "languageVersion": "3.14",
  "script": "ui.py",
  "exec": { "in": 2, "out": 2 },
  "execIn": ["start", "wake"],
  "execOut": ["end", "button_clicked"],
  "inputs": [
    { "name": "commands", "type": "queue<Value>" }
  ],
  "outputs": [
    { "name": "closed", "type": "bool", "emitsOn": "end" },
    { "name": "button", "type": "string", "emitsOn": "button_clicked" }
  ]
}
```

## 6. Replacement and schema impact

- Remove `"invocation"` and persistent authoring/validation/UI toggles/scaffolds.
- Remove `callable` and `job` resource types; change `queue` to a parameterized
  script-usable capability resource with shared value class.
- Replace the old queue/callable/job/await/persistent-session machinery end-to-end in
  compiler, wire, runtime, workers, CLI, fixtures, tests, IDE, and docs.
- Contract/schema changes are breaking; reverse compatibility is not required.

## 7. Out of scope / future

- Per-emission event payload tokens.
- Positional tuple canonical type.
- Multiple consumer components per queue and fairness.
- Arbitrary Rust struct/tuple custom mappings beyond the supported mapping surface.
- Blocking `onFull: "wait"` queue policy.
- Persistent-session trace/session inspector UI.
