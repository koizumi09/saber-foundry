import { nodeCenter } from "./layout";
import type { CanvasNode } from "./types";

export type DirectionKey = "h" | "j" | "k" | "l";

export function findDirectionalNode(
  nodes: CanvasNode[],
  selectedId: string | null,
  direction: DirectionKey,
): string | null {
  if (!selectedId) return null;
  const selected = nodes.find((node) => node.id === selectedId);
  if (!selected) return null;
  const origin = nodeCenter(selected);
  let best: { id: string; score: number } | null = null;
  for (const node of nodes) {
    if (node.id === selected.id) continue;
    const target = nodeCenter(node);
    const dx = target.x - origin.x;
    const dy = target.y - origin.y;
    let primary: number;
    let perpendicular: number;
    switch (direction) {
      case "h":
        if (dx >= -1) continue;
        primary = -dx;
        perpendicular = Math.abs(dy);
        break;
      case "l":
        if (dx <= 1) continue;
        primary = dx;
        perpendicular = Math.abs(dy);
        break;
      case "k":
        if (dy >= -1) continue;
        primary = -dy;
        perpendicular = Math.abs(dx);
        break;
      case "j":
        if (dy <= 1) continue;
        primary = dy;
        perpendicular = Math.abs(dx);
        break;
    }
    const score = primary + 3 * perpendicular;
    if (!best || score < best.score) {
      best = { id: node.id, score };
    }
  }
  return best?.id ?? null;
}

export function nearestNodeToPoint(
  nodes: CanvasNode[],
  point: { x: number; y: number },
): string | null {
  let best: { id: string; distance: number } | null = null;
  for (const node of nodes) {
    const center = nodeCenter(node);
    const distance = Math.hypot(center.x - point.x, center.y - point.y);
    if (!best || distance < best.distance) {
      best = { id: node.id, distance };
    }
  }
  return best?.id ?? null;
}
