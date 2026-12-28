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
