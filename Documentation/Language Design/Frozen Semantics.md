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
- Resource handles (`queue`, `callable`, `job`) are never canonical data and never inhabit `Value` or `any`-like dynamic values.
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

### Persistent invocation (serialized session)

Nodes remain stateless by default. An explicit, language-neutral node-contract flag (conceptual name: persistent invocation; exact schema field TBD) opts a node into a single long-lived, serialized invocation session:

- **One live session per activation scope.** The first exec trigger starts the node normally in a dedicated long-lived worker/session (not the fresh-namespace worker pool and not shared across nodes). A persistent node's event loop/body may block its own branch for the lifetime of the loop. Nested graph-node activations get their own session.
- **Later triggers are messages.** While a session is alive, subsequent exec triggers to that node in the same scope (including from sibling fork branches) do not spawn fresh copies or fresh invocations. Each trigger snapshots its input pin values at trigger time and enqueues a canonical message to the live session, serialized FIFO per session.
- **Operation payloads are canonical data.** A trigger carries metadata and an operation ID plus arguments as canonical input values (e.g. nominal op record / `Value`), never a raw language callable or resource handle on a script pin. The persistent node resolves the operation ID locally against functions in its declared `files`/helpers and dispatches on its loop thread. A shared helper referenced by multiple nodes is code identity only; nothing callable crosses the worker boundary.
- **Receive hook / inbox.** Runtime delivers messages into the live session through a defined inbox/wakeup convention exposed by the worker protocol; the persistent node's code integrates that inbox with its event loop (e.g. scheduling dispatch on the loop thread) so messages are handled while the loop runs.
- **Per-trigger continuation.** Each triggered activation suspends cooperatively (never blocking a scheduler thread) until its message is handled and the node produces that trigger's normal exec continuation and data outputs. Request/reply is the default; per-operation fire-and-forget may be added where needed. A handler failure routes through the node's error pin for that trigger if present; a fatal loop failure closes the session and fails waiting triggers. Timeout/external cancellation remain run-level termination.
- **Lifetime.** When the node body/loop returns, the owning activation completes and the session closes; the loop must exit via its own condition (e.g. close operation or all windows closed) so structured regions/`join` can complete. Later triggers in that scope after closure fail with a session-closed error; a new activation gets a new session. Scope failure/cancellation/timeout hard-terminates the persistent worker and performs teardown.
- **Conceptual boundary:** this is not persistent node state between activations. The event loop lives only for the live invocation's lifetime; the node contract is the same every activation, and all operations still use the canonical contract/failure rules.

### Persistent node author ABI (locked)

- **Opt-in:** node contract `"invocation": "persistent"` (omitted/`"stateless"` is the default). Persistent nodes require an exec interface (currently `exec {in: 1, out: 1}`).
- **Function signature:** a persistent script function takes one extra leading `inbox` parameter before its declared input pins: Python `def node_name(inbox, *inputs): ...`; Rust `fn node_name(inbox: &mut Inbox, ...) -> ...`. Return/output conventions otherwise match stateless nodes (single value, tuple for multiple outputs, `()` for none).
- **First trigger (session owner):** the first exec trigger calls the body with that trigger's inputs as normal arguments. The body may block its own loop thread for the lifetime of the loop. When the body returns, the session closes and that owning activation completes with the body's return value as its outputs. An exception/panic escaping the body is a fatal loop failure: the session closes, the owner fails, and all waiting triggers fail.
- **Later triggers (messages):** each later trigger in the same scope snapshots its inputs and enqueues a FIFO message to the live session; it never spawns a new invocation. Its activation suspends cooperatively until a reply or failure for that trigger arrives.
- **Message:** `id` is an opaque trigger/request id; `op` is the operation ID, taken from a declared input pin named `op` when present (any canonical value: `string` is typical, nominal op records/`Value` also allowed) and absent/null otherwise (the `op` pin remains part of `inputs`); `inputs` exposes all pinned input values by pin name and `args` in pin order. Only canonical data is carried; nothing callable or resource-like crosses the boundary. The node resolves `op` locally against functions in its declared helpers/files.
- **Inbox API (Python and Rust):**
  - `recv()` — blocks the node's own loop thread (never a scheduler thread) until the next message;
  - `try_recv()` — non-blocking, returns the next message or none;
  - `set_wakeup(callback)` — optional notification invoked on the worker's I/O thread when a message arrives, so a node running its own event loop (asyncio, Tk, Qt, custom) can schedule work onto its loop thread and drain with `try_recv()`. The callback must only signal and must not block or handle the message itself.
- **Per-trigger continuation:** `msg.reply(...)` completes that trigger's activation: its data outputs are produced (same shape convention as returns; Rust mirrors with tuple/value conversions) and its normal exec continuation fires. `msg.fail(message)` is a catchable per-trigger failure (`category: "invocation"`, `code: "handler.error"`): it routes to that trigger's error pin if present, otherwise fails only that trigger's activation, and does not close the session. Fatal loop failures close the session and fail the owner and all waiting triggers. Timeout/external cancellation remain run-level termination.
- **Closed sessions:** triggers after the session has closed fail with catchable `category: "invocation"`, `code: "session.closed"`. A new activation gets a new session.
- **Request/reply only in v1**; per-operation fire-and-forget is additive later.
- **Worker transport:** persistent sessions use a dedicated long-lived worker per session (not the fresh worker pool) and bump the worker protocol to v4 with session start / trigger / reply / complete / cancel frames; the embedded Python and generated Rust workers provide the inbox via an I/O reader thread and in-process message queue.
- **Scheduling:** a live (not closed/dead) session counts as an external wakeup source for idle/deadlock handling; scope return/failure/cancel/timeout hard-kills the worker and tears down pending triggers.

### Stateless invocation contract (default)

Every non-persistent node invocation is `(contract, input values) -> output values | structured failure`, with fresh state per call. Python runs in a fresh namespace, Rust in a fresh worker call/process, graph nodes in a fresh activation/runtime. Node-internal mutation is invisible outside the call.

- **Inputs and defaults**: inputs are named and bound by name. *Absent* (no wire/value supplied) uses the declared `default` if present — validated/canonicalized with the contract and freshly materialized per invocation — otherwise it is a missing-input failure. *Explicit `Null`* is a real value allowed only where the type admits it (`Value` today) and is never treated as "use the default."
- **Outputs** are produced as an ordered tuple by pin order. Malformed/partial output values fail the invocation.
- **Logical canonical boundary**: even in-process floor primitives validate types/canonical values, apply canonical coercion, and honor failure/ownership rules identically to a byte-encoded worker boundary. Physical protobuf encoding applies only at worker boundaries.
- **Boundary rule**: only canonical data values cross script/worker boundaries. Resources are graph-interface-only, never serialized, never inside `Value`. `int` may widen to `float` where `float` is expected; `bool` never acts as `int`/`float`; all other mismatches fail. Error objects and resources do not inhabit `Value`.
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
- Dispatch is static by default via monomorphization; explicit dynamic dispatch uses the `callable` resource where needed. No open-ended trait solver.
- `mock` values are test/placeholder metadata on abstract node outputs only; never on primitives.

### Value classes

Five frozen classes:
- `copy` — freely copyable scalar values: `bool`, `int`, `float`.
- `immutable` — immutable shareable values with cheap logical copy/COW: `string`, `bytes`, `list<T>`, `map<string,T>`, records, enums, `Value`, `Result<T>`.
- `shared` — cloneable handle to synchronized orchestrator state: `queue`, future services/signals-as-resources.
- `affine` — at most once, may be dropped with cleanup: future open streams/files/subscriptions.
- `linear` — must be consumed exactly once: `job`, capability tokens.

Metadata and mappings:
- Canonical data types have fixed intrinsic value classes derived by type kind.
- Resource declarations/pins carry explicit `"valueClass"` metadata; graph-interface pins may declare it. Script pins still reject all resource types.
- Existing resources: `queue` = `shared`; `job` = `linear`; `callable` = `immutable`/shareable reference.

Ownership rules on wires (enforced progressively by binder/dataflow verifier):
- Fan-out allowed for `copy`/`immutable` (logical copy) and `shared` (cloned synchronized handle); `affine`/`linear` reject implicit fan-out unless an explicit split/clone/consume operation exists.
- Fork capture: `copy`/`immutable` get isolated private copies on first read; `shared` may cross with synchronized operations; `affine`/`linear` cannot enter parallel branches without explicit transfer/consumption.
- Join: ownership of branch-produced values transfers through the join; affine/linear values must satisfy consumption on every path reaching the join.
- Loops/back-edges and graph variables get fixed-point consumption/state checking; graph variables hold canonical data or shared resource handles, not linear/affine without explicit state discipline.
- Return/failure/cancel unwinds the region tree: `affine` gets deterministic cleanup/drop; `linear` must be consumed on all exits or use defined cancellation-as-consumption semantics.
- The current binder enforces the subset already implemented (job fan-out rejection, resource rejection at script boundaries); the verifier generalizes it.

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

- The runtime parks while suspended work exists and a live external wakeup source (e.g. a persistent node session whose loop is alive) could deliver messages or completions.
- Deadlock is reported only when no runnable work, no live external source, and no pending wakeup remain.
- Cancellation/timeout while parked still terminates the run and cleans up sources.
- A persistent session that has closed/returned is no longer a live source.

### Callable and graph-node lifecycle

- Each callable invocation of a graph node creates a fresh runtime/activation: its graph variables, queues, scopes, and any persistent sessions are instantiated per invocation.
- A job whose owner runtime is no longer alive resolves with a structured `owner graph is no longer alive` failure when consumed. Lazy vs eager dead-job pruning is an implementation detail, not semantics.
- Frozen callable inputs snapshot canonical values (deep copy mutable values, shared handles shared); unfrozen inputs evaluate in the owner's still-live scope, and concurrent mutation races are explicitly unspecified.
- Callable errors are captured on the job; `callable_runner` records the error and continues its loop; the failure surfaces at `await` / error exec routing per 1.3. Unawaited job errors do not terminate the runner loop.
- Multiple queue runners are exactly-once, but fairness and ordering between concurrent runners are not promised.

### Pure-node contract

- `exec 0/0` nodes are side-effect free and deterministic; they must not depend on hidden state or produce observable effects (stdout/stderr/trace side effects from pure providers are contract violations, not language features).
- On-demand evaluation, memoization, and fusion are implementation strategies; they must not change results or observable effects. Evaluation count and timing are not observable semantics.
- Effect/capability enforcement beyond this is additive (1.4).
