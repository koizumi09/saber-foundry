# Self Representation

**Saber Foundry must always remain expressible in Saber.**

The long-term goal is for Saber's own backend pipeline — parsing, extraction, catalog loading, binding, validation, execution — to be authored as a Saber graph and run by a minimal host kernel. We are not building that graph yet.

This document is the architectural rule that keeps it possible. As the system grows, no feature may quietly depend on host-only behavior that cannot be represented natively in a Saber graph.

## The Three Layers

1. **Kernel** — the irreducible execution mechanics:
   - entry (`start`, and later graph inputs/outputs)
   - control flow (`branch`, exec traversal)
   - data resolution (pull semantics, output caching)
   - node invocation and wiring
   - failure propagation (once designed)
2. **Base nodes** — leaf operations implemented in a real language and declared through `.saber` metadata. Leaves are allowed to be code; that is what nodes are.
3. **Orchestration** — everything about how work is sequenced, validated, transformed, and routed. This belongs in an Excalidraw graph.

Rule of thumb: **if it describes composition, topology, decisions, or validation flow, it should be expressible as orchestration. If it is an atomic operation, it is a base node. Only execution mechanics may live in the kernel.**

The bootstrap host runtime is allowed to exist. It is the seed, not the system architecture.

## Rules for Building Forward

### 1. Inputs enter through explicit graph ports

No subsystem may rely on hidden ambient input:

- no reading `sys.argv` from inside orchestration
- no implicit current-working-directory assumptions
- no hidden environment/config globals
- no closed-over Python values

Anything the graph needs must arrive through `start` / `graph_inputs` or through an explicit base node whose inputs are on its pins. If a value affects control or data flow, it must be drawable.

### 2. Values crossing boundaries have declared, portable types

Every pin-to-pin value must have a type that can be defined independently of Python and serialized for cross-language communication.

- Expected errors or future features may not pass Python object identities, closures, file handles, or module state through pins.
- Complex stages must expose named struct types (for example `Scene`, `SpatialGraph`, `Catalog`, `BoundGraph`, `Diagnostic[]`, `Result<…>`) or another explicit portable representation.
- In-process Python may optimize the implementation, but the contract must not depend on that optimization.
- If a value cannot be given a portable type yet, that is a known gap to close before the stage is considered natively representable.

### 3. Failures are graph data or graph control flow

Expected failures must be visible to the graph:

- validation errors and diagnostics travel as values or failure pins
- a graph can branch on success/failure and print/report errors itself
- host `try`/`except` is for catching unexpected kernel faults at the boundary, not for orchestrating ordinary error paths

`ExecutionError`, `SceneError`, and `CatalogError` being raised through host code is an implementation detail, not the final contract.

### 4. Effects and ordering are explicit

- Side effects and sequencing are represented by exec pins.
- Pure transformations are identified by the absence of exec pins.
- No hidden ordering may exist behind the scenes. If step B must happen after step A, there is an exec path (or a data dependency) showing it.

### 5. Outputs and status leave through the graph

Program output, diagnostics, and exit status must be expressible as graph outputs or explicit output nodes.

The CLI should eventually be a thin shell that:

1. installs the kernel,
2. supplies graph inputs,
3. runs the system graph,
4. maps the graph's result to process output and exit code.

It should not orchestrate pipeline stages directly.

### 6. No hidden host superpowers

Any new capability should be asked: **"Can this be a base node with `.saber` metadata and pin types?"**

If a feature seems to require special Python-side privileges (custom state held by the CLI, special-case host orchestration, implicit file access with no path input), prefer redesigning the boundary instead of adding the privilege. Global services that every graph needs can be modeled as explicit inputs or documented kernel services.

### 7. Library logic is still leaf code

It is completely valid for a self-represented compiler graph to have base nodes whose scripts are Python wrappers around parser, extractor, binder, or runtime functions. Base nodes are allowed to be real code in real languages. The requirement is that the **boundaries and orchestration** are native Saber, not that every internal loop is a node.

### 8. Kernel growth is deliberate

If something truly cannot be represented in the layers above, it may become a kernel primitive — but only after:

- documenting why it is irreducible,
- keeping the primitive as small as possible,
- making sure it can itself be reasoned about through explicit ports and control flow.

Built-in `start` and `branch` are examples of legitimate kernel primitives.

## Review Checklist

Before accepting a new backend feature, ask:

- [ ] Where do its inputs come from? Are they explicit pins or graph inputs?
- [ ] What are the input/output types? Are they portable and serializable?
- [ ] How are expected failures represented? Can a graph branch on them?
- [ ] Are side effects and ordering shown with exec pins?
- [ ] How does it produce output / exit status?
- [ ] Could its stage be wrapped as a base node with `.saber` metadata?
- [ ] Is any host-only state, exception, file handle, or object identity crossing a boundary?
- [ ] What would its node signature and graph topology look like in a self-representation graph?

If the last question cannot be answered cleanly, fix the contract before building around it.

## Current Snapshot (2026-12-28)

This is a status marker, not a permanent exception. Future work should reduce these gaps rather than add to them.

**Already graph-shaped:**

- Pipeline boundaries align with stages:
  `load_scene -> extract_graph -> load_workspace -> bind_graph -> run_stateless_graph`
- Diagnostics are structured values in extraction and binding, and runtime
  failures are structured `Error` values carried on typed `Error` pins or graph
  control flow (`category`, `code`, `blame`, `details`).
- Execution control and pure data pulls are distinct and explicit.
- Floor primitives are declared `.saber` `kind: "primitive"` entries with
  portable contracts, listed by `saber builtins`, and executed in-process
  through the language-neutral floor provider.
- Boundary values use the portable schema-v1 type system (`Value` replaces
  `any`; nominal records/enums/aliases, `Result<T>`, `Error`); resource handles
  stay kernel-managed and never enter `Value`.
- `.saber` metadata and `.excalidraw` files are already the native formats;
  persistent script sessions use an explicit `inbox` capability and message
  protocol rather than hidden node state.

**Known gaps preventing an honest self-representation graph today:**

| Gap | Current state | What closes it |
| --- | --- | --- |
| Graph inputs | CLI passes `graph_path` and `root` from host args; `start` is exec-only and graph input defaults are not bound | `start` data outputs / `graph_inputs` with declared defaults (INV-29) |
| Graph outputs | Output is side-effectful stdout plus host exit code; no exit-status port | `graph_outputs` / explicit output nodes and status |
| CLI orchestration | The Rust host (`crates/saber-cli` pipeline) still orchestrates compile/run itself; host orchestration remains the bootstrap seed | Thin host shell invoking a system graph once representable |
| Self graph | Not authored yet | After gaps above: compiler pipeline `.excalidraw` + stage `.saber` metadata + parity tests |

When we do represent the system in a graph, the intended proof is parity: running the system graph on `reference.excalidraw`, `branch.excalidraw`, and invalid fixtures should produce the same output, diagnostics, and exit codes as the current direct pipeline.

## Bootstrapping

A self-represented Saber still needs a host kernel to start executing anything. That is expected.

- The host runtime is the bootstrap seed.
- The compiler graph may be compiled by the host, or eventually by another Saber graph.
- Compiling versus executing must remain separable so the compiler can inspect itself without recursively executing itself indefinitely.
- The goal is not "no host code"; the goal is **no hidden host architecture**.
