import { describe, expect, it } from "vitest";
import type { CanvasDiagnostic, CanvasGraph } from "./types";
import { resolveDiagnosticTarget } from "./diagnostics";

function diagnostic(elementId: string | null): CanvasDiagnostic {
  return {
    severity: "error",
    code: "test",
    message: "test",
    elementId,
  };
}

const graph: CanvasGraph = {
  nodes: [
    {
      id: "node-a",
      title: "a",
      kind: "script",
      definition: null,
      pins: [
        {
          id: "pin-a",
          kind: "exec",
          side: "input",
          label: null,
          type: null,
          isError: false,
          ordinal: 0,
        },
      ],
      x: 0,
      y: 0,
      width: 200,
      height: 100,
      literalValue: null,
    },
  ],
  wires: [
    {
      id: "wire-a",
      sourceNodeId: "node-a",
      sourcePinId: "pin-a",
      targetNodeId: "node-a",
      targetPinId: "pin-a",
      kind: "exec",
      isError: false,
      dataType: null,
      waypoints: [],
      elbowed: false,
    },
  ],
};

describe("resolveDiagnosticTarget", () => {
  it("maps node and pin diagnostics to their node", () => {
    expect(resolveDiagnosticTarget(graph, diagnostic("node-a"))).toEqual({
      kind: "node",
      nodeId: "node-a",
    });
    expect(resolveDiagnosticTarget(graph, diagnostic("pin-a"))).toEqual({
      kind: "node",
      nodeId: "node-a",
    });
  });

  it("maps wire diagnostics to the wire", () => {
    expect(resolveDiagnosticTarget(graph, diagnostic("wire-a"))).toEqual({
      kind: "wire",
      wireId: "wire-a",
    });
  });

  it("returns null for missing or detached elements", () => {
    expect(resolveDiagnosticTarget(graph, diagnostic(null))).toBeNull();
    expect(resolveDiagnosticTarget(graph, diagnostic("missing"))).toBeNull();
  });
});
