# Canonical floor conformance vectors

`semantics_v1.json` is the versioned, language-neutral vector file for the
frozen canonical floor operations in `schema/intrinsics.json` (Frozen
Semantics 1.2, plus 1.3 stable error codes and 1.4 nominal wire shapes and
checked `Value` casts). `crates/saber-wire/tests/conformance.rs` is the Rust
runner; future backends should load the same file and produce identical
results.

## Top-level document

```json
{
  "schemaVersion": 1,
  "semanticsVersion": 1,
  "description": "...",
  "valueEncoding": "...",
  "nominalTypes": { ... },
  "cases": [ ... ]
}
```

- `schemaVersion` is the vector document schema version (currently `1`).
- `semanticsVersion` must equal `saber_schema::CANONICAL_SEMANTICS_VERSION`.
- `nominalTypes` is optional; when present it declares map entries keyed by
  nominal type name, in the Frozen Semantics 1.4 declaration shape used by
  `.saber` catalogs:

  ```json
  "Point": {
    "kind": "record",
    "fields": [{ "name": "x", "type": "int" }]
  },
  "Shape": {
    "kind": "enum",
    "variants": [
      { "name": "Empty", "fields": [] },
      { "name": "Rect", "fields": [{ "name": "width", "type": "float" }] }
    ]
  },
  "Score": { "kind": "alias", "type": "int" }
  ```

  Optional `typeParams` arrays are supported for generic nominal declarations.
  Types are parsed with the nominal registry's type context; declarations are
  predeclared before field parsing, so forward references and recursive nominal
  types are supported.

## Canonical value encoding

Values are encoded as a small tagged JSON tree (not a protobuf or SQL value):

| kind | shape | notes |
|---|---|---|
| `null` | `{"kind":"null"}` | only admitted where type is `Value` |
| `bool` | `{"kind":"bool","value":true}` | |
| `int` | `{"kind":"int","value":-9223372036854775808}` | signed 64-bit |
| `float` | `{"kind":"float","value":1.5}` or `{"kind":"float","bits":"3ff8000000000000"}` | finite only; `bits` is 16 hex digits of the IEEE-754 double bit pattern (use it for `-0.0` and values above `2^53`) |
| `string` | `{"kind":"string","value":"hé🌍"}` | UTF-8 JSON string |
| `bytes` | `{"kind":"bytes","hex":"68c3a9"}` | lower-case hex byte string |
| `list` | `{"kind":"list","items":[ ... ]}` | canonical order preserved |
| `map` | `{"kind":"map","entries":[["key", value], ...]}` | decoded into a key-sorted map; map equality is order-independent |

## Case shape

```json
{
  "id": "int-div-neg-pos",
  "intrinsic": "int.div",
  "typeArgs": [],
  "inputs": [
    { "kind": "int", "value": -7 },
    { "kind": "int", "value": 2 }
  ],
  "expect": {
    "outputs": [{ "kind": "int", "value": -3 }]
  }
}
```

- `id` is stable and unique across the file.
- `intrinsic` is one of the 40 built-in intrinsic IDs in `schema/intrinsics.json`.
- `typeArgs` are concrete type strings (`"int"`, `"Value"`, `"list<int>"`,
  `"map<string, int>"`, or a name declared in `nominalTypes`) in the order of
  the intrinsic's `typeParams`; it is `[]` for non-generic operations.
- `inputs` are canonical values in pin order.
- `expect` has exactly one of:
  - `"outputs"`: array of expected canonical values (compared with deep
    canonical equality: exact floats, `-0.0 == 0.0` via IEEE value semantics,
    deep lists, order-independent maps);
  - `"error"`: `{"category": "...", "code": "...", "details": { ... }}`.
    `category` and `code` must match exactly. `details` is an optional
    **subset** match: every key/value present in the expected object must be
    present and match in the actual error details (nested objects are subset
    matched, arrays are matched element-wise).

## Coverage rules

The Rust runner asserts:

- every case `id` is unique and every `intrinsic` exists in the built-in catalog;
- every intrinsic has at least one successful (`expect.outputs`) vector;
- every intrinsic marked `partial: true` has at least one failure
  (`expect.error`) vector;
- `schemaVersion == 1` and `semanticsVersion == CANONICAL_SEMANTICS_VERSION`;
- every error code used in vectors is documented in the module-level code
  registry in `crates/saber-wire/src/semantics.rs`.

## Adding cases

1. Add a case object to `cases` in `semantics_v1.json` with a unique
   descriptive `id` (for example `<area>-<op>-<scenario>`).
2. Derive the expected value/error from the Frozen Semantics text and
   `schema/intrinsics.json`, not from a particular implementation's output.
3. If the case needs a nominal record/enum/alias, declare it under
   `nominalTypes` and reference it in `typeArgs` (for example
   `value.as<Point>` uses `"typeArgs": ["Point"]`).
4. Run the runner:

   ```sh
   cargo test -p saber-wire --test conformance
   ```

5. If a new stable error code is introduced, document it in the code registry
   table at the top of `crates/saber-wire/src/semantics.rs`.
