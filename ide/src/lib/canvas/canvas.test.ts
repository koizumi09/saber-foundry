import { readFileSync } from "node:fs";
import { fileURLToPath } from "node:url";
import { describe, expect, it } from "vitest";
import { BUILTIN_NODES } from "../catalog";
import type { NodeDefinition, ProjectModel } from "../types";
import { importExcalidrawGraph, serializeCanvasGraph } from "./excalidraw";
import { createNodeAt, createNodeFromDefinition } from "./layout";
import { findDirectionalNode } from "./navigation";
import type { CanvasGraph, CanvasNode } from "./types";
import { validateCanvasGraph } from "./validation";
import { findBestEffortWirePairs, validateConnectionPins } from "./wiring";

function scriptDef(
  name: string,
  execIn: number,
  execOut: number,
  inputs: Array<{ name: string; type: string }> = [],
  outputs: Array<{ name: string; type: string }> = [],
  error: { name: string; type: string } | null = null,
): NodeDefinition {
  return {
    name,
    kind: "script",
    language: "python",
    languageVersion: "3.14",
    script: `scripts/${name}.py`,
    graph: null,
    exec: { in: execIn, out: execOut },
    inputs,
    outputs,
    error,
    catalogPath: "scripts/.saber",
    directory: "scripts",
    issues: [],
  };
}

const sourceDef = scriptDef("source", 0, 0, [], [{ name: "value", type: "int" }]);
const incrementDef = scriptDef(
  "increment",
  1,
  1,
  [{ name: "x", type: "int" }],
  [{ name: "result", type: "int" }],
);
const printDef = scriptDef("print", 1, 1, [{ name: "value", type: "int" }]);
const isPositiveDef = scriptDef(
  "is_positive",
  0,
  0,
  [{ name: "x", type: "int" }],
  [{ name: "result", type: "bool" }],
);
const isNegativeDef = scriptDef(
  "is_negative",
  0,
  0,
  [{ name: "x", type: "int" }],
  [{ name: "result", type: "bool" }],
);

function project(nodes: NodeDefinition[]): ProjectModel {
  return {
    root: "/project",
    entries: [],
    nodes,
    builtins: BUILTIN_NODES,
    catalogIssues: [],
    graphFiles: [],
  };
}

const referenceProject = project([sourceDef, incrementDef, printDef]);
const branchProject = project([
  sourceDef,
  incrementDef,
  printDef,
  isPositiveDef,
  isNegativeDef,
]);

const referenceRaw = JSON.parse(
  readFileSync(
    fileURLToPath(new URL("../../../../examples/reference.excalidraw", import.meta.url)),
    "utf-8",
  ),
);
const branchRaw = JSON.parse(
  readFileSync(
    fileURLToPath(new URL("../../../../examples/branch.excalidraw", import.meta.url)),
    "utf-8",
  ),
);

describe("canvas model and layout", () => {
  it("creates pins from a node definition including error pins", () => {
    const def = scriptDef(
      "foo",
      1,
      1,
      [{ name: "a", type: "int" }],
      [{ name: "result", type: "int" }],
      { name: "error", type: "string" },
    );
    const node = createNodeAt(def, 100, 100);
    expect(node.pins.filter((pin) => pin.kind === "exec" && pin.side === "output")).toHaveLength(2);
    expect(node.pins.filter((pin) => pin.kind === "data" && pin.side === "output")).toHaveLength(2);
    const errorExec = node.pins.find(
      (pin) => pin.kind === "exec" && pin.side === "output" && pin.isError,
    );
    const errorData = node.pins.find(
      (pin) => pin.kind === "data" && pin.side === "output" && pin.isError,
    );
    expect(errorExec?.ordinal).toBe(1);
    expect(errorData?.label).toBe("error");
    expect(errorData?.ordinal).toBe(1);
  });
});

describe("Excalidraw import / export", () => {
  it("imports the reference graph with no diagnostics", () => {
    const imported = importExcalidrawGraph(referenceRaw, referenceProject);
    expect(imported.diagnostics).toEqual([]);
    expect(imported.graph.nodes.map((node) => node.title).sort()).toEqual(
      ["increment", "print", "source", "start"].sort(),
    );
    expect(imported.graph.wires).toHaveLength(4);
    const validation = validateCanvasGraph(imported.graph, referenceProject);
    expect(validation).toEqual([]);
  });

  it("imports the branch graph and multiple exec labels", () => {
    const imported = importExcalidrawGraph(branchRaw, branchProject);
    expect(imported.diagnostics).toEqual([]);
    expect(imported.graph.nodes).toHaveLength(8);
    expect(imported.graph.wires).toHaveLength(9);
    const branch = imported.graph.nodes.find((node) => node.title === "branch")!;
    const execOuts = branch.pins.filter((pin) => pin.kind === "exec" && pin.side === "output");
    expect(execOuts.map((pin) => pin.ordinal)).toEqual([0, 1]);
    expect(validateCanvasGraph(imported.graph, branchProject)).toEqual([]);
  });

  it("roundtrips through serialization preserving topology and ids", () => {
    const imported = importExcalidrawGraph(referenceRaw, referenceProject);
    const serialized = serializeCanvasGraph(imported.graph);
    const again = importExcalidrawGraph(serialized, referenceProject);
    expect(again.diagnostics).toEqual([]);
    expect(again.graph.nodes.map((node) => node.id).sort()).toEqual(
      imported.graph.nodes.map((node) => node.id).sort(),
    );
    expect(again.graph.wires.map((wire) => wire.id).sort()).toEqual(
      imported.graph.wires.map((wire) => wire.id).sort(),
    );
    for (const node of imported.graph.nodes) {
      const match = again.graph.nodes.find((candidate) => candidate.id === node.id)!;
      expect(match.title).toBe(node.title);
      expect(match.pins.map((pin) => pin.id).sort()).toEqual(
        node.pins.map((pin) => pin.id).sort(),
      );
    }
    expect(validateCanvasGraph(again.graph, referenceProject)).toEqual([]);
  });
});

describe("validation", () => {
  const node = (id: string, title: string, definition: NodeDefinition | null): CanvasNode => {
    const base = createNodeFromDefinition(
      definition ?? scriptDef(title, 0, 0),
      0,
      0,
    );
    return { ...base, id, title, definition };
  };

  it("reports missing start", () => {
    const graph: CanvasGraph = {
      nodes: [node("other", "print", printDef)],
      wires: [],
    };
    const codes = validateCanvasGraph(graph, referenceProject).map((diag) => diag.code);
    expect(codes).toContain("start-missing");
  });

  it("warns on unconnected inputs, orphaned nodes and disconnected wires", () => {
    const start = createNodeFromDefinition(BUILTIN_NODES[0], 0, 0);
    const source = createNodeFromDefinition(sourceDef, 200, 0);
    const increment = createNodeFromDefinition(incrementDef, 400, 0);
    const print = createNodeFromDefinition(printDef, 600, 0);
    const startExecOut = start.pins.find((pin) => pin.kind === "exec" && pin.side === "output")!;
    const incrementExecIn = increment.pins.find(
      (pin) => pin.kind === "exec" && pin.side === "input",
    )!;
    const sourceValue = source.pins.find((pin) => pin.kind === "data" && pin.side === "output")!;
    const printValue = print.pins.find((pin) => pin.kind === "data" && pin.side === "input")!;
    const graph: CanvasGraph = {
      nodes: [start, source, increment, print],
      wires: [
        {
          id: "w-start",
          sourceNodeId: start.id,
          sourcePinId: startExecOut.id,
          targetNodeId: increment.id,
          targetPinId: incrementExecIn.id,
          kind: "exec",
          isError: false,
          dataType: null,
        },
        {
          id: "w-disconnected",
          sourceNodeId: source.id,
          sourcePinId: sourceValue.id,
          targetNodeId: print.id,
          targetPinId: printValue.id,
          kind: "data",
          isError: false,
          dataType: "int",
        },
      ],
    };
    const diagnostics = validateCanvasGraph(graph, referenceProject);
    const codes = diagnostics.map((diag) => diag.code);
    expect(codes).toContain("orphaned-node");
    expect(codes).toContain("disconnected-wire");
    expect(codes).toContain("unconnected-input");
  });
});

describe("w wiring and manual validation", () => {
  const start = createNodeFromDefinition(BUILTIN_NODES[0], 0, 0);
  const source = createNodeFromDefinition(sourceDef, 200, 0);
  const increment = createNodeFromDefinition(incrementDef, 400, 0);
  const print = createNodeFromDefinition(printDef, 600, 0);
  const graph: CanvasGraph = { nodes: [start, source, increment, print], wires: [] };

  it("connects all unambiguous pairs older to latest", () => {
    const result = findBestEffortWirePairs(graph, increment.id, print.id);
    expect(result.skippedAmbiguous).toEqual([]);
    const kinds = result.wires.map((wire) => wire.kind).sort();
    expect(kinds).toEqual(["data", "exec"]);
  });

  it("skips ambiguous exec outputs when a branch is the older node", () => {
    const branch = createNodeFromDefinition(BUILTIN_NODES[1], 800, 0);
    const branchGraph: CanvasGraph = { nodes: [branch, increment], wires: [] };
    const result = findBestEffortWirePairs(branchGraph, branch.id, increment.id);
    expect(result.wires).toEqual([]);
    expect(result.skippedAmbiguous.length).toBeGreaterThan(0);
  });

  it("rejects type mismatch and input fan-in", () => {
    const sourceOut = source.pins.find((pin) => pin.side === "output")!;
    const incrementIn = increment.pins.find((pin) => pin.side === "input" && pin.kind === "data")!;
    const incrementExecIn = increment.pins.find(
      (pin) => pin.side === "input" && pin.kind === "exec",
    )!;
    expect(validateConnectionPins(graph, sourceOut.id, incrementIn.id).ok).toBe(true);
    expect(validateConnectionPins(graph, incrementExecIn.id, incrementIn.id).ok).toBe(false);
    const connected: CanvasGraph = {
      ...graph,
      wires: [
        {
          id: "w",
          sourceNodeId: source.id,
          sourcePinId: sourceOut.id,
          targetNodeId: increment.id,
          targetPinId: incrementIn.id,
          kind: "data",
          isError: false,
          dataType: "int",
        },
      ],
    };
    expect(validateConnectionPins(connected, sourceOut.id, incrementIn.id).ok).toBe(false);
  });
});

describe("hjkl navigation", () => {
  it("picks the nearest node in each direction", () => {
    const a = createNodeFromDefinition(sourceDef, 0, 0);
    const b = createNodeFromDefinition(sourceDef, 400, 0);
    const c = createNodeFromDefinition(sourceDef, 0, 300);
    const d = createNodeFromDefinition(sourceDef, -400, 0);
    const nodes = [a, b, c, d];
    expect(findDirectionalNode(nodes, a.id, "l")).toBe(b.id);
    expect(findDirectionalNode(nodes, a.id, "h")).toBe(d.id);
    expect(findDirectionalNode(nodes, a.id, "j")).toBe(c.id);
    expect(findDirectionalNode(nodes, a.id, "k")).toBeNull();
  });
});
