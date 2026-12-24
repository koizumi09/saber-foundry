import type { CanvasGraph, CanvasNode, CanvasPin, CanvasWire } from "./types";
import { inferLiteralType } from "./literals";

export interface PinEndpoint {
  node: CanvasNode;
  pin: CanvasPin;
}

export function findPin(graph: CanvasGraph, pinId: string): PinEndpoint | null {
  for (const node of graph.nodes) {
    const pin = node.pins.find((candidate) => candidate.id === pinId);
    if (pin) return { node, pin };
  }
  return null;
}

export function findNode(graph: CanvasGraph, nodeId: string): CanvasNode | null {
  return graph.nodes.find((node) => node.id === nodeId) ?? null;
}

export function incomingWireForPin(graph: CanvasGraph, pinId: string): CanvasWire | null {
  return graph.wires.find((wire) => wire.targetPinId === pinId) ?? null;
}

export function outgoingWireForPin(graph: CanvasGraph, pinId: string): CanvasWire | null {
  return graph.wires.find((wire) => wire.sourcePinId === pinId) ?? null;
}

export function connectionLimitReason(
  graph: CanvasGraph,
  sourcePin: CanvasPin,
  targetPin: CanvasPin,
): string | null {
  if (targetPin.kind === "exec" && incomingWireForPin(graph, targetPin.id)) {
    return "exec input is already connected";
  }
  if (targetPin.kind === "data" && incomingWireForPin(graph, targetPin.id)) {
    return "data input is already connected";
  }
  if (sourcePin.kind === "exec" && outgoingWireForPin(graph, sourcePin.id)) {
    return "exec output is already connected";
  }
  return null;
}

export interface ConnectionCheck {
  ok: boolean;
  reason?: string;
}

export function validateConnectionPins(
  graph: CanvasGraph,
  sourcePinId: string,
  targetPinId: string,
): ConnectionCheck {
  const source = findPin(graph, sourcePinId);
  const target = findPin(graph, targetPinId);
  if (!source || !target) return { ok: false, reason: "pin not found" };
  if (source.pin.side !== "output") {
    return { ok: false, reason: "source pin must be an output" };
  }
  if (target.pin.side !== "input") {
    return { ok: false, reason: "target pin must be an input" };
  }
  if (source.pin.kind !== target.pin.kind) {
    return { ok: false, reason: "pin kinds do not match" };
  }
  if (source.pin.kind === "data") {
    const sourceType =
      source.node.title === "literal"
        ? inferLiteralType(source.node.literalValue ?? "")
        : source.pin.type;
    const targetType =
      target.node.title === "literal"
        ? inferLiteralType(target.node.literalValue ?? "")
        : target.pin.type;
    if (sourceType !== targetType) {
      return {
        ok: false,
        reason: `data types do not match (${sourceType ?? "?"} → ${targetType ?? "?"})`,
      };
    }
  }
  const limit = connectionLimitReason(graph, source.pin, target.pin);
  if (limit) return { ok: false, reason: limit };
  return { ok: true };
}

export function normalizeConnection(
  graph: CanvasGraph,
  firstNodeId: string,
  firstPinId: string,
  secondNodeId: string,
  secondPinId: string,
): { sourcePinId: string; targetPinId: string } | null {
  const first = findPin(graph, firstPinId);
  const second = findPin(graph, secondPinId);
  if (!first || !second) return null;
  if (first.node.id !== firstNodeId || second.node.id !== secondNodeId) return null;
  if (first.pin.side === "output" && second.pin.side === "input") {
    return { sourcePinId: first.pin.id, targetPinId: second.pin.id };
  }
  if (first.pin.side === "input" && second.pin.side === "output") {
    return { sourcePinId: second.pin.id, targetPinId: first.pin.id };
  }
  return null;
}

export function buildWire(
  graph: CanvasGraph,
  wireId: string,
  sourcePinId: string,
  targetPinId: string,
  options: { elbowed?: boolean } = {},
): CanvasWire | null {
  const source = findPin(graph, sourcePinId);
  const target = findPin(graph, targetPinId);
  if (!source || !target) return null;
  return {
    id: wireId,
    sourceNodeId: source.node.id,
    sourcePinId: source.pin.id,
    targetNodeId: target.node.id,
    targetPinId: target.pin.id,
    kind: source.pin.kind,
    isError: source.pin.isError || target.pin.isError,
    dataType: source.pin.kind === "data" ? source.pin.type : null,
    waypoints: [],
    elbowed: options.elbowed === true,
  };
}

export interface WireCandidate {
  sourcePinId: string;
  targetPinId: string;
  kind: CanvasPin["kind"];
}

export interface BestEffortWireResult {
  wires: WireCandidate[];
  skippedAmbiguous: WireCandidate[];
  skippedReason: string | null;
}

export function findBestEffortWirePairs(
  graph: CanvasGraph,
  olderNodeId: string,
  latestNodeId: string,
): BestEffortWireResult {
  const older = findNode(graph, olderNodeId);
  const latest = findNode(graph, latestNodeId);
  if (!older || !latest) {
    return { wires: [], skippedAmbiguous: [], skippedReason: "one of the last two nodes no longer exists" };
  }
  const outputs = older.pins.filter((pin) => pin.side === "output");
  const inputs = latest.pins.filter((pin) => pin.side === "input");
  const candidates: WireCandidate[] = [];
  for (const source of outputs) {
    for (const target of inputs) {
      if (validateConnectionPins(graph, source.id, target.id).ok) {
        candidates.push({ sourcePinId: source.id, targetPinId: target.id, kind: source.kind });
      }
    }
  }
  if (candidates.length === 0) {
    return {
      wires: [],
      skippedAmbiguous: [],
      skippedReason: `no compatible output on ${older.title} can connect to an input on ${latest.title}`,
    };
  }
  const sourceCounts = new Map<string, number>();
  const targetCounts = new Map<string, number>();
  for (const candidate of candidates) {
    sourceCounts.set(candidate.sourcePinId, (sourceCounts.get(candidate.sourcePinId) ?? 0) + 1);
    targetCounts.set(candidate.targetPinId, (targetCounts.get(candidate.targetPinId) ?? 0) + 1);
  }
  const wires: WireCandidate[] = [];
  const skippedAmbiguous: WireCandidate[] = [];
  for (const candidate of candidates) {
    if (
      sourceCounts.get(candidate.sourcePinId) === 1 &&
      targetCounts.get(candidate.targetPinId) === 1
    ) {
      wires.push(candidate);
    } else {
      skippedAmbiguous.push(candidate);
    }
  }
  return { wires, skippedAmbiguous, skippedReason: null };
}
