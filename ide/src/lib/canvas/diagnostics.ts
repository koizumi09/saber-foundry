import type { CanvasDiagnostic, CanvasGraph } from "./types";

export type DiagnosticTarget =
  | { kind: "node"; nodeId: string }
  | { kind: "wire"; wireId: string };

/** Resolve a diagnostic's Excalidraw element id to a canvas node or wire. */
export function resolveDiagnosticTarget(
  graph: CanvasGraph,
  diagnostic: CanvasDiagnostic,
): DiagnosticTarget | null {
  const elementId = diagnostic.elementId;
  if (!elementId) return null;
  for (const node of graph.nodes) {
    if (node.id === elementId || node.pins.some((pin) => pin.id === elementId)) {
      return { kind: "node", nodeId: node.id };
    }
  }
  if (graph.wires.some((wire) => wire.id === elementId)) {
    return { kind: "wire", wireId: elementId };
  }
  return null;
}
