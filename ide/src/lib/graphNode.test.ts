import { describe, expect, it } from "vitest";
import { BUILTIN_NODES, parentDirectory } from "./catalog";
import { createNodeFromDefinition, syncNodeLayout } from "./canvas/layout";
import type { CanvasGraph, CanvasPin } from "./canvas/types";
import {
  extractGraphNodeInterface,
  graphNodeCatalogDirectory,
  prepareGraphNode,
  validateGraphNodeInput,
  type CreateGraphNodeInput,
} from "./graphNode";
import type { NodeDefinition, ProjectModel } from "./types";

function project(): ProjectModel {
  return {
    root: "/project",
    entries: [
      { relativePath: "graphs", name: "graphs", kind: "dir" },
      { relativePath: "graphs/flow.excalidraw", name: "flow.excalidraw", kind: "file" },
      { relativePath: "graphs/other.excalidraw", name: "other.excalidraw", kind: "file" },
    ],
    nodes: [],
    builtins: BUILTIN_NODES,
    catalogIssues: [],
    graphFiles: [],
    testSuites: [],
  };
}

function input(overrides: Partial<CreateGraphNodeInput> = {}): CreateGraphNodeInput {
  return {
    name: "flow_node",
    mode: "control",
    inputs: [{ name: "x", type: "int" }],
    outputs: [{ name: "result", type: "int" }],
    errorEnabled: false,
    errorName: "error",
    errorType: "string",
    ...overrides,
  };
}

function pinsWith(
  base: CanvasPin[],
  added: Array<Pick<CanvasPin, "id" | "kind" | "side" | "label" | "type" | "ordinal">>,
): CanvasPin[] {
  return [...base, ...added.map((pin) => ({ ...pin, isError: false }))];
}

describe("graph node interface extraction", () => {
  it("reads start outputs and return inputs", () => {
    const startDef = BUILTIN_NODES.find((node) => node.name === "start")!;
    const returnDef = BUILTIN_NODES.find((node) => node.name === "return")!;
    const start = {
      ...createNodeFromDefinition(startDef, 0, 0),
      pins: pinsWith(startDef ? createNodeFromDefinition(startDef, 0, 0).pins : [], [
        { id: "sx", kind: "data", side: "output", label: "x", type: "int", ordinal: 0 },
      ]),
    };
    const ret = {
      ...createNodeFromDefinition(returnDef, 300, 0),
      pins: pinsWith(createNodeFromDefinition(returnDef, 300, 0).pins, [
        { id: "rr", kind: "data", side: "input", label: "result", type: "int", ordinal: 0 },
      ]),
    };
    const graph: CanvasGraph = {
      nodes: [syncNodeLayout(start), syncNodeLayout(ret)],
      wires: [],
    };
    const iface = extractGraphNodeInterface(graph);
    expect(iface.hasStart).toBe(true);
    expect(iface.hasReturn).toBe(true);
    expect(iface.inputs).toEqual([{ name: "x", type: "int" }]);
    expect(iface.outputs).toEqual([{ name: "result", type: "int" }]);
    expect(iface.warnings).toEqual([]);
  });

  it("warns when start or return is missing", () => {
    const iface = extractGraphNodeInterface({ nodes: [], wires: [] });
    expect(iface.hasStart).toBe(false);
    expect(iface.hasReturn).toBe(false);
    expect(iface.inputs).toEqual([]);
    expect(iface.outputs).toEqual([]);
    expect(iface.warnings.length).toBe(2);
  });
});

describe("graph node metadata validation", () => {
  it("accepts control and pure graph nodes", () => {
    const model = project();
    expect(validateGraphNodeInput(model, "graphs/flow.excalidraw", input())).toEqual({
      valid: true,
      errors: [],
    });
    expect(
      validateGraphNodeInput(model, "graphs/flow.excalidraw", input({ mode: "pure" })),
    ).toEqual({ valid: true, errors: [] });
    expect(
      validateGraphNodeInput(
        model,
        "graphs/flow.excalidraw",
        input({ errorEnabled: true, errorName: "error", errorType: "string" }),
      ),
    ).toEqual({ valid: true, errors: [] });
  });

  it("rejects reserved/duplicate names and invalid combinations", () => {
    const model = project();
    model.nodes.push({
      name: "existing",
      kind: "script",
      language: "python",
      languageVersion: "3.14",
      script: "code.py",
      graph: null,
      exec: { in: 0, out: 0 },
      inputs: [],
      outputs: [],
      error: null,
      catalogPath: ".saber",
      directory: "",
      issues: [],
    } as NodeDefinition);
    const cases: Array<{ input: CreateGraphNodeInput; match: string }> = [
      { input: input({ name: "start" }), match: "reserved" },
      { input: input({ name: "existing" }), match: "already exists" },
      { input: input({ mode: "pure", outputs: [] }), match: "at least one output" },
      { input: input({ mode: "pure", errorEnabled: true }), match: "only available" },
      { input: input({ inputs: [{ name: "x", type: "int" }, { name: "x", type: "int" }] }), match: "duplicated" },
      { input: input({ outputs: [{ name: "result", type: "int" }, { name: "result", type: "int" }] }), match: "duplicated" },
      { input: input({ inputs: [{ name: "x", type: "" }] }), match: "type is required" },
      { input: input({ errorEnabled: true, errorName: "result", errorType: "string" }), match: "conflicts" },
      { input: input({ name: "   " }), match: "Node name is required" },
    ];
    for (const testCase of cases) {
      const result = validateGraphNodeInput(model, "graphs/flow.excalidraw", testCase.input);
      expect(result.valid).toBe(false);
      expect(result.errors.join(" ")).toContain(testCase.match);
    }
    expect(
      validateGraphNodeInput(model, "graphs/missing.excalidraw", input()).errors.join(" "),
    ).toContain("not in the project");
  });

  it("prepares graph metadata and catalog content", () => {
    const model = project();
    const prepared = prepareGraphNode(
      model,
      "graphs/flow.excalidraw",
      input({ errorEnabled: true, errorName: "error", errorType: "string" }),
      null,
    );
    expect(prepared.nodeName).toBe("flow_node");
    expect(prepared.directory).toBe("graphs");
    expect(prepared.catalogPath).toBe("graphs/.saber");
    expect(prepared.metadata).toEqual({
      kind: "graph",
      graph: "flow.excalidraw",
      exec: { in: 1, out: 1 },
      inputs: [{ name: "x", type: "int" }],
      outputs: [{ name: "result", type: "int" }],
      error: { name: "error", type: "string" },
    });
    const catalog = JSON.parse(prepared.catalogContent) as { nodes: Record<string, unknown> };
    expect(catalog.nodes.flow_node).toEqual(prepared.metadata);
    expect(graphNodeCatalogDirectory("graphs/flow.excalidraw")).toBe("graphs");
    expect(parentDirectory("graphs/flow.excalidraw")).toBe("graphs");
  });

  it("preserves existing catalog entries and rejects malformed catalogs", () => {
    const model = project();
    const existing = JSON.stringify({ nodes: { keep: { kind: "script" } } });
    const prepared = prepareGraphNode(model, "graphs/flow.excalidraw", input(), existing);
    const catalog = JSON.parse(prepared.catalogContent) as { nodes: Record<string, unknown> };
    expect(Object.keys(catalog.nodes).sort()).toEqual(["flow_node", "keep"]);
    expect(() =>
      prepareGraphNode(model, "graphs/flow.excalidraw", input(), "{not json"),
    ).toThrow(/not valid JSON/);
  });
});
