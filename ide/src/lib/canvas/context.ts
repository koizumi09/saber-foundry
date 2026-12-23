export type CanvasSeverity = "error" | "warning";

export interface CanvasDiagnosticsContext {
  nodeSeverity: Map<string, CanvasSeverity>;
  edgeSeverity: Map<string, CanvasSeverity>;
  pinSeverity: Map<string, CanvasSeverity>;
  nodeMessages: Map<string, string>;
  edgeMessages: Map<string, string>;
}

export const CANVAS_DIAGNOSTICS_KEY = "saber-canvas-diagnostics";
