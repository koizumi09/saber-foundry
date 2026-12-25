# Repository split

The compiler and IDE now live in separate repositories.

## Repositories

- **Compiler** (`saber-foundry`): Python package, CLI, stateless runtime, compiler tests, and compiler fixtures.
- **IDE** (`saber-ide`): Svelte frontend, Tauri host, PTY terminal, IDE state/tests, and IDE test fixtures.
- **Shared schema** (`saber-schema`): language-neutral schema consumed by both repositories.

## Boundary

- The IDE invokes the compiler out of process via `python -m saber_foundry` and consumes CLI JSON/JSONL output.
- The IDE no longer assumes a repository-relative compiler checkout. It resolves the compiler from `SABER_FOUNDRY_PYTHONPATH` or from the active Python environment (`saber_foundry` package).
- IDE tests read fixtures from the IDE repository's own `tests/fixtures/`.

## Shared schema

`type-system.json` is the first shared schema. It defines canonical primitives, resources, containers, Rust mappings, defaults, and type-picker options/keywords. The compiler mounts the schema at `src/saber_foundry/_schema` and the IDE mounts it at `schema` as git submodules.

Drift-sensitive type-system changes should be made in `saber-schema`, then both repositories should update their submodule pointers together.
