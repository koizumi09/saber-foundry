# Repository split

The compiler and IDE now live in separate repositories.

## Repositories

- **Compiler** (`saber-foundry`): Rust compiler/CLI/runtime (`saber` binary), compiler tests, and compiler fixtures. The retired Python implementation is preserved on the `legacy-python-compiler` branch.
- **IDE** (`saber-ide`): Svelte frontend, Tauri host, PTY terminal, IDE state/tests, and IDE test fixtures.
- **Shared schema** (`saber-schema`): language-neutral schema consumed by both repositories.

## Boundary

- The compiler is the Rust `saber` binary; the IDE invokes it out of process and consumes its CLI JSON/JSONL output.
- IDE launch-path migration to the Rust binary is deferred while the IDE itself is ported; the legacy Python launch path exists only on the preserved compiler branch until then.
- IDE tests read fixtures from the IDE repository's own `tests/fixtures/`.

## Shared schema

`type-system.json` is the first shared schema. It defines canonical primitives, resources, containers, Rust mappings, defaults, and type-picker options/keywords. The compiler mounts the schema at `schema` and the IDE mounts it at `schema` as git submodules.

Drift-sensitive type-system changes should be made in `saber-schema`, then both repositories should update their submodule pointers together.
