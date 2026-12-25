import type { NodeDefinition } from "../types";

export type PinKind = "exec" | "data";
export type PinSide = "input" | "output";
export type CanvasNodeKind = "script" | "graph" | "builtin" | "unresolved";

export interface CanvasPin {
  id: string;
  kind: PinKind;
  side: PinSide;
  label: string | null;
  type: string | null;
  isError: boolean;
  ordinal: number;
}

export interface CanvasNode {
  id: string;
  title: string;
  kind: CanvasNodeKind;
  definition: NodeDefinition | null;
  pins: CanvasPin[];
  x: number;
  y: number;
  width: number;
  height: number;
  literalValue: string | null;
  eventName?: string | null;
  signalId?: string | null;
  eventMode?: "sequence" | "parallel";
  exposeReference?: boolean;
  callableFrozen?: boolean;
  variableName?: string | null;
}

export interface WirePoint {
  x: number;
  y: number;
}

export interface CanvasWire {
  id: string;
  sourceNodeId: string;
  sourcePinId: string;
  targetNodeId: string;
  targetPinId: string;
  kind: PinKind;
  isError: boolean;
  dataType: string | null;
  waypoints: WirePoint[];
  elbowed: boolean;
}

export interface CanvasComment {
  id: string;
  kind: "label" | "area";
  text: string;
  x: number;
  y: number;
  width: number;
  height: number;
  strokeColor?: string;
  backgroundColor?: string;
  stickToNodes?: boolean;
}

export interface CanvasGraph {
  nodes: CanvasNode[];
  wires: CanvasWire[];
  comments?: CanvasComment[];
}

export interface CanvasDiagnostic {
  code: string;
  message: string;
  severity: "error" | "warning";
  elementId: string | null;
}
