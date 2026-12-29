# Manual IDE Verification List

This build environment has no desktop session, so `saber-ide` GUI behavior cannot be
driven or screenshot-verified here (no `cosmic-screenshot`). Any IDE-side visual or
interactive changes made during the frozen-semantics implementation sprint are listed
below for manual verification by the maintainer.

Automated checks (builds/unit tests) will still be run where possible.

## Pending manual verification

### Queue/event-component redesign (2026-12-29) — saber-ide `02bd32e`/`bdf631c`

- No Stateless/Persistent invocation toggle or `invocation` metadata remains in
  the New Node modal, Edit Contract modal, catalog editor, inspector, or hints.
- Event-component script contracts expose multi exec-in/out counts, editable
  `execIn`/`execOut` name arrays, and output `emitsOn` selectors; removing exec
  outputs clears orphaned ownership. Scaffolds show the single-`ctx` component
  ABI (`ctx.recv`/`try_recv`/`set_wakeup`/`emit`/`emit_at`; queue batches via
  `cmd.queue`/`typed_queue`) and plain scripts keep positional parameters.
- Variables editor creates/edits queue variables as explicit `queue<T>` with
  neutral/Python/Rust language rules (Python `queue<Value>`, Rust mapped type),
  capacity, and error-only `onFull`; `.vars` round-trips type/language/element
  metadata.
- Palette/builtins show `add_to_queue`/`close_queue`; old callable/job and
  queue_pop/queue_wait/activation/callable_runner/await controls are gone.
- Inspector shows exec pin names and output `emitsOn` ownership; diagnostics
  include new queue binding codes.

The older invocation/persistent/callable sections below are historical
verification notes for the superseded model.

### Schema v2 (`any` → `Value`) — saber-ide `impl/schema-v2`

- General variable type picker now offers `Value`, `list<Value>`, `map<string, Value>`
  instead of `any` variants.
- New signal modal defaults/placeholders and help text show `Value`; new signal outputs
  serialize `"type": "Value"`.
- New Rust node dialog helper text lists `Value` instead of `any`.
- Canvas pin labels and wire inspector fallback display `Value` when type metadata is
  absent.
- Newly scaffolded/imported `emit`, `listen`, `var_set`, `break_tuple` pins and
  Excalidraw pin defaults use `Value`.

### Catalog schema v1 in IDE core — saber-ide `impl/catalog-v1-ide`

- Primitive catalog nodes render on the canvas with builtin-style presentation;
  inspector shows kind `primitive` and detail `primitive · <intrinsic>`.
- Newly created catalogs/fragments include `"version": 1`.
- Catalog diagnostics now surface new schema v1 messages (version, `types`,
  primitive contract mismatches, value classes, effects, invocation).
- Catalog editor Visual mode initially had no dedicated editing controls for
  primitive-specific fields (`intrinsic`) or nominal `types`; raw JSON editing
  preserved them. **(Superseded by the `impl/ide-ui-catalog` Types/metadata and
  `impl/ide-ui-picker-inspector` picker sections below.)**

### IDE authoring modals (Batch 1 UI) — saber-ide `impl/ide-ui-authoring`

- New Node modal: Stateless/Persistent toggle for Python/Rust non-abstract nodes;
  choosing Persistent checks exec in/out; switching to Graph or toggling Abstract
  hides/resets it; validation errors show when exec is unchecked while persistent.
  Error pin section shows editable name and read-only `"Error"` type; focus/hint
  cycling no longer includes a dead error-type target. Helper text lists `Value`,
  `Error`, `Result<T>`, nominal/type-param types; persistent scaffolds include the
  leading `inbox` parameter and metadata `"invocation": "persistent"` + error `"Error"`.
- Edit Node Contract modal: Invocation control only for script nodes (Persistent
  checks exec in/out; graphs stay stateless). Effects field clears/disables for pure
  `0/0` with hint. Type parameters field saves/removes `typeParams` and drops stale
  `typeConstraints` for removed params. Pin rows include a clickable/keyboard
  `class: Auto` valueClass selector (Space/arrows cycle) with live validation; pin
  type edits revalidate the class. Error pin type is read-only `"Error"`; legacy
  `"string"` normalizes on write.
- Hint mode: new-node invocation toggle hint, edit-contract invocation group,
  effects/type-params/value-class hints; removed error-type focus hints.

### Catalog editor Types editor and metadata — saber-ide `impl/ide-ui-catalog`

- Catalog editor Visual toolbar shows node and type counts; `+ Add node` remains
  fragment-hidden.
- Visual tab now has a collapsible **TYPES** section above node cards with `+ Record`,
  `+ Enum`, `+ Alias` actions. Fragments show an explanatory note instead of type
  controls.
- Adding a type creates `NewType` / `NewType2` etc. with a focused name input; leaving
  focus keeps the generated name, typing replaces it.
- Type cards provide name input, `record`/`enum`/`alias` kind selector, `typeParams`
  input, up/down/remove buttons, and inline PascalCase/reserved/duplicate name hints.
  Record cards show ordered field rows; enum cards show variant rows with nested
  optional fields (unit variants omit `fields`); alias cards show a target type input.
- Type validation errors appear in the catalog file-issues banner.
- Node cards for script/graph nodes now include: Invocation toggle for non-abstract
  script nodes (Persistent auto-sets exec 1/1), Effects field (disabled for pure `0/0`
  with hint), typeParams field, read-only error type `Error` (legacy `"string"`
  normalizes on write), and per-pin `class: Auto/...` selector buttons.
- Primitive catalog entries show `primitive` + `intrinsic: …` badges and a read-only
  fixed-contract summary; no kind toggle/contract editors are shown, only Comment remains
  editable (rename/reorder/delete still work). Kind conversion attempts are refused with
  a status message.
- Keyboard: `Tab`/`Shift+Tab` cycles Search → type fields → expanded node fields;
  `Space`/`Enter`/arrows cycle Invocation, pin valueClass, and type kind selectors;
  `Escape` clears focus.
- Raw JSON mode round-trips types and metadata edits; Visual mode re-parses raw `types`
  edits.

### Intrinsic picker, inspector metadata, diagnostics & node tests — saber-ide `impl/ide-ui-picker-inspector`

- Catalog editor Visual toolbar shows `+ Add primitive` for non-fragment catalogs next to
  `+ Add node` (hidden in fragments and JSON mode). It opens an `Add primitive node`
  modal with search input, namespace section headers, intrinsic id, signature/metadata
  hint, and a `partial` badge where applicable.
- Picker keyboard: typing filters; Up/Down wrap; PgUp/PgDn jump pages; Home/End jump;
  Enter inserts; Esc cancels; the visible window updates (`Showing X–Y of N`). Loading
  shows `Loading built-in primitive catalog…`; unavailable shows the backend message
  with Retry/Cancel and caches the unavailable state until Retry.
- Selecting an entry closes the modal, appends the primitive under a generated unique
  key (`int_add`, `int_add_2`, …), keeps existing nodes/metadata/types/version/order,
  expands the new card, shows a status line, and updates validation. Fragment/malformed
  insertion errors appear inline and in the status bar. Dialog hint mode surfaces
  Add primitive / Retry / Load / Cancel.
- Inspector CONTRACT and METADATA sections show invocation (`persistent session`),
  effects, type params, constraints, compact catalog `Types` list, and primitive
  contract summaries; pin rows show `class: <valueClass>` only when explicitly set and
  error pins show `Error`. Selected-node header shows `primitive` for primitive nodes.
- Tests section is available for primitives and non-abstract scripts (graph/builtin/
  abstract show `Select a node before running tests`). Node Tests output modal and
  inspector inline results now render parsed reports: suite/case status, messages,
  expected/actual, and structured error/blame/details/trace lines.
- Bottom diagnostics panel shows `category · code` with a muted
  `blame: … · details: …` suffix; inspector DIAGNOSTICS shows blame/details/trace lines
  (truncated). Catalog editor issue strings show `code: message`.
