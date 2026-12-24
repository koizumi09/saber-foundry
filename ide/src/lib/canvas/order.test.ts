import { describe, expect, it } from "vitest";
import { effectiveOrderNumbers, orphanNodeIds, reachableNodeIds } from "./order";
import type { CanvasGraph, CanvasNode } from "./types";

function node(id: string, title: string, pins: CanvasNode["pins"] = []): CanvasNode {
  return {
    id,
    title,
    kind: "script",
    definition: null,
    pins,
    x: 0,
    y: 0,
    width: 100,
    height: 60,
    literalValue: null,
  };
}

function wire(id: string, source: string, target: string, kind: "exec" | "data") {
  return {
    id,
    sourceNodeId: source,
    sourcePinId: `${source}-out`,
    targetNodeId: target,
    targetPinId: `${target}-in`,
    kind,
    isError: false,
    dataType: kind === "data" ? "int" : null,
    waypoints: [],
    elbowed: false,
  };
}

const graph: CanvasGraph = {
  nodes: [
    node("start", "start"),
    node("a", "a"),
    node("b", "b"),
    node("pure", "pure"),
    node("orphan", "orphan"),
  ],
  wires: [
    wire("w1", "start", "a", "exec"),
    wire("w2", "a", "b", "exec"),
    wire("w3", "pure", "a", "data"),
  ],
};

describe("graph ordering helpers", () => {
  it("finds reachable nodes and orphans in default order", () => {
    expect([...reachableNodeIds(graph)].sort()).toEqual(["a", "b", "pure", "start"]);
    expect(orphanNodeIds(graph)).toEqual(["orphan"]);
  });

  it("shows default order numbers without selection and selection order with selection", () => {
    expect([...effectiveOrderNumbers(graph, []).entries()]).toEqual([
      ["start", 1],
      ["a", 2],
      ["b", 3],
      ["pure", 4],
      ["orphan", 5],
    ]);
    expect([...effectiveOrderNumbers(graph, ["b", "start"]).entries()]).toEqual([
      ["b", 1],
      ["start", 2],
    ]);
    expect([...effectiveOrderNumbers(graph, ["b"]).entries()]).toEqual([
      ["start", 1],
      ["a", 2],
      ["b", 3],
      ["pure", 4],
      ["orphan", 5],
    ]);
  });
});
