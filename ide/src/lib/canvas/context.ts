export type CanvasSeverity = "error" | "warning";

export interface CanvasDiagnosticsContext {
  nodeSeverity: Map<string, CanvasSeverity>;
  edgeSeverity: Map<string, CanvasSeverity>;
  pinSeverity: Map<string, CanvasSeverity>;
  nodeMessages: Map<string, string>;
  edgeMessages: Map<string, string>;
}

export const CANVAS_DIAGNOSTICS_KEY = "saber-canvas-diagnostics";

export type CanvasTestState = "running" | "passed" | "failed";

export interface CanvasTestsContext {
  nodeStatus: Map<string, CanvasTestState>;
  nodeMessages: Map<string, string>;
}

export const CANVAS_TESTS_KEY = "saber-canvas-tests";


export interface CanvasSelectionContext {
  orderNumbers: Map<string, number>;
  selectionOrdered: boolean;
  activeNodeId: string | null;
  highlightedNodeId: string | null;
}

export const CANVAS_SELECTION_KEY = "saber-canvas-selection";
