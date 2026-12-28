# Manual IDE Verification List

This build environment has no desktop session, so `saber-ide` GUI behavior cannot be
driven or screenshot-verified here (no `cosmic-screenshot`). Any IDE-side visual or
interactive changes made during the frozen-semantics implementation sprint are listed
below for manual verification by the maintainer.

Automated checks (builds/unit tests) will still be run where possible.

## Pending manual verification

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
- Catalog editor Visual mode has no dedicated editing controls yet for
  primitive-specific fields (`intrinsic`) or nominal `types`; raw JSON editing
  preserves them, and the visual node-kind toggle only converts script/graph.
  No primitive picker/creation UI was added.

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
