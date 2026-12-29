# Saber Foundry — Deferred Work / TODO

> **Note:** The pre-paradigm runtime was removed from the `stateless-nodes` branch. Items below that reference the old cooperative scheduler/scopes describe the `main`/`current-system` history or still-open product ideas; the canonical execution path is now the Rust runtime under `crates/saber-runtime` (the retired Python host implementation is preserved on the `legacy-python-compiler` branch).
>
> **Superseded:** Any items below describing `invocation: "persistent"` nodes, inbox/reply sessions, `callable`/`job` resources, `await`, `queue_pop`/`queue_wait`/`queue_add`, `activation`, or callable runners are historical. They were replaced by the frozen queue/event-component model in [Queues and Event Components](Documentation/Queues%20and%20Event%20Components.md) and [Frozen Semantics](Documentation/Language%20Design/Frozen%20Semantics.md).


This tracks major work intentionally deferred or left incomplete while the graph/event semantics were being built.

## Frozen Semantics implementation waves

- [x] Retire `any` and adopt `Value` as the only dynamic type (prelude enum `Null`/`Bool`/`Int`/`Float`/`String`/`Bytes`/`List`/`Map`, stable tags, Rust `SaberValue`); shared type-system schema v2 `valueClass` metadata and `preludeTypes`; CLI/catalogs/fixtures/workers migrated.
- [x] Canonical floor semantics 1.2 and wire encoding: checked i64 arithmetic, finite floats, UTF-8 scalar strings, immutable containers, map semantics, `Value` bytes variant, and worker protocol v4.
- [x] `.saber` catalog schema v1: `version` 1 policy, strict unknown-field rejection, reserved `extensions` (ignored) and `interfaces` (rejected), top-level `types` nominal declarations and wire mappings, `script`/`graph`/`primitive` kinds, primitive contracts validated against the built-in intrinsic catalog, and node/pin metadata (`typeParams`, `effects`, `invocation`, `valueClass`).
- [x] Built-in intrinsic catalog from `schema/intrinsics.json` (40 floor ops) and the `saber builtins` / `saber builtins --json` CLI.
- [x] Frozen `return` semantics 1.5: immediate activation termination including active/unjoined fork regions, cancellation/abandonment of outstanding branches, and listener-activation isolation.
- [x] Structured runtime `Error` model and error-pin payloads: stable categories/codes/blame, pure failure short-circuit routing to the pulling exec node/error pin, nominal/structure payload codec, and built-in error pins typed `Error`.
- [x] Runtime in-process primitive execution: `kind: "primitive"` nodes execute through the floor provider with logical canonical boundary, pure memoization, and structured failures.
- [x] Persistent invocation sessions runtime: `invocation: "persistent"` script nodes execute as serialized long-lived sessions with inbox/trigger continuation semantics, scheduler parking, and teardown; Python and Rust inbox/message ABI per Frozen Semantics 1.3 (graph persistent nodes rejected at catalog load; fire-and-forget additive later).
- [x] Generic monomorphization for nominal types, nodes, graph nodes, and floor generics, with compile-time inference/diagnostics and per-occurrence specialized contracts.
- [x] Ownership/value-class verifier: fan-out/fork/join/loop/return ownership rules and graph-variable class restrictions. Remaining additive: deeper effect enforcement/Capability model and formal interfaces (reserved).
- [x] Executable conformance vector suite (`tests/conformance/semantics_v1.json`) covering all 40 intrinsics, partial-op failure coverage, Value casts, and nominal casts, with a Rust runner and error-code registry check.
- [x] IDE coordination for schema v1/v2 and CLI contract changes: schema v2 `Value`, catalog schema v1 parsing/validation/preservation, structured `types` editor, node/pin metadata editors (invocation, effects, typeParams, valueClass), error pins fixed to `Error`, persistent inbox scaffolding, `saber builtins --json` primitive picker, inspector metadata, structured diagnostics/test output, and persistent/primitive node authoring guards. Remaining additive: full type-ahead picker for nominal/generic pins, graph/abstract node tests in IDE, check output modal structured display, and manual GUI verification (see [IDE Parity Plan](Documentation/IDE%20Parity%20Plan.md)).

Sprint report: [Frozen Semantics Implementation Sprint](Documentation/Frozen%20Semantics%20Implementation%20Sprint.md). Pragmatic shortcuts and improvement candidates (INV-01…INV-39): [Implementation Inventory](Documentation/Implementation%20Inventory.md).

## Priority: make waits true cooperative suspension

- [x] Replace blocking waits (`queue_wait`, `await`) with cooperative continuation suspension.
  - Suspended activations are stored explicitly (node id, scope, queue/job waiter) and free their scheduler worker/task slot immediately.
  - Queue add/close and job completion wake registered waiters, enqueueing resumed continuation tasks.
  - Builtin-only fork branches and single-worker/forked producer-consumer loops no longer require an extra free worker while waiting.
  - Deadlock detection reports suspended activations when no runnable work remains; waiters are unregistered when the runtime terminates or fails.
  - Tests cover single-worker queued callables, cooperative `await` error resume, multiple queue waiters on the inline scheduler, deadlock reporting, and waiter cleanup on terminal failure.
  - Per-wait timeout behavior is deferred to the runaway-loop/timeout safety item below.
- [ ] Expose waiting/suspended activation state for IDE debugging/visualization.
  - Add a runtime trace/observer hook for suspend/resume/cancel events and surface it in the IDE graph-run view.
- [ ] Park the idle runtime on a condition variable/selector when nothing is runnable *and* an external event source is attached.
  - Current behavior is a clear deadlock error because no external async event sources exist yet; revisit when timers/external signals arrive.

## Runtime / execution semantics

- [x] Make fork/join, sequence, and loop state fully activation/iteration-scoped.
  - Execution contexts now own value frames, versions, copy memos, pure caches, and iteration state; fork branches, sequence branches, and loop iterations are isolated per invocation.
  - Join states are grouped by `(join node, fork region instance)`; multiple region instances can be pending independently, and join tokens may arrive from descendant contexts (loops/sequences inside a branch).
  - Sequence branches run in order and merge their resulting values into the enclosing context so later branches can read earlier outputs.
  - Completed fork regions and sequence branch tails are cleaned up; tests cover loops containing fork/join, loops through sequence, nested sequence/fork, and sequence branch visibility.
- [x] Formalize loop-carried and per-iteration data semantics.
  - Re-executing a node within the same iteration state mints a child iteration context; child contexts inherit a lazy snapshot of parent values with copy-on-read isolation for mutable data, preserving aliasing via a shared copy memo.
  - In-place mutation of inherited mutable values persists within the iteration and into the next iteration without rewriting previous snapshots.
  - Pure node results are cached per context with value-version dependency validation; loop iterations get fresh caches and repeated reads within an iteration reuse results.
  - Shared nodes executing in sibling branches with conflicting writes raise a deterministic collision error.
- [ ] Bound memory for very long loop runs by compacting/pruning historical iteration context frames once older snapshots are no longer reachable.
- [x] Add runaway-loop / event-budget / timeout safety.
  - Added `max_steps`, `timeout_seconds`, and `cancel_event` run limits shared across child graph/listener runtimes; CLI exposes `--max-steps` and `--timeout` with clear `step limit exceeded`, `timeout`, and `graph execution cancelled` errors.
  - Limits are checked at task start and before committing task results; child graph/listener work shares the parent budget.
- [x] Implement cooperative cancellation of in-flight Python/Rust nodes (near-term contract).
  - Cancellation stops scheduling/resuming, discards results completed after cancellation, and terminal shutdown unregisters waiters. In-flight Python/Rust calls still finish because workers have no forced-interruption protocol yet.
- [ ] Clean up owned queued jobs eagerly when an owner graph/runtime terminates.
  - Currently dead-owner jobs are pruned lazily during queue operations; add explicit teardown/ownership sweep and cancellation of pending awaits.
- [x] Enforce frozen return semantics in remaining scheduler paths.
  - `return` terminates the enclosing activation immediately (including sequence branches, cycles, and loops) and is allowed with active/unjoined fork regions, cancelling/abandoning outstanding branches; listener returns are isolated. Covered by `crates/saber-runtime/tests/phase4/return_semantics.rs`.
- [ ] Decide whether full async language concurrency belongs in this runtime or remains a separate semantic family.
  - Queue event loops cover callback-style events; timers, sockets, UI events, and external async sources are still deferred.

## Queues, activation, and callables

- [x] Convert `queue_wait` + `activation` into the full revisioned watch model.
  - Queues track a revision bumped on every add/pop/close/dead prune; waiters wake on all mutations, including `full` -> `partial` changes, with no lost wakeups because registration checks readiness under the queue lock.
  - `queue_wait` and `activation` expose atomic `state` (`empty`/`partial`/`full`/`closed`), `length`, and `revision` data outputs.
- [x] Add cooperative backpressure mode for full queues (optional) in addition to the current full exec error.
  - `.vars` queue initializers accept `onFull: "error"` (default) or `"wait"`, which parks `queue_add` cooperatively until space or closure.
- [ ] Improve queue/activation UI and inspection.
  - Show queue capacity/state/length at runtime if desired (capacity editing from the variable panel is already implemented).
  - Add queue close/shutdown ergonomics and clear exit path wiring examples.
- [ ] Support multiple callable runners per queue if desired.
  - Independent atomic-pop runners now have a runtime test; fairness, busy/idle tracking, completion ordering, and per-runner concurrency limits still need definition.
- [ ] Complete `break_tuple` / structured result behavior.
  - [x] Structured results are documented and tested as ordered lists of declared callable outputs.
  - [x] `break_tuple` output labels/renaming are robust when outputs are added/removed (unique next label, ordinal reindexing, last-output protection).
  - [ ] A named tuple/record type and explicit tuple indexing/get nodes are still deferred.
- [x] Enforce Job handle usage rules in validation (backend and IDE).
  - Only `await` (or a graph-node interface) may consume a `job` handle; static validation rejects job fan-out to multiple awaits, runtime rejects dynamic double-await, and job handles cannot be copied/stored as ordinary data because data pins are strictly typed.
  - Resource handle types (`queue`, `callable`, `job`) are accepted on graph-node interfaces but rejected on script catalog pins and at runtime script/protobuf boundaries.
- [ ] Finalize callable error semantics and diagnostics.
  - Job error is routed through `await`'s error exec output; verify unhandled/unawaited errors, callable runner records, and cancellation paths. Structured `Error` payload migration is tracked under Frozen Semantics implementation waves.
  - Decide whether callable errors should terminate the runner loop or remain job-local (currently job-local and runner continues).
- [ ] Expand callable support as needed.
  - Current callables are single script/graph nodes; multi-node regions/callable subgraphs are not supported directly (wrap in a graph node).
  - [x] Backend catalog default validation/type checking across Python/Rust/graph pins (including `null` only for `Value`).
  - [ ] IDE editing/serialization of pin defaults remains deferred.
  - Unfrozen callable inputs evaluate in the owner’s live scope; document races/visibility for concurrent producer mutation and verify behavior.
- [ ] Decide whether graph nodes invoked as callables should use their own graph variables/queues per invocation and test that lifecycle.
- [x] Add `queue_pop`/`queue_wait`/`queue_add` explicit error data outputs if users need the failure reason via wires, not only diagnostics/records.
  - `queue_add` and `queue_pop` now have an `error` data output matching their error exec path (currently carries string reasons; structured `Error` migration is tracked under Frozen Semantics waves); `queue_wait` reports closure via `state`/`length` rather than an error path.

## Graph variables (.vars) and future globals/classes

- [x] Complete graph-variable UX and lifecycle (queue-only pass).
  - Added a **Variables** manager dialog for queue variables: create, inline rename with automatic `var` node reference cascade, edit capacity/`onFull`, and delete with referenced-delete blocking; deleting the last variable removes the `.vars` file.
  - `.vars` is loaded on project/graph reload and updated on disk after edits; workspace scanning already lists `.vars` files. New graphs omit `.vars` until a variable is declared. Graph-file rename/copy/delete operations do not exist in the IDE yet and must move/copy/remove sidecars if added.
  - Malformed `.vars` parse issues and missing/unknown/mistyped graph variable references surface as canvas diagnostics.
  - Added `delete_file` Tauri command for removing empty sidecars.
- [x] Generalize graph variables beyond `queue`.
  - Added language-agnostic value variables with canonical types (`bool`, `int`, `float`, `string`, `bytes`, `Value`, `list<T>`, `map<string, T>`) and `var`/`var_set` nodes; values are mutable shared state for one graph activation and validated against their canonical type.
  - Added language-specific variables: Python infers the canonical type from the initializer value; Rust requires an explicit Rust type mapped to the canonical pin type.
  - Replaced the IDE sidebar Built-ins section with a Variables panel grouped into Language specific (Python, Rust) and Language agnostic sections; updated the Variables manager for both categories.
  - Added `.vars` parsing/serialization/diagnostics, runtime snapshot/type validation, bind validation, and Python/frontend tests.
- [ ] Explore/define graph-scoped constants/literals and block-scoped literals.
- [ ] Define variable reference semantics under loops and parallel branches (per-instance vs per-iteration, snapshots).
- [ ] Introduce classes/objects when ready.
  - Queue is currently a built-in resource type/operations; define a general object/class model so Queue methods (`add`/`pop`/`await`/`close`) become normal method nodes, plus user-defined classes/resources.
  - Decide serialization, method dispatch, identity/reference semantics, and cross-language boundaries (opaque resource handles should not become protobuf).
- [x] Define `.vars` schema versioning/migration and document the JSON format.
  - README documents the version 1 schema, version diagnostics, additive-field compatibility, and the requirement for explicit migrations on breaking changes.

## Events (portal nodes)

- [x] Typed signal/interface declarations.
  - Added `<graph>.signals` sidecar declarations with stable `id` + `name`, `passthrough`, and 0..N named typed outputs; omitted outputs preserves legacy single `payload: Value`.
  - `emit`/`listen` pins follow the declared contract; all declared outputs are required on firing; legacy `event` configs without a sidecar still work.
- [x] Refine event portal scope/composition.
  - Signal scopes follow root activation instances and broadcast across the registering graph plus transitive graph-node definitions for `passthrough: true`; local registrations shadow inherited ones with a warning.
  - Unresolved listeners stay inactive and unresolved emits error only when reached; standalone graphs with inherited references remain runnable.
  - Runtime enforces cross-entrypoint data isolation with traced `dependency error`s for start data read by listeners or listen data read by start activations.
  - Listener dispatch supports sequential/parallel modes with error propagation; single-target instances are keyed per graph-node instance path.
- [x] Integrate or distinguish portal signals from queued callables and graph variables.
  - Documented when to use immediate signals vs event queues/callable jobs vs graph variables in README.
  - Cross-language signal payload conversion still passes Python values directly; protobuf conversion for signal payloads remains deferred.
- [x] Add portal event tests for sequencing/parallel listener errors, multiple emitters, nested emits, and graph-node boundary behavior.
  - `tests/test_signals.py` now covers sequential/parallel listener errors, multiple emitters, nested emits, child-local shadowing isolation, and the signals fixture.
- [x] Complete event config UI validation (malformed config, missing event names, changing event names while wires exist).
  - The IDE loads `.signals` sidecars, surfaces parse diagnostics, stores stable signal ids in node config while displaying signal names, resolves typed signal pins in import/validation, and reports unresolved signals and pin mismatches.

## IDE / visual programming UX

- [x] Add headless/browser tests for the new nodes and workflows:
  - pure TypeScript tests cover queue/activation/callable built-ins, `.vars` parsing/renaming/delete rules, callable reference config roundtrips, frozen inputs, `break_tuple` dynamic outputs, job/await validation diagnostics, and `.vars`/`.signals` sidecar behavior.
  - added jsdom + testing-library component tests for `GraphVariablesDialog` and `NodeDetailsPanel` (variable manager controls, signal id selection/display, `break_tuple` label editing).
  - broader full-canvas browser automation remains partial; see visual-testing notes above.
- [ ] Test and fix copy/paste/delete interactions for:
  - `callable_ref` pins,
  - `break_tuple` dynamic outputs,
  - `var` references and `.vars` variables,
  - event config text elements,
  - node config text elements in Excalidraw roundtrips.
- [ ] Add type diagnostics for resource handle types (`queue`, `callable`, `job`) and compatibility rules in the IDE canvas validator, matching backend binder rules.
- [x] Add UI for `break_tuple` output label editing (add/remove plus inline label inputs).
- [x] Show graph-variable references/names nicely on `var` nodes and the variable manager panel (drag-and-drop from panel still optional).
- [ ] Improve visual treatment of execution cycles, loop back edges, waiting activation nodes, and queue/event loops.
- [ ] Add browser/Tauri save-time validation ensuring `.vars` and `.excalidraw` stay in sync when variables are renamed/deleted.
- [x] Multi-graph tabs.
  - Added a unified open-file tab bar for graphs and text files; multiple graph canvases stay mounted and preserve unsaved changes, undo history, viewport, and per-tab dirty indicators.
  - Switching tabs no longer prompts to discard graph changes; closing a dirty graph/text tab prompts, and closing the active tab activates its neighbor.
  - Variables sidebar and graph keyboard shortcuts follow the active graph tab.
- [x] Visual polish: Material Symbols icons and theme system.
  - Added Material Symbols icons across the project tree, editor tabs, toolbars, menus, dialogs, and panels.
  - Added Settings → Appearance with dark/light mode and ten color themes (including Tokyo Night, Dracula, Nord, Catppuccin, Gruvbox, One Dark, Rosé Pine, Solarized, and GitHub), persisted locally with full palette CSS variables.
- [x] Inner-graph editing in place.
  - Added nested inset graph overlays over the dimmed parent graph, with breadcrumb navigation, mounted levels preserving unsaved changes, and configurable overlay inset in Settings → Canvas.
  - Graph nodes can be opened in place via double-click, Node Details, or the canvas context menu; duplicate graph editors focus the existing tab/overlay level.
  - Running a graph with dirty nested overlays warns with a "Don't show this warning again" option and saves the listed graphs before proceeding.
- [ ] Obstacle-aware orthogonal wire routing remains deferred.
- [ ] Live manual Tauri GUI smoke test of new event-loop workflow against a real project (and OpenCode session where relevant).

## Existing platform / packaging / language deferred items

- [ ] Rust worker transport is POSIX-only (length-prefixed protobuf over POSIX pipes); add Windows transport.
- [ ] Rust script nodes support only single-file synchronous functions.
- [ ] Custom user `.proto` types are not supported (dynamic generated protobuf only).
- [ ] Fragment merge only happens on first compilation (`saber run`/`saber test`); plain project open in the IDE loads fragments as pending nodes without merging.
- [ ] Native language test files (non-`.tests` conventions) are not supported.
- [ ] Python runtime is not bundled with the packaged app.
- [ ] Cross-platform installer/packaging polish remains deferred.
- [ ] `.vars` files are not yet handled by project scanning/build packaging; define whether they are workspace assets and how they survive project operations.

## Documentation / fixtures

- [x] Add a complete `TODO`/guide example of a visual event loop with producer branch, queue variable, activation gate, pop, runner, and awaited result (see README Visual event-loop pattern).
- [x] Document `.vars` JSON schema and graph variable scoping/ownership rules (see README Sidecar files).
- [x] Document callable frozen/unfrozen semantics, defaults, ownership/cancellation, and structured results.
  - README now has a dedicated Callable lifecycle and structured results section plus signal/queue/variable guidance.
- [x] Document `.signals` signal schema, passthrough scoping, unresolved references, and cross-entrypoint isolation.
- [x] Add fixtures under `tests/fixtures` (keep `.examples/` clean and untouched; test outside repo as usual).
  - Added `tests/fixtures/signals/` and `tests/fixtures/variables/` fixture projects with tests.
