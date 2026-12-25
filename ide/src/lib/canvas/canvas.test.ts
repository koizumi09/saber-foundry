import { readFileSync } from "node:fs";
import { fileURLToPath } from "node:url";
import { describe, expect, it } from "vitest";
import { BUILTIN_NODES } from "../catalog";
import type { NodeDefinition, ProjectModel } from "../types";
import {
  formatStartInputLabel,
  importExcalidrawGraph,
  parseStartInputLabel,
  serializeCanvasGraph,
} from "./excalidraw";
import { createNodeAt, createNodeFromDefinition, syncNodeLayout } from "./layout";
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
    testSuites: [],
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
    fileURLToPath(new URL("../../../../tests/fixtures/project/reference.excalidraw", import.meta.url)),
    "utf-8",
  ),
);
const branchRaw = JSON.parse(
  readFileSync(
    fileURLToPath(new URL("../../../../tests/fixtures/project/branch.excalidraw", import.meta.url)),
    "utf-8",
  ),
);

describe("canvas model and layout", () => {
  it("creates binary fork and join exec pins from built-in definitions", () => {
    const fork = createNodeFromDefinition(
      BUILTIN_NODES.find((node) => node.name === "fork")!,
      0,
      0,
    );
    expect(fork.pins.filter((pin) => pin.kind === "exec" && pin.side === "input")).toHaveLength(1);
    expect(fork.pins.filter((pin) => pin.kind === "exec" && pin.side === "output")).toHaveLength(2);
    const join = createNodeFromDefinition(
      BUILTIN_NODES.find((node) => node.name === "join")!,
      300,
      0,
    );
    expect(join.pins.filter((pin) => pin.kind === "exec" && pin.side === "input")).toHaveLength(2);
    expect(join.pins.filter((pin) => pin.kind === "exec" && pin.side === "output")).toHaveLength(1);
  });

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

  it("roundtrips wire waypoints as intermediate Excalidraw arrow points", () => {
    const imported = importExcalidrawGraph(referenceRaw, referenceProject);
    const graph: CanvasGraph = {
      ...imported.graph,
      wires: imported.graph.wires.map((wire, index) =>
        index === 0
          ? {
              ...wire,
              waypoints: [
                { x: 150, y: 200 },
                { x: 280, y: 120 },
              ],
            }
          : wire,
      ),
    };
    const raw = serializeCanvasGraph(graph);
    const again = importExcalidrawGraph(raw, referenceProject);
    expect(again.diagnostics).toEqual([]);
    const wire = again.graph.wires.find((candidate) => candidate.id === graph.wires[0].id)!;
    expect(wire.waypoints).toEqual(graph.wires[0].waypoints);
    expect(again.graph.wires.filter((candidate) => candidate.waypoints.length === 0)).toHaveLength(
      graph.wires.length - 1,
    );
  });

  it("roundtrips orthogonal wires using Excalidraw elbowed arrows", () => {
    const imported = importExcalidrawGraph(referenceRaw, referenceProject);
    const graph: CanvasGraph = {
      ...imported.graph,
      wires: imported.graph.wires.map((wire, index) =>
        index === 0 ? { ...wire, elbowed: true } : wire,
      ),
    };
    const raw = serializeCanvasGraph(graph);
    const arrow = (raw.elements as Array<Record<string, unknown>>).find(
      (element) => element.id === graph.wires[0].id,
    )!;
    expect(arrow.elbowed).toBe(true);
    expect(arrow.fixedSegments).toBeNull();
    const points = arrow.points as Array<[number, number]>;
    expect(points.length).toBeGreaterThanOrEqual(2);
    for (let index = 1; index < points.length; index += 1) {
      expect(
        points[index][0] === points[index - 1][0] ||
          points[index][1] === points[index - 1][1],
      ).toBe(true);
    }
    const again = importExcalidrawGraph(raw, referenceProject);
    expect(again.diagnostics).toEqual([]);
    const wire = again.graph.wires.find((candidate) => candidate.id === graph.wires[0].id)!;
    expect(wire.elbowed).toBe(true);
    expect(wire.waypoints).toEqual([]);
  });

  it("roundtrips manually routed orthogonal wires through fixed segments", () => {
    const imported = importExcalidrawGraph(referenceRaw, referenceProject);
    const wire = imported.graph.wires[0];
    const graph: CanvasGraph = {
      ...imported.graph,
      wires: imported.graph.wires.map((candidate) =>
        candidate.id === wire.id
          ? {
              ...candidate,
              elbowed: true,
              waypoints: [{ x: 150, y: 200 }],
            }
          : candidate,
      ),
    };
    const raw = serializeCanvasGraph(graph);
    const arrow = (raw.elements as Array<Record<string, unknown>>).find(
      (element) => element.id === wire.id,
    )!;
    expect(arrow.elbowed).toBe(true);
    expect(Array.isArray(arrow.fixedSegments)).toBe(true);
    expect((arrow.fixedSegments as unknown[]).length).toBeGreaterThan(0);
    const again = importExcalidrawGraph(raw, referenceProject);
    expect(again.diagnostics).toEqual([]);
    const restored = again.graph.wires.find((candidate) => candidate.id === wire.id)!;
    expect(restored.elbowed).toBe(true);
    expect(restored.waypoints.length).toBeGreaterThan(0);
  });

  it("imports and roundtrips free-label and area comments without graph diagnostics", () => {
    const raw = JSON.parse(JSON.stringify(referenceRaw)) as {
      elements: Array<Record<string, unknown>>;
    };
    raw.elements.push(
      {
        id: "comment-note",
        type: "text",
        x: 40,
        y: 420,
        width: 220,
        height: 40,
        angle: 0,
        text: "# remember to document this",
        containerId: null,
      },
      {
        id: "comment-area",
        type: "rectangle",
        x: 20,
        y: 360,
        width: 320,
        height: 180,
        angle: 0,
        boundElements: [{ type: "text", id: "comment-area-title" }],
      },
      {
        id: "comment-area-title",
        type: "text",
        x: 30,
        y: 368,
        width: 120,
        height: 24,
        angle: 0,
        text: "# Area commentary",
        containerId: "comment-area",
      },
    );
    const imported = importExcalidrawGraph(raw, referenceProject);
    expect(imported.diagnostics).toEqual([]);
    expect(imported.graph.nodes.map((node) => node.title).sort()).toEqual(
      ["increment", "print", "source", "start"].sort(),
    );
    expect(imported.graph.comments).toEqual([
      {
        id: "comment-area",
        kind: "area",
        text: "# Area commentary",
        x: 20,
        y: 360,
        width: 320,
        height: 180,
      },
      {
        id: "comment-note",
        kind: "label",
        text: "# remember to document this",
        x: 40,
        y: 420,
        width: 220,
        height: 40,
      },
    ]);
    expect(validateCanvasGraph(imported.graph, referenceProject)).toEqual([]);
    const serialized = serializeCanvasGraph(imported.graph);
    const again = importExcalidrawGraph(serialized, referenceProject);
    expect(again.diagnostics).toEqual([]);
    expect(again.graph.comments).toEqual(imported.graph.comments);
  });

  it("roundtrips comment colors and sticky area groups", () => {
    const raw = JSON.parse(JSON.stringify(referenceRaw)) as {
      elements: Array<Record<string, unknown>>;
    };
    raw.elements.push(
      {
        id: "comment-note",
        type: "text",
        x: 40,
        y: 420,
        width: 220,
        height: 40,
        angle: 0,
        text: "# colored note",
        containerId: null,
        strokeColor: "#ff8787",
        backgroundColor: "#ffe3e3",
      },
      {
        id: "comment-area",
        type: "rectangle",
        x: 20,
        y: 360,
        width: 320,
        height: 180,
        angle: 0,
        boundElements: [{ type: "text", id: "comment-area-title" }],
        strokeColor: "#74c0fc",
        backgroundColor: "#d0ebff",
        groupIds: ["saber-area-sticky"],
      },
      {
        id: "comment-area-title",
        type: "text",
        x: 30,
        y: 368,
        width: 120,
        height: 24,
        angle: 0,
        text: "# Sticky area",
        containerId: "comment-area",
      },
    );
    const imported = importExcalidrawGraph(raw, referenceProject);
    expect(imported.graph.comments).toEqual([
      {
        id: "comment-area",
        kind: "area",
        text: "# Sticky area",
        x: 20,
        y: 360,
        width: 320,
        height: 180,
        strokeColor: "#74c0fc",
        backgroundColor: "#d0ebff",
        stickToNodes: true,
      },
      {
        id: "comment-note",
        kind: "label",
        text: "# colored note",
        x: 40,
        y: 420,
        width: 220,
        height: 40,
        strokeColor: "#ff8787",
        backgroundColor: "#ffe3e3",
      },
    ]);
    const serialized = serializeCanvasGraph(imported.graph);
    const elements = serialized.elements as Array<Record<string, unknown>>;
    const areaElement = elements.find((element) => element.id === "comment-area")!;
    const noteElement = elements.find((element) => element.id === "comment-note")!;
    expect(areaElement.strokeColor).toBe("#74c0fc");
    expect(areaElement.backgroundColor).toBe("#d0ebff");
    expect(areaElement.groupIds).toEqual(["saber-area-sticky"]);
    expect(noteElement.strokeColor).toBe("#ff8787");
    expect(noteElement.backgroundColor).toBe("#ffe3e3");
    expect(noteElement.customData).toBeUndefined();
    const again = importExcalidrawGraph(serialized, referenceProject);
    expect(again.graph.comments).toEqual(imported.graph.comments);
  });

  it("roundtrips typed start input pins through Excalidraw labels", () => {
    const startDef = BUILTIN_NODES.find((node) => node.name === "start")!;
    const start = {
      ...createNodeFromDefinition(startDef, 100, 100),
      id: "node-start",
    };
    start.pins = [
      ...start.pins,
      {
        id: "start-x",
        kind: "data" as const,
        side: "output" as const,
        label: "x",
        type: "int",
        isError: false,
        ordinal: 0,
      },
      {
        id: "start-name",
        kind: "data" as const,
        side: "output" as const,
        label: "name",
        type: "string",
        isError: false,
        ordinal: 1,
      },
    ];
    const raw = serializeCanvasGraph({ nodes: [syncNodeLayout(start)], wires: [] });
    const imported = importExcalidrawGraph(raw, referenceProject);
    expect(imported.diagnostics).toEqual([]);
    const importedStart = imported.graph.nodes[0];
    const dataOutputs = importedStart.pins.filter(
      (pin) => pin.kind === "data" && pin.side === "output",
    );
    expect(dataOutputs.map((pin) => [pin.label, pin.type])).toEqual([
      ["x", "int"],
      ["name", "string"],
    ]);
    expect(imported.graph.nodes[0].literalValue).toBeNull();
  });

  it("roundtrips built-in return output pins through Excalidraw labels", () => {
    const returnDef = BUILTIN_NODES.find((node) => node.name === "return")!;
    const ret = createNodeFromDefinition(returnDef, 100, 100);
    ret.pins = [
      ...ret.pins,
      {
        id: "ret-result",
        kind: "data" as const,
        side: "input" as const,
        label: "result",
        type: "int",
        isError: false,
        ordinal: 0,
      },
    ];
    const raw = serializeCanvasGraph({ nodes: [syncNodeLayout(ret)], wires: [] });
    const imported = importExcalidrawGraph(raw, referenceProject);
    expect(imported.diagnostics).toEqual([]);
    const dataInputs = imported.graph.nodes[0].pins.filter(
      (pin) => pin.kind === "data" && pin.side === "input",
    );
    expect(dataInputs.map((pin) => [pin.label, pin.type])).toEqual([["result", "int"]]);
  });

  it("roundtrips dynamic fork, join, and sequence exec pins", () => {
    const forkDef = BUILTIN_NODES.find((node) => node.name === "fork")!;
    const joinDef = BUILTIN_NODES.find((node) => node.name === "join")!;
    const sequenceDef = BUILTIN_NODES.find((node) => node.name === "sequence")!;
    const fork = createNodeFromDefinition(forkDef, 0, 100);
    fork.pins = [
      ...fork.pins,
      {
        id: "fork-out-2",
        kind: "exec" as const,
        side: "output" as const,
        label: null,
        type: null,
        isError: false,
        ordinal: 2,
      },
    ];
    const join = createNodeFromDefinition(joinDef, 320, 100);
    join.pins = [
      ...join.pins,
      {
        id: "join-in-2",
        kind: "exec" as const,
        side: "input" as const,
        label: null,
        type: null,
        isError: false,
        ordinal: 2,
      },
    ];
    const sequence = createNodeFromDefinition(sequenceDef, 640, 100);
    sequence.pins = [
      ...sequence.pins,
      {
        id: "seq-out-2",
        kind: "exec" as const,
        side: "output" as const,
        label: null,
        type: null,
        isError: false,
        ordinal: 2,
      },
    ];
    const raw = serializeCanvasGraph({
      nodes: [fork, join, sequence].map(syncNodeLayout),
      wires: [],
    });
    const imported = importExcalidrawGraph(raw, referenceProject);
    expect(imported.diagnostics).toEqual([]);
    const importedFork = imported.graph.nodes.find((node) => node.title === "fork")!;
    const importedJoin = imported.graph.nodes.find((node) => node.title === "join")!;
    const importedSequence = imported.graph.nodes.find((node) => node.title === "sequence")!;
    expect(
      importedFork.pins.filter((pin) => pin.kind === "exec" && pin.side === "output"),
    ).toHaveLength(3);
    expect(
      importedJoin.pins.filter((pin) => pin.kind === "exec" && pin.side === "input"),
    ).toHaveLength(3);
    expect(
      importedSequence.pins.filter((pin) => pin.kind === "exec" && pin.side === "output"),
    ).toHaveLength(3);
  });

  it("roundtrips event portal config through standard Excalidraw text", () => {
    const emitDef = BUILTIN_NODES.find((node) => node.name === "emit")!;
    const listenDef = BUILTIN_NODES.find((node) => node.name === "listen")!;
    const emit = {
      ...createNodeFromDefinition(emitDef, 0, 100),
      eventName: "order_ready",
      eventMode: "parallel" as const,
    };
    const listen = {
      ...createNodeFromDefinition(listenDef, 320, 100),
      eventName: "order_ready",
    };
    const raw = serializeCanvasGraph({ nodes: [emit, listen], wires: [] });
    const elements = raw.elements as Array<Record<string, unknown>>;
    expect(elements.some((element) => element.customData !== undefined)).toBe(false);
    expect(
      elements.some(
        (element) =>
          element.type === "text" &&
          typeof element.text === "string" &&
          element.text.startsWith("@saber-config:"),
      ),
    ).toBe(true);
    const imported = importExcalidrawGraph(raw, referenceProject);
    expect(imported.diagnostics).toEqual([]);
    const importedEmit = imported.graph.nodes.find((node) => node.title === "emit")!;
    const importedListen = imported.graph.nodes.find((node) => node.title === "listen")!;
    expect(importedEmit.eventName).toBe("order_ready");
    expect(importedEmit.eventMode).toBe("parallel");
    expect(importedListen.eventName).toBe("order_ready");
    const validated = validateCanvasGraph(imported.graph, referenceProject);
    expect(validated.some((diag) => diag.code === "event-name-missing")).toBe(false);
  });

  it("stores signal ids in event config and resolves typed signal pins", () => {
    const emitDef = BUILTIN_NODES.find((node) => node.name === "emit")!;
    const listenDef = BUILTIN_NODES.find((node) => node.name === "listen")!;
    const signals = [
      {
        id: "sig-order",
        name: "order_ready",
        passthrough: false,
        outputs: [{ name: "order", type: "int" }],
      },
    ];
    const emit = createNodeFromDefinition(emitDef, 0, 0);
    emit.signalId = "sig-order";
    emit.eventName = "order_ready";
    emit.pins = emit.pins.map((pin) =>
      pin.kind === "data" && pin.side === "input"
        ? { ...pin, label: "order", type: "int" }
        : pin,
    );
    const listen = createNodeFromDefinition(listenDef, 360, 0);
    listen.signalId = "sig-order";
    listen.eventName = "order_ready";
    listen.pins = listen.pins.map((pin) =>
      pin.kind === "data" && pin.side === "output"
        ? { ...pin, label: "order", type: "int" }
        : pin,
    );
    const raw = serializeCanvasGraph({ nodes: [emit, listen], wires: [] });
    const elements = raw.elements as Array<Record<string, unknown>>;
    const configs = elements
      .filter((element) => element.type === "text")
      .map((element) => String(element.text ?? ""));
    expect(configs.some((text) => text.includes('"signal":"sig-order"'))).toBe(true);
    expect(configs.some((text) => text.includes('"event"'))).toBe(false);

    const imported = importExcalidrawGraph(raw, referenceProject, signals);
    expect(imported.diagnostics).toEqual([]);
    const importedEmit = imported.graph.nodes.find((node) => node.title === "emit")!;
    const importedListen = imported.graph.nodes.find((node) => node.title === "listen")!;
    expect(importedEmit.signalId).toBe("sig-order");
    expect(importedEmit.eventName).toBe("order_ready");
    expect(importedListen.signalId).toBe("sig-order");
    expect(importedEmit.pins.find((pin) => pin.kind === "data" && pin.side === "input")?.type).toBe("int");
    const diagnostics = validateCanvasGraph(imported.graph, referenceProject, null, {
      variables: [],
      loaded: false,
      signals,
      signalsLoaded: true,
    });
    expect(diagnostics.filter((diag) => diag.code === "data-output-count-mismatch")).toEqual([]);
  });

  it("roundtrips built-in literal text values through Excalidraw labels", () => {
    const literalDef = BUILTIN_NODES.find((node) => node.name === "literal")!;
    const literal = {
      ...createNodeFromDefinition(literalDef, 100, 100),
      id: "node-literal",
      literalValue: "Hello world",
    };
    const raw = serializeCanvasGraph({ nodes: [literal], wires: [] });
    const imported = importExcalidrawGraph(raw, referenceProject);
    expect(imported.diagnostics).toEqual([]);
    expect(imported.graph.nodes[0].title).toBe("literal");
    expect(imported.graph.nodes[0].literalValue).toBe("Hello world");
    expect(imported.graph.nodes[0].pins[0].label).toBe("value");
    expect(imported.graph.nodes[0].pins[0].type).toBe("string");
  });
});

describe("start input labels", () => {
  it("formats and parses name/type labels with bare-name fallback", () => {
    expect(formatStartInputLabel("x", "int")).toBe("x: int");
    expect(parseStartInputLabel("x: int")).toEqual({ name: "x", type: "int" });
    expect(parseStartInputLabel("name")).toEqual({ name: "name", type: "any" });
    expect(parseStartInputLabel(": int")).toEqual({ name: ": int", type: "any" });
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

  it("reports missing built-in literal values", () => {
    const literalDef = BUILTIN_NODES.find((candidate) => candidate.name === "literal")!;
    const start = createNodeFromDefinition(BUILTIN_NODES[0], 0, 0);
    const literal = {
      ...createNodeFromDefinition(literalDef, 200, 0),
      literalValue: "",
    };
    const graph: CanvasGraph = { nodes: [start, literal], wires: [] };
    const codes = validateCanvasGraph(graph, referenceProject).map((diag) => diag.code);
    expect(codes).toContain("literal-value-missing");
  });

  it("validates start input names and types", () => {
    const startDef = BUILTIN_NODES.find((candidate) => candidate.name === "start")!;
    const start = createNodeFromDefinition(startDef, 0, 0);
    start.pins = [
      ...start.pins,
      {
        id: "s1",
        kind: "data",
        side: "output",
        label: "x",
        type: "int",
        isError: false,
        ordinal: 0,
      },
      {
        id: "s2",
        kind: "data",
        side: "output",
        label: "x",
        type: "",
        isError: false,
        ordinal: 1,
      },
    ];
    const graph: CanvasGraph = { nodes: [syncNodeLayout(start)], wires: [] };
    const codes = validateCanvasGraph(graph, referenceProject).map((diag) => diag.code);
    expect(codes).toContain("start-input-duplicate-name");
    expect(codes).toContain("start-input-type-missing");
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
          waypoints: [],
          elbowed: false,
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
          waypoints: [],
          elbowed: false,
        },
      ],
    };
    const diagnostics = validateCanvasGraph(graph, referenceProject);
    const codes = diagnostics.map((diag) => diag.code);
    expect(codes).toContain("orphaned-node");
    expect(codes).toContain("disconnected-wire");
    expect(codes).toContain("unconnected-input");
  });

  it("validates graph variable references against the .vars sidecar", () => {
    const start = createNodeFromDefinition(BUILTIN_NODES[0], 0, 0);
    const varDef = BUILTIN_NODES.find((candidate) => candidate.name === "var")!;
    const varNode = {
      ...createNodeFromDefinition(varDef, 200, 0),
      variableName: "jobs",
      pins: createNodeFromDefinition(varDef, 200, 0).pins.map((pin) =>
        pin.kind === "data" && pin.side === "output" ? { ...pin, type: "queue" } : pin,
      ),
    };
    const graph: CanvasGraph = { nodes: [start, varNode], wires: [] };
    const missing = validateCanvasGraph(graph, referenceProject, "flow.excalidraw", {
      variables: [],
      loaded: false,
    });
    expect(missing.map((diag) => diag.code)).toContain("vars-missing");
    expect(missing.map((diag) => diag.code)).toContain("var-unknown");
    const known = validateCanvasGraph(graph, referenceProject, "flow.excalidraw", {
      variables: [
        {
          id: "v1",
          name: "jobs",
          type: "queue",
          scope: "agnostic",
          language: null,
          declaredType: null,
          kind: "queue",
          capacity: 8,
          onFull: "error",
          initialValue: null,
        },
      ],
      loaded: true,
    });
    expect(known.map((diag) => diag.code)).not.toContain("var-unknown");
    expect(known.map((diag) => diag.code)).not.toContain("vars-missing");
  });

  it("validates value variable pins and var_set references", () => {
    const start = createNodeFromDefinition(BUILTIN_NODES[0], 0, 0);
    const varDef = BUILTIN_NODES.find((candidate) => candidate.name === "var")!;
    const varSetDef = BUILTIN_NODES.find((candidate) => candidate.name === "var_set")!;
    const varNode = {
      ...createNodeFromDefinition(varDef, 200, 0),
      variableName: "count",
      pins: createNodeFromDefinition(varDef, 200, 0).pins.map((pin) =>
        pin.kind === "data" && pin.side === "output"
          ? { ...pin, label: "count", type: "int" }
          : pin,
      ),
    };
    const varSetNode = {
      ...createNodeFromDefinition(varSetDef, 400, 0),
      variableName: "count",
      pins: createNodeFromDefinition(varSetDef, 400, 0).pins.map((pin) =>
        pin.kind === "data" ? { ...pin, label: "count", type: "int" } : pin,
      ),
    };
    const graph: CanvasGraph = { nodes: [start, varNode, varSetNode], wires: [] };
    const variables = [
      {
        id: "v1",
        name: "count",
        type: "int",
        scope: "agnostic" as const,
        language: null,
        declaredType: null,
        kind: "value" as const,
        capacity: 64,
        onFull: "error" as const,
        initialValue: 0,
      },
    ];
    const ok = validateCanvasGraph(graph, referenceProject, "flow.excalidraw", {
      variables,
      loaded: true,
    });
    expect(ok.map((diag) => diag.code)).not.toContain("var-type-mismatch");
    expect(ok.map((diag) => diag.code)).not.toContain("var-type");
    const stale = {
      ...varSetNode,
      pins: varSetNode.pins.map((pin) =>
        pin.kind === "data" && pin.side === "input" ? { ...pin, type: "any" } : pin,
      ),
    };
    const mismatch = validateCanvasGraph(
      { nodes: [start, varNode, stale], wires: [] },
      referenceProject,
      "flow.excalidraw",
      { variables, loaded: true },
    );
    expect(mismatch.map((diag) => diag.code)).toContain("var-type-mismatch");
  });

  it("imports legacy variable nodes, normalizes pin labels, and adds the setter output", () => {
    const raw = JSON.parse(
      readFileSync(
        fileURLToPath(
          new URL("../../../../tests/fixtures/variables/flow.excalidraw", import.meta.url),
        ),
        "utf8",
      ),
    );
    const variables = [
      {
        id: "v-count",
        name: "count",
        type: "int",
        scope: "agnostic" as const,
        language: null,
        declaredType: null,
        kind: "value" as const,
        capacity: 64,
        onFull: "error" as const,
        initialValue: 0,
      },
    ];
    const imported = importExcalidrawGraph(raw, referenceProject, [], variables);
    expect(
      imported.diagnostics.filter(
        (diag) =>
          diag.code === "data-label-mismatch" ||
          diag.code === "data-output-count-mismatch",
      ),
    ).toEqual([]);
    const setNode = imported.graph.nodes.find((node) => node.title === "var_set")!;
    const getNode = imported.graph.nodes.find((node) => node.title === "var")!;
    expect(setNode.variableName).toBe("count");
    expect(getNode.pins.find((pin) => pin.kind === "data" && pin.side === "output")).toMatchObject({
      label: "count",
      type: "int",
    });
    expect(setNode.pins.find((pin) => pin.kind === "data" && pin.side === "input")).toMatchObject({
      label: "count",
      type: "int",
    });
    expect(setNode.pins.find((pin) => pin.kind === "data" && pin.side === "output")).toMatchObject({
      label: "count",
      type: "int",
    });
    const serialized = serializeCanvasGraph(imported.graph);
    const again = importExcalidrawGraph(serialized, referenceProject, [], variables);
    expect(
      again.diagnostics.filter(
        (diag) =>
          diag.code === "data-label-mismatch" ||
          diag.code === "data-output-count-mismatch",
      ),
    ).toEqual([]);
  });

  it("reports typed signal pin mismatches including zero-output signals", () => {
    const start = createNodeFromDefinition(BUILTIN_NODES[0], 0, 0);
    const emitDef = BUILTIN_NODES.find((candidate) => candidate.name === "emit")!;
    const emit = createNodeFromDefinition(emitDef, 200, 0);
    const signals = [
      {
        id: "sig-ping",
        name: "ping",
        passthrough: false,
        outputs: [],
      },
    ];
    const graph: CanvasGraph = {
      nodes: [start, { ...emit, signalId: "sig-ping", eventName: "ping" }],
      wires: [],
    };
    const diagnostics = validateCanvasGraph(graph, referenceProject, null, {
      variables: [],
      loaded: false,
      signals,
      signalsLoaded: true,
    });
    expect(
      diagnostics.some(
        (diag) =>
          diag.code === "data-input-count-mismatch" &&
          diag.message.includes("expects 0"),
      ),
    ).toBe(true);
  });

  it("rejects job fan-out and non-await job consumers", () => {
    const start = createNodeFromDefinition(BUILTIN_NODES[0], 0, 0);
    const addDef = BUILTIN_NODES.find((candidate) => candidate.name === "queue_add")!;
    const awaitDef = BUILTIN_NODES.find((candidate) => candidate.name === "await")!;
    const closeDef = BUILTIN_NODES.find((candidate) => candidate.name === "queue_close")!;
    const add = createNodeFromDefinition(addDef, 200, 0);
    const await1 = createNodeFromDefinition(awaitDef, 420, 0);
    const await2 = createNodeFromDefinition(awaitDef, 420, 180);
    const close = createNodeFromDefinition(closeDef, 420, 360);
    const jobOut = add.pins.find(
      (pin) => pin.kind === "data" && pin.side === "output" && pin.label === "job",
    )!;
    const jobIn = (node: CanvasNode) =>
      node.pins.find(
        (pin) => pin.kind === "data" && pin.side === "input" && pin.label === "job",
      )!;
    const queueIn = close.pins.find(
      (pin) => pin.kind === "data" && pin.side === "input" && pin.label === "queue",
    )!;
    const wire = (id: string, target: CanvasNode, targetPinId: string) => ({
      id,
      sourceNodeId: add.id,
      sourcePinId: jobOut.id,
      targetNodeId: target.id,
      targetPinId,
      kind: "data" as const,
      isError: false,
      dataType: "job",
      waypoints: [],
      elbowed: false,
    });
    const graph: CanvasGraph = {
      nodes: [start, add, await1, await2, close],
      wires: [
        wire("w1", await1, jobIn(await1).id),
        wire("w2", await2, jobIn(await2).id),
        wire("w3", close, queueIn.id),
      ],
    };
    const codes = validateCanvasGraph(graph, referenceProject).map((diag) => diag.code);
    expect(codes).toContain("job-multiple-consumers");
    expect(codes).toContain("job-consumer-invalid");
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
          waypoints: [],
          elbowed: false,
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
