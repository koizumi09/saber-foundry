import type { NodeDefinition } from "../types";
import { newId } from "./ids";
import type { CanvasNode, CanvasPin, PinKind, PinSide } from "./types";

export const NODE_WIDTH = 260;
export const HEADER_HEIGHT = 38;
export const ROW_HEIGHT = 28;
export const BOTTOM_PADDING = 10;
export const MIN_NODE_HEIGHT = 96;
export const PIN_SIZE = 20;
export const PIN_INSET = 16;

export interface NodeLayout {
  left: CanvasPin[];
  right: CanvasPin[];
  width: number;
  height: number;
}

export function sortSidePins(pins: CanvasPin[], side: PinSide): CanvasPin[] {
  return pins
    .filter((pin) => pin.side === side)
    .sort((a, b) => {
      if (a.kind !== b.kind) return a.kind === "exec" ? -1 : 1;
      return a.ordinal - b.ordinal;
    });
}

export function layoutPins(pins: CanvasPin[]): NodeLayout {
  const left = sortSidePins(pins, "input");
  const right = sortSidePins(pins, "output");
  const rows = Math.max(left.length, right.length);
  const height = Math.max(MIN_NODE_HEIGHT, HEADER_HEIGHT + rows * ROW_HEIGHT + BOTTOM_PADDING);
  return { left, right, width: NODE_WIDTH, height };
}

export function measureNode(pins: CanvasPin[]): { width: number; height: number } {
  const layout = layoutPins(pins);
  return { width: layout.width, height: layout.height };
}

export function pinRelativePosition(node: CanvasNode, pinId: string): { x: number; y: number } | null {
  const layout = layoutPins(node.pins);
  const leftIndex = layout.left.findIndex((pin) => pin.id === pinId);
  if (leftIndex >= 0) {
    return {
      x: PIN_INSET,
      y: HEADER_HEIGHT + leftIndex * ROW_HEIGHT + ROW_HEIGHT / 2,
    };
  }
  const rightIndex = layout.right.findIndex((pin) => pin.id === pinId);
  if (rightIndex >= 0) {
    return {
      x: node.width - PIN_INSET,
      y: HEADER_HEIGHT + rightIndex * ROW_HEIGHT + ROW_HEIGHT / 2,
    };
  }
  return null;
}

export function pinAbsolutePosition(node: CanvasNode, pinId: string): { x: number; y: number } | null {
  const relative = pinRelativePosition(node, pinId);
  if (!relative) return null;
  return { x: node.x + relative.x, y: node.y + relative.y };
}

export function nodeCenter(node: CanvasNode): { x: number; y: number } {
  return { x: node.x + node.width / 2, y: node.y + node.height / 2 };
}

export interface ExpectedPin {
  kind: PinKind;
  side: PinSide;
  ordinal: number;
  label: string | null;
  type: string | null;
  isError: boolean;
}

export function expectedPinsForDefinition(definition: NodeDefinition): ExpectedPin[] {
  const expected: ExpectedPin[] = [];
  for (let ordinal = 0; ordinal < definition.exec.in; ordinal += 1) {
    expected.push({
      kind: "exec",
      side: "input",
      ordinal,
      label: null,
      type: null,
      isError: false,
    });
  }
  for (let ordinal = 0; ordinal < definition.exec.out; ordinal += 1) {
    expected.push({
      kind: "exec",
      side: "output",
      ordinal,
      label: null,
      type: null,
      isError: false,
    });
  }
  if (definition.error) {
    expected.push({
      kind: "exec",
      side: "output",
      ordinal: definition.exec.out,
      label: null,
      type: null,
      isError: true,
    });
  }
  definition.inputs.forEach((spec, ordinal) => {
    expected.push({
      kind: "data",
      side: "input",
      ordinal,
      label: spec.name,
      type: spec.type,
      isError: false,
    });
  });
  definition.outputs.forEach((spec, ordinal) => {
    expected.push({
      kind: "data",
      side: "output",
      ordinal,
      label: spec.name,
      type: spec.type,
      isError: false,
    });
  });
  if (definition.error) {
    expected.push({
      kind: "data",
      side: "output",
      ordinal: definition.outputs.length,
      label: definition.error.name,
      type: definition.error.type,
      isError: true,
    });
  }
  return expected;
}

export function createPinsForDefinition(definition: NodeDefinition): CanvasPin[] {
  return expectedPinsForDefinition(definition).map((pin) => ({
    id: newId("pin"),
    ...pin,
  }));
}

export function createNodeFromDefinition(definition: NodeDefinition, x: number, y: number): CanvasNode {
  const pins = createPinsForDefinition(definition);
  const { width, height } = measureNode(pins);
  return {
    id: newId("node"),
    title: definition.name,
    kind: definition.kind,
    definition,
    pins,
    x,
    y,
    width,
    height,
    literalValue: definition.name === "literal" ? "" : null,
    ...(definition.name === "emit" || definition.name === "listen"
      ? { eventName: "", eventMode: definition.name === "emit" ? ("sequence" as const) : undefined }
      : {}),
  };
}

export function createNodeAt(definition: NodeDefinition, centerX: number, centerY: number): CanvasNode {
  const pins = createPinsForDefinition(definition);
  const { width, height } = measureNode(pins);
  return createNodeFromDefinition(
    definition,
    centerX - width / 2,
    centerY - height / 2,
  );
}

export function syncNodeLayout(node: CanvasNode): CanvasNode {
  const { width, height } = measureNode(node.pins);
  return { ...node, width, height };
}


export function dynamicExecSideForBuiltin(title: string): PinSide | null {
  if (title === "fork" || title === "sequence") return "output";
  if (title === "join") return "input";
  return null;
}

export const MIN_VARIABLE_EXEC_PINS = 2;
export const MAX_VARIABLE_EXEC_PINS = 16;

export function isEventBuiltin(title: string): boolean {
  return title === "emit" || title === "listen";
}
