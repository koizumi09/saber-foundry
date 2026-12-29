# Frozen Semantics and Conceptual Identity

> **Status:** Living specification of locked conceptual decisions.
> **Started:** 2026-12-28
> **Related:** [Rust-Backed Floor Strategy](Rust%20Backed%20Floor%20Strategy.md) · [Low-Level Language Design Notes](README.md)

This file records decisions that define Saber's conceptual identity. They are frozen now and implemented in Rust; changing any of them later is a versioned breaking change.

---

## 1.1 `.saber` document identity and schema policy

### Versioning and compatibility

- `.saber` documents carry a top-level `"version": 1`. The field is optional on read and defaults to `1` when absent; writers emit it. Unsupported versions produce a structured `catalog-version` diagnostic. There is no silent migration. (Aligns with `.vars`/`.signals` sidecar versioning.)
- **Compatibility policy**: newer readers accept older documents within the same version. Additive optional fields keep the same version. Breaking changes bump `version` and require an explicit loader migration path; migrations are versioned and never best-effort.
- **Unknown fields**: strict rejection of unknown fields on the document and its entries, except for a single reserved top-level `"extensions"` object whose contents loaders ignore. This catches typos in semantic fields while providing an escape hatch for experimental/future metadata. Core additive fields are forward-compatible for newer readers of older files; older-reader tolerance of a core field requires a version bump.
- Four version boundaries remain distinct and independently versioned:
  1. `.saber` catalog schema version;
  2. worker protocol version (existing handshake);
  3. canonical value/semantics version;
  4. CLI JSON report version.
  An internal cache change must not force a language version bump.

### Node kinds and implementation separation

Implementation kinds have disjoint implementation-specific fields and share the semantic contract (`exec`, `inputs`, `outputs`, `error`, `abstract`, `comment`):

| kind | Implementation-specific fields | Notes |
|---|---|---|
| `script` | `language`, `languageVersion`, `script`, `files` | Default for existing entries; user Python/Rust functions behind the worker protocol |
| `graph` | `graph` (relative `.excalidraw` path) | Reusable graph node |
| `primitive` | `intrinsic` only | Language-neutral floor operation; no `language`/`script`/`files`/`languageVersion`/provider fields, ever |

Primitive declaration shape (language-neutral contract):

```json
{
  "kind": "primitive",
  "intrinsic": "int.add",
  "exec": { "in": 0, "out": 0 },
  "inputs": [
    { "name": "x", "type": "int" },
    { "name": "y", "type": "int" }
  ],
  "outputs": [
    { "name": "sum", "type": "int" }
  ]
}
```

- **`intrinsic`** is the stable operation ID (`int.add`, `string.slice`, `value.tag`), dot-namespaced. Renaming an intrinsic is a breaking capability change.
- The **compiler-provided built-in catalog** defines the canonical intrinsic contracts and is listable by the IDE (the IDE's picker/listing source).
- **Project `.saber` catalogs carry the full primitive contract** for primitives a graph uses. A project primitive entry includes `kind: "primitive"`, `intrinsic`, and the full semantic contract (`exec`, `inputs`, `outputs`, `error`, and future semantic metadata), with no script/provider fields. The graph references the primitive through this catalog entry.
- **Compile-time validation against the built-in catalog**: the compiler compares each project primitive entry against the canonical built-in intrinsic definition and rejects malformed or modified entries (unknown intrinsic, wrong pin names/order/types, exec mismatch, error mismatch, future metadata mismatch) with structured compile diagnostics naming the node, catalog path, intrinsic, and mismatch. The built-in definition remains authoritative; project copies must match it to compile.
- Local catalog keys may be aliases for the intrinsic; the `intrinsic` ID is the canonical identity.
- **Provider binding lives in the host runtime's capability registry** (intrinsic ID → Rust implementation and platform availability). `.saber`/built-in catalog declarations never name Rust. An unavailable intrinsic surfaces as a structured missing-provider/capability diagnostic, never as a schema change.
- User Rust script nodes remain `kind: "script", language: "rust"` and are distinct from floor primitives.
- `abstract: true` is a **modifier** on the node contract (with output `mock` values), not a separate kind. Formal interfaces/contracts can build on it additively later.

### Pin/contract identity and boundary mapping

- `inputs`/`outputs` array order **is** the canonical boundary field order (position maps to wire/protobuf field order). Renaming, reordering, or retyping a pin is a contract-breaking change for that node; appending pins is additive.
- `exec` counts, the `error` pin, input defaults, and abstract output mocks are part of the frozen node contract. Script-specific metadata stays separate from these.
- The worker protocol version handshake remains the external compatibility guarantee for payload/envelope framing, independent of catalog schema.

### Extension points

Accepted in catalog schema v1 (see 1.4 for semantics): top-level `types` for nominal declarations, node-level `typeParams`, `typeConstraints`, `effects`, `invocation`, pin `valueClass`, and the reserved top-level `extensions` object.

Still reserved for additive evolution (not accepted in v1; deprecated/formal interfaces are rejected until designed): top-level `interfaces` declarations and interface/contract references.

---

## 1.2 Canonical value algebra and primitive semantics

### Value algebra

- Canonical data types: `bool`, `int`, `float`, `string`, `bytes`, `list<T>`, `map<string, T>`.
- **`int`** is signed 64-bit: `-2^63 .. 2^63 - 1`. The Rust `i64` mapping is a representation detail, not the definition.
- **`float`** is IEEE-754 double precision. Non-finite results (`NaN`, `+Inf`, `-Inf`) are not canonical values; operations that would produce one fail with a structured failure.
- **`string`** is valid UTF-8, indexed and measured in Unicode scalar values.
- **`bytes`** is an arbitrary byte sequence, indexed and measured in bytes.
- **`list<T>`** and **`map<string, T>`** are immutable values with observable copy-on-write semantics: update/append operations never observably mutate an existing value.
- Resource handles (`queue<T>`, future resources) are never canonical data and never inhabit `Value` or `any`-like dynamic values.
- Structured error objects are control values for the failure channel and are not ordinary canonical data.

### Dynamic value tree (`Value`, replacing `any`)

- `any` is retired as a primitive type. Dynamic cross-language data is represented by a nominal recursive prelude enum `Value`.
- `Value` variants: `Null`, `Bool(bool)`, `Int(int)`, `Float(float)`, `String(string)`, `Bytes(bytes)`, `List(list<Value>)`, `Map(map<string, Value>)`.
- The JSON-shaped tagged tree remains the wire/protocol encoding only, not the language type.
- Stable variant tags (used by `value.tag` and the wire encoding): `"null"`, `"bool"`, `"int"`, `"float"`, `"string"`, `"bytes"`, `"list"`, `"map"`.
- `value.tag` returns only the variant tag, not a parameterized type name.
- `value.of<T>` / `value.tag` / `value.as<T>` replace the former `any.*` operations.

### `Result<T>` and failure propagation

- `Result<T>` is a visible prelude type.
- Pure operations return values on success and structured error objects on failure.
- A pure failure propagates through subsequent pure evaluation without running downstream pure operations, until the exec node that pulls the value.
- If that exec node has an error exec pin, control routes there; otherwise the node throws the error and execution stops.
- Warnings do not exist as part of integer overflow semantics (see checked arithmetic below).

### Integer semantics

- `int.add`, `int.sub`, `int.mul`, `int.div`, `int.mod` are checked and partial:
  - overflow is a structured failure;
  - division or modulo by zero is a structured failure;
  - `i64::MIN / -1` is a structured overflow failure;
  - `i64::MIN % -1` is `0` (no failure).
- Division truncates toward zero; the remainder takes the sign of the dividend:
  - `-7 / 2 == -3`, `-7 % 2 == -1`
  - `7 / -2 == -3`, `7 % -2 == 1`
  - `-7 / -2 == 3`, `-7 % -2 == -1`
- No wrapping, saturating, or shift operations are in the initial floor. Shifts and bitwise operations are additive capabilities if later required.
- `int.to_float` is total, never fails, and rounds to nearest with ties to even (IEEE-754). Precision may be lost above `2^53`; round-tripping is not guaranteed there.

### Float semantics

- `float.add`, `float.sub`, `float.mul`, `float.div` use IEEE-754 arithmetic and fail if the result would be non-finite.
- `float.to_int` truncates toward zero, then range-checks the result against `int`; out-of-range is a structured failure. Negative zero converts to `0`.
- Equality and ordering use IEEE value semantics: `-0.0 == 0.0` is true and neither is less than the other.
- `int` and `float` remain distinct types for equality (strict, no cross-type equality), even though an integer can coerce to `float` where `float` is expected.

### String and bytes semantics

- `string.length` counts Unicode scalar values.
- `string.slice(string, start, end)` and `bytes.slice(bytes, start, end)` are half-open `[start, end)` with strict bounds: valid iff `0 <= start <= end <= length`. Out-of-bounds, negative, or reversed bounds are structured failures. There is no negative indexing and no clamping.
- `bytes.to_string` requires valid UTF-8 and fails otherwise.
- `string.to_bytes` encodes UTF-8 and is total.
- `string.from_codepoint(int)` accepts Unicode scalar values only: `0 <= cp <= 0x10FFFF` excluding surrogates `0xD800..=0xDFFF`; other inputs are structured failures. NUL (`0`) is allowed.
- `bytes.get(bytes, index)` returns an `int` in `0..=255`; non-negative in-range index required, otherwise structured failure.
- `bytes.push(bytes, byte)` requires `0 <= byte <= 255`; otherwise structured failure. The result is a new value (immutable append).
- Equality is deep and strict; `bool` never equals `int`, and `int` never equals `float`.
- Ordering (`less<T>`) exists for `int`, `float`, `string`, and `bytes` only. String ordering is lexicographic by Unicode scalar value (identical to UTF-8 byte order for valid strings).

### Map semantics

- `map.get(map, key)` fails when the key is missing.
- `map.has(map, key)` is total and returns a `bool`.
- `map.remove(map, key)` is a no-op when the key is missing.
- `map.keys(map)` returns keys in stable lexicographic order by Unicode scalar sequence (equivalent to UTF-8 byte order).
- Map equality is deep and order-independent.
- `map.set(map, key, value)` inserts or replaces; immutable result.

### Initial floor operation set

Partial operations are marked `[*]`.

| Area | Operations |
|---|---|
| bool | `bool.not`, `bool.and`, `bool.or` |
| int | `int.add` `[*]`, `int.sub` `[*]`, `int.mul` `[*]`, `int.div` `[*]`, `int.mod` `[*]`, `int.to_float` |
| float | `float.add` `[*]`, `float.sub` `[*]`, `float.mul` `[*]`, `float.div` `[*]`, `float.to_int` `[*]` |
| string | `string.length`, `string.concat`, `string.slice` `[*]`, `string.from_codepoint` `[*]`, `string.to_bytes` |
| bytes | `bytes.to_string` `[*]`, `bytes.length`, `bytes.concat`, `bytes.slice` `[*]`, `bytes.get` `[*]`, `bytes.push` `[*]` |
| list | `list.length`, `list.get` `[*]`, `list.set` `[*]`, `list.push` |
| map | `map.length`, `map.get` `[*]`, `map.has`, `map.set`, `map.remove`, `map.keys` |
| Value | `value.of<T>`, `value.tag`, `value.as<T>` `[*]` |
| polymorphic | `equal<T>`, `less<T>` (`int`, `float`, `string`, `bytes`) |

- `literal`/constants are a separate literal/constant data construct, not an operation family in the table above.
- Operations moved to library graphs (not floor): `list.concat`, `string.at`, `bytes.from_list` (replaced by `bytes.push`).
- Deliberately excluded from the floor: shifts/bitwise, string search/split/replace/trim/case, number parsing/formatting, list/map higher-order operations/sorting/slicing/contains, JSON parse/serialize, hashing/crypto, math functions, iteration constructs, and effectful capabilities (fs/net/time/random/trace/spawn).

### Deferred details (to settle with 1.3 / 1.4)

- Exact structured failure object shape, stable error category/code fields, and blame attribution (1.3).
- Deterministic selection when multiple pure inputs carry failures (tentatively first failing input in pin order; 1.3).
- Exact `Value` wire envelope layout beyond stable variant tags (1.1/1.4).
- Nominal enum/record declaration syntax and representation for `Value`, `Result<T>`, and future nominal types (1.4).

---

## 1.3 Node invocation and failure contract

### Long-lived event components (replaces persistent invocation)

There is no persistent/stateless invocation toggle or `"invocation"` node metadata. The
drawn node instance in a graph is the activation-local component identity:

- The first exec-in to a dead script node starts the component; later exec-in signals
  wake the live component rather than spawning a hidden second instance. A returned or
  failed component dies and a later exec-in starts a fresh instance.
- Queue inputs are explicit `queue<T>` capabilities. Exec-in drains configured queue
  inputs into typed batches; drained items are processed internally or emitted through
  named exec-out event groups. Queue items are canonical data (never raw language
  callables or handles); queues stay orchestrator-owned with immutable COW values.
- Event outputs are ordinary exec pins grouped with owned data output pins (`emitsOn` /
  `execOut`). Firing an exec output commits only its owned data group; other outputs
  retain previous values. Unfired groups have no value until first emitted.
- Script components use the `ctx`/emitter ABI (`recv`/`try_recv`/`set_wakeup`,
  `emit`/`emit_at`), Python dynamically and Rust with typed helpers; plain one-shot
  script nodes keep the simple call shape. Worker protocol v6 carries COMMAND/EVENT/
  COMPLETE/CANCEL/CLOSE frames, replacing the old trigger/reply inbox protocol.
- Component lifetime is bounded by the activation; scope return/failure/cancel/timeout
  tears down live workers. A live component waiting for signals/external events counts
  as an external wakeup source for idle/deadlock handling.
- See [Queues and Event Components](../Queues%20and%20Event%20Components.md) for the
  complete frozen contract, queue language configuration, and ABI details.

### Stateless invocation contract (default)

Every plain node invocation is `(contract, input values) -> output values | structured failure`, with fresh state per call. Python runs in a fresh namespace, Rust in a fresh worker call/process, graph nodes in a fresh activation/runtime. Node-internal mutation is invisible outside the call; long-lived script components follow the explicit event-component model above.

- **Inputs and defaults**: inputs are named and bound by name. *Absent* (no wire/value supplied) uses the declared `default` if present — validated/canonicalized with the contract and freshly materialized per invocation — otherwise it is a missing-input failure. *Explicit `Null`* is a real value allowed only where the type admits it (`Value` today) and is never treated as "use the default."
- **Outputs** are produced as an ordered tuple by pin order. Malformed/partial output values fail the invocation.
- **Logical canonical boundary**: even in-process floor primitives validate types/canonical values, apply canonical coercion, and honor failure/ownership rules identically to a byte-encoded worker boundary. Physical protobuf encoding applies only at worker boundaries.
- **Boundary rule**: only canonical data values cross script/worker payload boundaries. Resource handles are never serialized into `Value`; `queue<T>` is the sole script-usable capability input and is passed as an explicit runtime-managed capability only to nodes of its configured language (neutral queues stay graph-level). `int` may widen to `float` where `float` is expected; `bool` never acts as `int`/`float`; all other mismatches fail. Error objects and resources do not inhabit `Value`.
- **Checked casts**: `value.as<T>` validates runtime shape and returns a structured failure blaming the operation/pin with expected/actual detail.

### Pure vs exec nodes

- **Pure node**: `exec {in: 0, out: 0}`; no side effects; deterministic function of inputs; safe to evaluate on demand, memoize, constant-fold, fuse, and reorder; cannot observe hidden state. Failures use the `Result<T>` channel.
- **Exec/effectful node**: has an exec interface and runs only on a token; may have effects; never speculatively evaluated, reordered, or fused across. Until the effect vocabulary lands (1.4), every exec node is conservatively opaque/effectful.
- Error pins exist only on exec nodes.

### Failure routing

- Pure failures are structured error values that short-circuit downstream pure evaluation until reaching the exec node pulling the value.
- At that exec node: with an error pin, the normal exec continuation does not fire; the error exec output fires and the structured error is delivered on the error data pin. Without an error pin, the activation fails with the structured error and execution stops per structured-region rules.
- Catchable node-call failures: invocation, boundary/validation, pure-op, setup, and protocol errors encountered during the call. Not catchable: timeout and external cancellation (run-level termination).
- **Error pin payload is always the structured `Error` prelude value**, not arbitrary string/declared type.
- Deterministic selection when multiple pure inputs carry failures: first failing input in pin order.

### Structured error taxonomy and fields

Stable categories: `compile`, `setup`, `boundary`, `invocation`, `protocol`, `timeout`, `cancelled`. Warnings remain a separate diagnostic severity, not an error category.

- `compile`: catalog/schema/bind/preflight/worker-build failures, before execution (CLI exit 1).
- `setup`: worker spawn/materialization/artifact/toolchain/capability unavailability.
- `boundary`: input/output validation, payload decode/encode, resource crossing, contract type mismatch.
- `invocation`: user exception/panic/violation and floor-operation failures (overflow, division by zero, bounds, cast mismatch, invalid UTF-8/codepoint, missing map key, non-finite float).
- `protocol`: worker framing/version handshake errors.
- `timeout`, `cancelled`: run-level termination.

Structured `Error` fields (frozen core):
- `category` — one of the stable category strings above;
- `code` — stable dot-namespaced machine-readable identifier (`int.overflow`, `int.div_zero`, `bounds`, `value.cast`, `type.mismatch`, `protocol.version`, `node.exception`, ...); renaming a code is breaking;
- `message` — human-readable text (wording not frozen);
- `blame` — optional structured attribution `{ side, node, pin? }` (`side` such as source/target/worker/operation);
- `details` — optional extensible structured key/value diagnostics (expected/actual type, indices, etc.);
- `trace` / `stack` — optional implementation-provided text, not semantic.

Chained errors (`cause`) are intentionally left additive for later. Exact code registry is filled in as operations are implemented; the naming convention and categories above are frozen.

Blame examples: output contract violation -> `boundary` `output.type_mismatch`, blame producing node/pin; input wire mismatch -> static bind error where known, else blame target pin; `value.as<int>` on a string -> `invocation` `value.cast` with expected/actual tags; `int.div` by zero -> `invocation` `int.div_zero`, blame intrinsic `int.div`.

---

## 1.4 Core type-system concepts and metadata representation

### Nominal types and wire mapping

- Nominal declarations live in `.saber` under top-level `"types"`, **scoped per catalog** (namespacing/shared libraries additive later).
- Kinds: `record` (ordered named fields), `enum` (named variants with optional named fields), `alias` (transparent naming).
- Recursive nominal types are allowed and resolved by name.
- **Wire mapping (language-neutral, structural)**:
  - record -> object/map keyed by exactly the declared field names, encoded by field types, declaration order = canonical serialization order; missing/extra fields invalid;
  - enum -> tagged object `{"tag": "<Variant>", "fields": { ... }}` (unit variants omit/empty fields), variant names are stable contract strings;
  - alias -> transparent, erased to target on wire/runtime, retained for naming/diagnostics;
  - nominal names do not travel in wire payloads; contracts validate shapes at boundaries.
- Nominal wire shapes are representable structurally inside `Value` (record as map, enum as tagged map). Checked projections (`value.as<Point>`) validate the nominal shape and fail with blame/details on mismatch.
- Equality is deep/structural over the wire shape, statically only between the same nominal type; no cross-type equality.
- **Prelude nominal types** (cannot be redefined): `Value`, `Result<T>` (`Ok`/`Err`), and `Error` (record). `Option<T>` is intentionally **not** prelude — optionality enums are library-provided.

### Generics

- Type parameters on nominal types, nodes, and graph nodes (`"typeParams": ["T"]`), referenced in pins (`T`, `list<T>`, `map<string, T>`).
- **Static monomorphization** is the policy: uses resolve to concrete type arguments before execution/boundary encoding; payloads contain only concrete canonical shapes. `Value` is the only explicit dynamic boundary.
- Local/predictable inference; boundary/catalog contracts explicit; unresolved or conflicting arguments are compile diagnostics.
- Deep generic script providers are a later concern; at the worker boundary monomorphization yields concrete canonical pin types (Python gets concrete values; Rust harness gets concrete types/SaberValue as generated). Generic graph nodes and floor primitives (`equal<T>`, `list.get<T>`) monomorphize in the compiler.
- User generic nominal types use the same declaration form with type params.

### Interfaces and abstract nodes

- Formal interfaces are a **reserved extension** (top-level `"interfaces"` declarations, satisfaction/declaration, interface-parameterized generic graphs) and are not part of the initial schema freeze beyond reserving the extension point.
- `abstract: true` remains a contract-only modifier with output `mock` metadata. An abstract node has no provider implementation; pins/effects/value classes define its required contract, execution uses declared mocks with abstract records/warnings (errors non-fatal), and it is not a production implementation.
- Dispatch is static via monomorphization. Dynamic dispatch is not part of schema v1 (the retired `callable`/`job` resources were removed by the queue/event-component redesign); any future mechanism is additive. No open-ended trait solver.
- `mock` values are test/placeholder metadata on abstract node outputs only; never on primitives.

### Value classes

Five frozen classes:
- `copy` — freely copyable scalar values: `bool`, `int`, `float`.
- `immutable` — immutable shareable values with cheap logical copy/COW: `string`, `bytes`, `list<T>`, `map<string,T>`, records, enums, `Value`, `Result<T>`.
- `shared` — cloneable handle to synchronized orchestrator state: `queue<T>`, future services/signals-as-resources.
- `affine` — at most once, may be dropped with cleanup: future open streams/files/subscriptions.
- `linear` — must be consumed exactly once: future capability tokens.

Metadata and mappings:
- Canonical data types have fixed intrinsic value classes derived by type kind.
- Resource declarations/pins carry explicit `"valueClass"` metadata; graph-interface pins may declare it. Resource types are top-level only (never nested in containers/nominals/`Value`).
- Existing resource: `queue<T>` = `shared` (canonical data buffer; optional language configuration controls script capability access). The retired `callable` and `job` resources no longer exist.

Ownership rules on wires (enforced progressively by binder/dataflow verifier):
- Fan-out allowed for `copy`/`immutable` (logical copy) and `shared` (cloned synchronized handle); `affine`/`linear` reject implicit fan-out unless an explicit split/clone/consume operation exists.
- Fork capture: `copy`/`immutable` get isolated private copies on first read; `shared` may cross with synchronized operations; `affine`/`linear` cannot enter parallel branches without explicit transfer/consumption.
- Join: ownership of branch-produced values transfers through the join; affine/linear values must satisfy consumption on every path reaching the join.
- Loops/back-edges and graph variables get fixed-point consumption/state checking; graph variables hold canonical data or shared resource handles, not linear/affine without explicit state discipline.
- Return/failure/cancel unwinds the region tree: `affine` gets deterministic cleanup/drop; `linear` must be consumed on all exits or use defined cancellation-as-consumption semantics.
- The current binder enforces the subset already implemented (queue capability language matching, single draining consumer, resource nesting rejection, and value-class checks); the verifier generalizes the rest.

### Effects and capabilities

- Purity derives from the exec contract: `exec 0/0` = pure, guaranteed side-effect free and safe for memoization/fusion/reordering; any exec pin = effectful/opaque, never reordered/fused until proven.
- Optional node-contract `"effects"` metadata uses stable dot-namespaced, open/extensible labels (initial vocabulary e.g. `fs.read`, `fs.write`, `net`, `time`, `random`, `trace`, `spawn`, `ui`). Additions are additive. Empty/absent on an exec node means opaque/effectful-undeclared, not pure; pure nodes must declare no effects.
- No ambient filesystem/network/clock: capabilities enter as explicit resource/token inputs (linear capability tokens later). Initial enforcement is purity/optimizer safety and declaration validation; static effect checking, sandboxing, and row-polymorphic effects are additive later.
- Optimization freeze: only pure nodes may be evaluated on demand, memoized, constant-folded, fused, or reordered; effectful nodes follow exec-token order only.

### Gradual boundary contracts and blame

- `any` is retired; `Value` is the explicit dynamic boundary type. Foreign worker boundaries validate/coerce canonical values against declared contracts; mismatch is a `boundary` error blaming the producing/consuming side and node/pin.
- Checked projections from `Value` to concrete/nominal types are `invocation` failures with `value.cast` (expected/actual details); checked casts never silently coerce.
- Preflight/static validation where possible; runtime boundary checks where dynamic/foreign.
- Blame uses the structured fields frozen in 1.3 (`blame: { side, node, pin? }`, `details` expected/actual).

### Enforcement phases

- **Phase 0 (now)**: canonical algebra, `Value`/`Result<T>`/`Error` prelude nominal types, record/enum/alias schema + wire mapping + binder checks, checked casts/blame, resource boundary rules.
- **Phase 1**: generics + monomorphization, formal interfaces (once designed), abstract contract semantics, exhaustive enum matching, IDE diagnostics.
- **Phase 2**: value classes + ownership dataflow across fan-out/fork/join/loops/exits, effect enforcement, pure optimization.
- **Phase 3 (later)**: typestate/session protocols, modules/functors/packages, row-polymorphic effects, targeted refinements, general classes/objects.

---

## 1.5 Graph/runtime observable semantics

The existing control-flow, structured-concurrency, resource, signal, and activation behavior documented in `README.md` remains the baseline. The following items are frozen explicitly and resolve previously deferred/ambiguous cases.

### `return` semantics

- **Any `return` terminates the enclosing graph activation immediately**, including from inside cycles, loops, and `sequence` branches. Remaining scheduled work in that activation is discarded and resources owned by its region tree are cleaned up per value-class rules.
- **`return` is allowed while parallel fork regions are still active and unjoined.** Outstanding fork branches are cancelled/abandoned as part of activation termination. (This supersedes the previous runtime rule that rejected `return` while an unjoined fork region was active.)
- A listener activation is its own activation/entrypoint (per the existing listener isolation rules): `return` in a listener completes that listener activation, not sibling or parent/root activations.

### Graph-variable concurrency

- Conflicting concurrent `var_set` writes are permitted in v1; the committed value is the last write to commit (scheduling-dependent/nondeterministic), with a structured `variable_conflict` warning.
- There is no static rejection of conflicting variable writes in v1. Explicit synchronization/atomic resource operations may be added later.
- Single-branch/sequential writes are deterministic.

### Determinism guarantees

- **Deterministic**: pure-node outputs given inputs; queue FIFO order and exactly-once pop; map key iteration order (lexicographic); sequential activation ordering; signal listener dispatch order in `sequence` mode (registration/declaration order); diagnostics ordering; trace/record ordering within a single sequential execution.
- **Not promised**: scheduling order of independent ready tasks/parallel fork branches; completion order of parallel listeners (the emitter still waits for all); the `variable_conflict` winner; thread-pool/worker assignment; timing/performance.
- Parallel execution may interleave trace/record/warning events by completion order; each event retains its stable fields/context.

### Idle, deadlock, and external event sources

- The runtime parks while suspended work exists and a live external wakeup source (e.g. a live event component whose body/loop is alive) could deliver events or completions.
- Deadlock is reported only when no runnable work, no live external source, and no pending wakeup remain.
- Cancellation/timeout while parked still terminates the run and cleans up sources.
- A component that has returned/failed/exited is no longer a live source.

### Graph-node and queue component lifecycle

- Each graph-node invocation creates a fresh runtime/activation: its graph variables, queues, and component sessions are instantiated per invocation.
- Queue items are canonical data appended through `add_to_queue` and drained by at most one configured-language component per queue. Full/closed queues route structured `Error` (`queue.full`/`queue.closed`) with the rejected item in `details.job`; `close_queue` marks producer completion.
- The old callable/job/await/`callable_runner` machinery and persistent-session inbox/reply protocol are retired.
- Live event components are activation-scoped; graph-node calls, listener activations, and sibling fork branches receive their own instances as specified by the event-component contract.

### Pure-node contract

- `exec 0/0` nodes are side-effect free and deterministic; they must not depend on hidden state or produce observable effects (stdout/stderr/trace side effects from pure providers are contract violations, not language features).
- On-demand evaluation, memoization, and fusion are implementation strategies; they must not change results or observable effects. Evaluation count and timing are not observable semantics.
- Effect/capability enforcement beyond this is additive (1.4).
