# Saber Foundry

Saber Foundry is a visual polyglot orchestrator: you describe program logic as Excalidraw flowcharts, implement nodes as ordinary functions, and compile/run the graph with a small Python runtime. Its design is inspired by Unreal Engine Blueprints, Excalidraw, and system design diagrams.

![Saber Foundry Introduction Flowchart](Documentation/Diagrams/visual_polyglot_orchastrator.png)

## V1 scope

V1 is a Python-first, Linux/macOS/Windows desktop IDE plus a headless CLI:

- Standard `.excalidraw` graph files (no vendor-specific semantic metadata)
- Node catalog in `.saber` files
- Nodewise unit tests in sibling `.tests` files
- Python base nodes and reusable graph nodes
- CLI run with named graph inputs, JSON outputs, and structured errors
- IDE canvas with node search, wiring, docstrings, interface editing, undo/redo, and node-test results
- Python is the only supported node language in V1; protobuf/multi-language workers are future work

## Requirements

- Python 3.14+
- Node.js 22+ (for building/developing the IDE)
- Rust + Tauri prerequisites (for building/developing the desktop app)

## Install

From the repository root, install the Python CLI/runtime so the desktop app can find the backend when it is not running from the source tree:

```bash
pip install -e .
# or: pip install .
```

Verify:

```bash
saber --help
```

The IDE also works in a development checkout without installing the backend because it falls back to `src/`; the packaged app requires the pip-installed backend (or `SABER_FOUNDRY_PYTHONPATH=/path/to/src`).

### Run the IDE in development

```bash
cd ide
npm install
npm run tauri dev
```

Use **File → Open Project…** and choose a project directory containing a `.saber` catalog. Existing example projects live under `examples/` and `tests/fixtures/project/`.

Build a release bundle (Tauri config/V1 target platform) with:

```bash
cd ide
npm run tauri build
```

Environment overrides:

- `SABER_PYTHON` — Python interpreter to use (default probes `python3`, `python`)
- `SABER_FOUNDRY_PYTHONPATH` — explicit backend `src/` directory
- `SABER_RUN_TIMEOUT_SECS` — graph run timeout (default 30)

## Project files

A project is a directory tree:

- `*.excalidraw` — graphs
- `**/.saber` — node catalogs in the directory they belong to
- `**/.tests` — nodewise test suites next to the `.saber` that defines the nodes

`.saber` only contains node catalog metadata:

```json
{
  "nodes": {
    "add": {
      "kind": "script",
      "language": "python",
      "languageVersion": "3.14",
      "script": "scripts/math.py",
      "exec": { "in": 0, "out": 0 },
      "inputs": [
        { "name": "x", "type": "int" },
        { "name": "y", "type": "int" }
      ],
      "outputs": [
        { "name": "sum", "type": "int" }
      ]
    }
  }
}
```

The Python function is named after the node (`add`). Pins map to inputs/outputs positionally by catalog order and by name in tests/CLI.

### Graph semantics

- Node titles are Excalidraw bound text on the node rectangle
- Exec pins are diamonds; data pins are circles
- Wires are Excalidraw arrows with bindings to pins
- `start` data output pins declare graph inputs, labelled `name: type`
- `return` data input pins declare graph outputs, labelled `name: type`; any graph may use `return`
- `literal` is a pure built-in node with an inline Python-literal text input
- `branch` routes exec flow using a boolean condition

## Running graphs from the CLI

```bash
saber run examples/reference.excalidraw
saber run graph.excalidraw --input x=21 --input name=Alice
saber run graph.excalidraw --input x=21 --json
```

- `--input NAME=VALUE` is repeatable; values use Python literal syntax with a raw-string fallback
- Graph inputs are the `start` data output labels
- Graph outputs are the `return` data input labels
- `--json` emits one JSON document with `ok`, `outputs`, captured `stdout`/`stderr`, `diagnostics`, `error`, and execution `records`
- Exit codes: `0` success, `1` compile/usage/input error, `2` runtime error
- Runtime failures include the failing node and the user-code traceback on stderr (and in `error.traceback` in `--json` mode)

## Nodewise unit tests

Tests live in `.tests` beside the `.saber` catalog:

```json
{
  "nodes": {
    "add": [
      {
        "name": "adds two ints",
        "inputs": { "x": 2, "y": 3 },
        "outputs": { "sum": 5 }
      },
      {
        "name": "rejects bad input",
        "inputs": { "x": "2", "y": 3 },
        "raises": {
          "type": "TypeError",
          "messageContains": "unsupported"
        }
      }
    ]
  }
}
```

Case expectations are exactly one of:

- `outputs`: expected normal output values keyed by output pin name
- `raises`: exception type name or `{ "type": ..., "messageContains": ... }`
- `error`: error-pin failure expectation for nodes with an `error` output (`{ "messageContains": ... }` or a substring)

Comparison is strict (`True` is not `1`). Graph nodes are tested through their start/return interface; script nodes call the named function directly. Each node suite runs in an isolated worker process with a timeout.

Run suites from the CLI (`--root` defaults to the current directory):

```bash
saber test
saber test --root examples
saber test --node add --json
saber test --timeout 10 --json
```

`saber test` exits nonzero if any suite fails or errors. In the IDE, select a node and use the **Tests** section in Node Details to add/edit/run cases; failing nodes are highlighted orange on the canvas. Test results are session state (not persisted into graph/catalog files) and are invalidated when tests are edited.

## IDE features

- Project tree, node search, canvas zoom/pan, connect/delete/duplicate-free editing
- Start/return graph interface editing in Node Details
- Python docstrings shown for selected script nodes
- `Create Base Node` wizard (`N`) and `New Graph` (`G`) creation
- `Use as Node…` converts a graph into a reusable graph-node catalog entry
- Wire routing: curved by default, orthogonal (Excalidraw `elbowed` + `fixedSegments`) optional; waypoints via double-click
- Undo/redo (`Ctrl/Cmd+Z`, `Ctrl/Cmd+Shift+Z`/`Ctrl+Y`, toolbar buttons) for graph document edits
- Recent projects, custom unsaved-change confirmation
- Run output panel with exit code, duration, interpreter, stdout/stderr
- Backend status pill + actionable banner when Python/backend is missing

## Development tests

```bash
# Python compiler/runtime/CLI/test-runner
PYTHONPATH=src python3 -m unittest discover -s tests

# Frontend
cd ide
npm test
npm run check
npm run build

# Tauri host
cargo test --manifest-path src-tauri/Cargo.toml
```

Tests use frozen fixtures under `tests/fixtures/project/` so the `examples/` directory can remain a local playground.

## Known V1 limitations

- Node functions are Python only
- Tests are declarative input/output/error cases (no native pytest sidecars)
- Orthogonal wire routing is deterministic but not obstacle-avoiding
- Inner-graph opening/tabs and editing a nested graph in place are not implemented
- Undo/redo covers the open graph document; filesystem/catalog operations and test-file edits are not in the graph undo stack
