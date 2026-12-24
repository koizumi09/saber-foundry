export type EdgeStyle = "curved" | "orthogonal";

export const EDGE_STYLE_STORAGE_KEY = "saber.canvas.edgeStyle.v1";

export const DEFAULT_EDGE_STYLE: EdgeStyle = "curved";

export function normalizeEdgeStyle(raw: unknown): EdgeStyle {
  return raw === "orthogonal" ? "orthogonal" : DEFAULT_EDGE_STYLE;
}

export function readEdgeStyle(): EdgeStyle {
  try {
    return normalizeEdgeStyle(localStorage.getItem(EDGE_STYLE_STORAGE_KEY));
  } catch {
    return DEFAULT_EDGE_STYLE;
  }
}

export function writeEdgeStyle(style: EdgeStyle): void {
  localStorage.setItem(EDGE_STYLE_STORAGE_KEY, normalizeEdgeStyle(style));
}
