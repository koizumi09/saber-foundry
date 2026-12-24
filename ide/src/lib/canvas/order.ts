import type { CanvasGraph, CanvasNode } from "./types";

/** Node ids in the default order: the order in which nodes were added. */
export function defaultNodeOrder(graph: CanvasGraph): string[] {
  return graph.nodes.map((node) => node.id);
}

/** Replicates compiler reachability: exec flow from start/listeners plus pure data sources. */
export function reachableNodeIds(graph: CanvasGraph): Set<string> {
  const start = graph.nodes.find((node) => node.title === "start");
  if (!start) return new Set();
  const listenerIds = graph.nodes
    .filter((node) => node.title === "listen")
    .map((node) => node.id);
  const byId = new Map<string, CanvasNode>(graph.nodes.map((node) => [node.id, node]));
  const outgoingExec = new Map<string, string[]>();
  const incomingData = new Map<string, string[]>();
  for (const wire of graph.wires) {
    if (wire.kind === "exec") {
      const targets = outgoingExec.get(wire.sourceNodeId) ?? [];
      targets.push(wire.targetNodeId);
      outgoingExec.set(wire.sourceNodeId, targets);
    } else {
      const sources = incomingData.get(wire.targetNodeId) ?? [];
      sources.push(wire.sourceNodeId);
      incomingData.set(wire.targetNodeId, sources);
    }
  }
  const reachable = new Set<string>([start.id, ...listenerIds]);
  const queue: string[] = [start.id, ...listenerIds];
  while (queue.length > 0) {
    const nodeId = queue.shift()!;
    for (const targetId of outgoingExec.get(nodeId) ?? []) {
      if (!reachable.has(targetId) && byId.has(targetId)) {
        reachable.add(targetId);
        queue.push(targetId);
      }
    }
    for (const sourceId of incomingData.get(nodeId) ?? []) {
      const source = byId.get(sourceId);
      if (!source || reachable.has(sourceId)) continue;
      const hasExec = source.pins.some((pin) => pin.kind === "exec");
      if (!hasExec) {
        reachable.add(sourceId);
        queue.push(sourceId);
      }
    }
  }
  return reachable;
}

/** Nodes unreachable from start, in default node order. */
export function orphanNodeIds(graph: CanvasGraph): string[] {
  const reachable = reachableNodeIds(graph);
  return graph.nodes.filter((node) => !reachable.has(node.id)).map((node) => node.id);
}

/**
 * Visible numbering: selection order when nodes are selected, otherwise
 * default addition order.
 */
export function effectiveOrderNumbers(
  graph: CanvasGraph,
  selectedNodeIds: string[],
): Map<string, number> {
  const numbers = new Map<string, number>();
  if (selectedNodeIds.length > 1) {
    const valid = new Set(graph.nodes.map((node) => node.id));
    let position = 1;
    for (const id of selectedNodeIds) {
      if (valid.has(id) && !numbers.has(id)) {
        numbers.set(id, position);
        position += 1;
      }
    }
    return numbers;
  }
  graph.nodes.forEach((node, index) => numbers.set(node.id, index + 1));
  return numbers;
}
