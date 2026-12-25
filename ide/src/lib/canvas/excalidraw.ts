import type { NodeDefinition, ProjectModel } from "../types";
import {
  findSignalById,
  findSignalByName,
  legacySignalDef,
  type GraphSignalDef,
  type SignalOutputDef,
} from "../graphSignals";
import type { GraphVariableDef } from "../graphVars";
import { orthogonalRoute } from "./edgePath";
import { inferLiteralType } from "./literals";
import { newId } from "./ids";
import { MIN_VARIABLE_EXEC_PINS } from "./layout";
import {
  PIN_SIZE,
  measureNode,
  pinRelativePosition,
  sortSidePins,
} from "./layout";
import {
  commentBackgroundColor,
  commentHasDefaultBackground,
  commentHasDefaultStroke,
  commentStrokeColor,
  STICKY_AREA_GROUP_ID,
} from "./comments";
import type {
  CanvasComment,
  CanvasDiagnostic,
  CanvasGraph,
  CanvasNode,
  CanvasPin,
  CanvasWire,
  PinKind,
  PinSide,
} from "./types";

interface Point {
  x: number;
  y: number;
}

interface Rect {
  x: number;
  y: number;
  width: number;
  height: number;
}

interface BoundElement {
  type: string;
  id: string;
}

interface SceneShape {
  id: string;
  type: "rectangle" | "diamond" | "ellipse";
  rect: Rect;
  angle: number;
  boundElements: BoundElement[];
  strokeColor: string | null;
  backgroundColor: string | null;
  groupIds: string[];
}

interface SceneArrow {
  id: string;
  start: Point;
  end: Point;
  waypoints: Point[];
  elbowed: boolean;
  hasFixedSegments: boolean;
  startBindingId: string | null;
  endBindingId: string | null;
  angle: number;
}

interface SceneText {
  id: string;
  rect: Rect;
  text: string;
  containerId: string | null;
  angle: number;
  strokeColor: string | null;
  backgroundColor: string | null;
  groupIds: string[];
}

type SceneElement = SceneShape | SceneArrow | SceneText;

interface SpatialPin {
  id: string;
  nodeId: string;
  kind: PinKind;
  side: PinSide;
  center: Point;
  label: string | null;
}

interface SpatialNode {
  id: string;
  title: string;
  rect: Rect;
  direction: { x: number; y: number };
  pins: SpatialPin[];
  config: string | null;
}

interface SpatialWire {
  id: string;
  sourcePinId: string;
  targetPinId: string;
  waypoints: Point[];
  elbowed: boolean;
}

interface SpatialGraph {
  nodes: SpatialNode[];
  wires: SpatialWire[];
}

const AXIS_TOLERANCE = 1;
const EPSILON = 1e-9;
const CONFIG_TEXT_PREFIX = "@saber-config:";

function rectCenter(rect: Rect): Point {
  return { x: rect.x + rect.width / 2, y: rect.y + rect.height / 2 };
}

function rectContains(rect: Rect, point: Point): boolean {
  return (
    point.x >= rect.x &&
    point.x <= rect.x + rect.width &&
    point.y >= rect.y &&
    point.y <= rect.y + rect.height
  );
}

function rectContainsRect(outer: Rect, inner: Rect): boolean {
  return (
    inner.x >= outer.x &&
    inner.y >= outer.y &&
    inner.x + inner.width <= outer.x + outer.width &&
    inner.y + inner.height <= outer.y + outer.height
  );
}

function rectDistanceTo(rect: Rect, point: Point): number {
  const dx = Math.max(rect.x - point.x, 0, point.x - (rect.x + rect.width));
  const dy = Math.max(rect.y - point.y, 0, point.y - (rect.y + rect.height));
  return Math.hypot(dx, dy);
}

function addDiag(
  diagnostics: CanvasDiagnostic[],
  severity: CanvasDiagnostic["severity"],
  code: string,
  message: string,
  elementId: string | null = null,
): void {
  diagnostics.push({ severity, code, message, elementId });
}

function asNumber(value: unknown): number | null {
  return typeof value === "number" && Number.isFinite(value) ? value : null;
}

function asString(value: unknown): string | null {
  return typeof value === "string" && value.length > 0 ? value : null;
}

function parseBinding(value: unknown): string | null {
  if (value === null || value === undefined) return null;
  if (typeof value !== "object") throw new Error("binding must be an object or null");
  const id = asString((value as Record<string, unknown>).elementId);
  if (!id) throw new Error("binding.elementId must be a non-empty string");
  return id;
}

function parseBoundElements(value: unknown): BoundElement[] {
  if (value === null || value === undefined) return [];
  if (!Array.isArray(value)) throw new Error("boundElements must be an array or null");
  return value.map((item) => {
    if (!item || typeof item !== "object") throw new Error("boundElements entry must be an object");
    const obj = item as Record<string, unknown>;
    const type = asString(obj.type);
    const id = asString(obj.id);
    if (!type || !id) throw new Error("boundElements entries need type and id strings");
    return { type, id };
  });
}

function parseStringArray(value: unknown): string[] {
  if (value === null || value === undefined) return [];
  if (!Array.isArray(value)) return [];
  return value.filter((item): item is string => typeof item === "string" && item.length > 0);
}

export function parseExcalidrawScene(data: unknown): SceneElement[] {
  if (!data || typeof data !== "object" || Array.isArray(data)) {
    throw new Error("scene must be a JSON object");
  }
  const doc = data as Record<string, unknown>;
  if (doc.type !== "excalidraw") throw new Error("scene.type must be 'excalidraw'");
  if (!Array.isArray(doc.elements)) throw new Error("scene.elements must be an array");

  const elements: SceneElement[] = [];
  const seen = new Set<string>();
  for (const [index, raw] of doc.elements.entries()) {
    if (!raw || typeof raw !== "object" || Array.isArray(raw)) {
      throw new Error(`elements[${index}] must be an object`);
    }
    const obj = raw as Record<string, unknown>;
    const id = asString(obj.id);
    const type = asString(obj.type);
    if (!id) throw new Error(`elements[${index}].id must be a non-empty string`);
    if (!type) throw new Error(`elements[${index}].type must be a non-empty string`);
    if (obj.isDeleted === true) continue;
    if (seen.has(id)) throw new Error(`duplicate element id '${id}'`);
    seen.add(id);

    if (type === "rectangle" || type === "diamond" || type === "ellipse") {
      const x = asNumber(obj.x);
      const y = asNumber(obj.y);
      const width = asNumber(obj.width);
      const height = asNumber(obj.height);
      if (x === null || y === null || width === null || height === null || width <= 0 || height <= 0) {
        throw new Error(`element '${id}' has invalid dimensions`);
      }
      elements.push({
        id,
        type,
        rect: { x, y, width, height },
        angle: asNumber(obj.angle) ?? 0,
        boundElements: parseBoundElements(obj.boundElements),
        strokeColor: asString(obj.strokeColor),
        backgroundColor: asString(obj.backgroundColor),
        groupIds: parseStringArray(obj.groupIds),
      });
    } else if (type === "arrow") {
      const x = asNumber(obj.x);
      const y = asNumber(obj.y);
      if (x === null || y === null) throw new Error(`arrow '${id}' has invalid position`);
      const points = obj.points;
      if (!Array.isArray(points) || points.length < 2) {
        throw new Error(`arrow '${id}' needs at least two points`);
      }
      const parsedPoints: Array<[number, number]> = points.map((point, pointIndex) => {
        if (!Array.isArray(point) || point.length !== 2) {
          throw new Error(`arrow '${id}' point ${pointIndex} must be a pair`);
        }
        const px = asNumber(point[0]);
        const py = asNumber(point[1]);
        if (px === null || py === null) throw new Error(`arrow '${id}' has non-numeric point`);
        return [px, py];
      });
      const first = parsedPoints[0];
      const last = parsedPoints[parsedPoints.length - 1];
      elements.push({
        id,
        start: { x: x + first[0], y: y + first[1] },
        end: { x: x + last[0], y: y + last[1] },
        waypoints: parsedPoints
          .slice(1, -1)
          .map(([px, py]) => ({ x: x + px, y: y + py })),
        elbowed: obj.elbowed === true,
        hasFixedSegments:
          Array.isArray(obj.fixedSegments) && obj.fixedSegments.length > 0,
        startBindingId: parseBinding(obj.startBinding),
        endBindingId: parseBinding(obj.endBinding),
        angle: asNumber(obj.angle) ?? 0,
      });
    } else if (type === "text") {
      const x = asNumber(obj.x);
      const y = asNumber(obj.y);
      const width = asNumber(obj.width) ?? 0;
      const height = asNumber(obj.height) ?? 0;
      if (x === null || y === null || typeof obj.text !== "string") {
        throw new Error(`text '${id}' has invalid fields`);
      }
      const containerRaw = obj.containerId;
      const containerId =
        containerRaw === null || containerRaw === undefined
          ? null
          : asString(containerRaw);
      if (containerRaw !== null && containerRaw !== undefined && !containerId) {
        throw new Error(`text '${id}' has invalid containerId`);
      }
      elements.push({
        id,
        rect: { x, y, width, height },
        text: obj.text,
        containerId,
        angle: asNumber(obj.angle) ?? 0,
        strokeColor: asString(obj.strokeColor),
        backgroundColor: asString(obj.backgroundColor),
        groupIds: parseStringArray(obj.groupIds),
      });
    }
    // Unknown element types are ignored.
  }
  return elements;
}

function classifyDirection(start: Point, end: Point): { x: number; y: number } | null {
  const dx = end.x - start.x;
  const dy = end.y - start.y;
  if (Math.abs(dy) <= AXIS_TOLERANCE && Math.abs(dx) > AXIS_TOLERANCE) {
    return { x: dx > 0 ? 1 : -1, y: 0 };
  }
  if (Math.abs(dx) <= AXIS_TOLERANCE && Math.abs(dy) > AXIS_TOLERANCE) {
    return { x: 0, y: dy > 0 ? 1 : -1 };
  }
  return null;
}

function extractSpatial(elements: SceneElement[]): {
  spatial: SpatialGraph | null;
  diagnostics: CanvasDiagnostic[];
  comments: CanvasComment[];
} {
  const diagnostics: CanvasDiagnostic[] = [];
  const comments: CanvasComment[] = [];
  const byId = new Map(elements.map((element) => [element.id, element]));
  const shapes = elements.filter(
    (element): element is SceneShape =>
      "rect" in element && "boundElements" in element,
  );
  const arrows = elements.filter((element): element is SceneArrow => "start" in element);
  const texts = elements.filter((element): element is SceneText => "text" in element);

  interface NodeDraft {
    id: string;
    title: string;
    rect: Rect;
    direction: { x: number; y: number } | null;
    pins: SpatialPin[];
    config: string | null;
  }

  const commentAreaIds = new Set<string>();
  for (const shape of shapes) {
    if (shape.type !== "rectangle") continue;
    const titleText = shape.boundElements
      .filter((bound) => bound.type === "text")
      .map((bound) => byId.get(bound.id))
      .find(
        (candidate): candidate is SceneText =>
          !!candidate &&
          "text" in candidate &&
          candidate.containerId === shape.id &&
          candidate.text.trim().startsWith("#"),
      );
    if (!titleText) continue;
    commentAreaIds.add(shape.id);
    const areaComment: CanvasComment = {
      id: shape.id,
      kind: "area",
      text: titleText.text.trim(),
      x: shape.rect.x,
      y: shape.rect.y,
      width: shape.rect.width,
      height: shape.rect.height,
    };
    if (shape.strokeColor && shape.strokeColor !== "transparent") {
      const candidate = { ...areaComment, strokeColor: shape.strokeColor };
      if (!commentHasDefaultStroke(candidate)) {
        areaComment.strokeColor = shape.strokeColor;
      }
    }
    if (shape.backgroundColor && shape.backgroundColor !== "transparent") {
      const candidate = { ...areaComment, backgroundColor: shape.backgroundColor };
      if (!commentHasDefaultBackground(candidate)) {
        areaComment.backgroundColor = shape.backgroundColor;
      }
    }
    if (shape.groupIds.includes(STICKY_AREA_GROUP_ID)) {
      areaComment.stickToNodes = true;
    }
    comments.push(areaComment);
  }

  const nodes = new Map<string, NodeDraft>();
  for (const shape of shapes) {
    if (shape.type !== "rectangle" || commentAreaIds.has(shape.id)) continue;
    if (Math.abs(shape.angle) > EPSILON) {
      addDiag(diagnostics, "error", "rotated-element", `rectangle '${shape.id}' is rotated`, shape.id);
      continue;
    }
    const titleIds: string[] = [];
    let config: string | null = null;
    for (const bound of shape.boundElements) {
      if (bound.type !== "text") continue;
      const boundElement = byId.get(bound.id);
      if (
        boundElement &&
        "text" in boundElement &&
        boundElement.text.trim().startsWith(CONFIG_TEXT_PREFIX)
      ) {
        if (config === null) {
          config = boundElement.text.trim().slice(CONFIG_TEXT_PREFIX.length).trim();
        }
        continue;
      }
      if (!titleIds.includes(bound.id)) titleIds.push(bound.id);
    }
    let title = "";
    if (titleIds.length === 0) {
      addDiag(diagnostics, "error", "node-title-missing", `node rectangle '${shape.id}' has no bound title text`, shape.id);
    } else if (titleIds.length > 1) {
      addDiag(diagnostics, "error", "node-title-multiple", `node rectangle '${shape.id}' has multiple bound titles`, shape.id);
    } else {
      const titleElement = byId.get(titleIds[0]);
      if (!titleElement || !("text" in titleElement)) {
        addDiag(diagnostics, "error", "node-title-unresolved", `node title '${titleIds[0]}' is missing`, shape.id);
      } else if (titleElement.containerId !== shape.id) {
        addDiag(diagnostics, "error", "node-title-binding-mismatch", `title '${titleElement.id}' containerId does not point to node '${shape.id}'`, titleElement.id);
      } else if (Math.abs(titleElement.angle) > EPSILON) {
        addDiag(diagnostics, "error", "rotated-element", `title text '${titleElement.id}' is rotated`, titleElement.id);
      } else {
        title = titleElement.text.trim();
        if (!title) addDiag(diagnostics, "error", "node-title-empty", `title text '${titleElement.id}' is empty`, titleElement.id);
      }
    }
    nodes.set(shape.id, {
      id: shape.id,
      title,
      rect: shape.rect,
      direction: null,
      pins: [],
      config,
    });
  }

  const directionCandidates = new Map<string, SceneArrow[]>();
  const wireCandidates: SceneArrow[] = [];
  for (const arrow of arrows) {
    if (Math.abs(arrow.angle) > EPSILON) continue;
    if (arrow.startBindingId !== null || arrow.endBindingId !== null) {
      wireCandidates.push(arrow);
      continue;
    }
    const owners = [...nodes.values()].filter(
      (node) => rectContains(node.rect, arrow.start) && rectContains(node.rect, arrow.end),
    );
    if (owners.length === 0) {
      addDiag(diagnostics, "warning", "dangling-wire", `unbound arrow '${arrow.id}' is not inside any node and was ignored`, arrow.id);
    } else if (owners.length > 1) {
      addDiag(diagnostics, "error", "arrow-ambiguous-owner", `unbound arrow '${arrow.id}' is inside multiple nodes`, arrow.id);
    } else {
      const list = directionCandidates.get(owners[0].id) ?? [];
      list.push(arrow);
      directionCandidates.set(owners[0].id, list);
    }
  }

  for (const node of nodes.values()) {
    const candidates = directionCandidates.get(node.id) ?? [];
    if (candidates.length === 0) {
      addDiag(diagnostics, "error", "node-missing-direction", `node '${node.id}' has no direction arrow`, node.id);
      continue;
    }
    if (candidates.length > 1) {
      addDiag(diagnostics, "error", "node-multiple-direction-arrows", `node '${node.id}' has multiple direction arrows`, node.id);
    }
    for (const arrow of candidates) {
      const direction = classifyDirection(arrow.start, arrow.end);
      if (!direction) {
        addDiag(diagnostics, "error", "direction-not-cardinal", `direction arrow '${arrow.id}' must be horizontal or vertical`, arrow.id);
        continue;
      }
      if (!node.direction) node.direction = direction;
    }
  }

  const pins = new Map<string, SpatialPin>();
  for (const shape of shapes) {
    if (shape.type !== "diamond" && shape.type !== "ellipse") continue;
    if (Math.abs(shape.angle) > EPSILON) {
      addDiag(diagnostics, "error", "rotated-element", `pin shape '${shape.id}' is rotated`, shape.id);
      continue;
    }
    const center = rectCenter(shape.rect);
    const owners = [...nodes.values()].filter((node) => rectContains(node.rect, center));
    if (owners.length === 0) {
      addDiag(diagnostics, "error", "pin-outside-node", `pin '${shape.id}' center is not inside any node`, shape.id);
      continue;
    }
    if (owners.length > 1) {
      addDiag(diagnostics, "error", "pin-ambiguous-owner", `pin '${shape.id}' is inside multiple nodes`, shape.id);
      continue;
    }
    const node = owners[0];
    if (!rectContainsRect(node.rect, shape.rect)) {
      addDiag(diagnostics, "error", "pin-not-contained", `pin shape '${shape.id}' extends outside node rectangle '${node.id}'`, shape.id);
    }
    const kind: PinKind = shape.type === "diamond" ? "exec" : "data";
    if (!node.direction) continue;
    const nodeCenter = rectCenter(node.rect);
    const projection =
      (center.x - nodeCenter.x) * node.direction.x +
      (center.y - nodeCenter.y) * node.direction.y;
    if (Math.abs(projection) <= EPSILON) {
      addDiag(diagnostics, "error", "pin-on-centerline", `pin '${shape.id}' lies on the node centerline`, shape.id);
      continue;
    }
    const side: PinSide = projection < 0 ? "input" : "output";
    const pin: SpatialPin = {
      id: shape.id,
      nodeId: node.id,
      kind,
      side,
      center,
      label: null,
    };
    pins.set(pin.id, pin);
    node.pins.push(pin);
  }

  for (const text of texts) {
    if (text.containerId !== null) continue;
    const stripped = text.text.trim();
    if (!stripped.startsWith("#")) continue;
    const labelComment: CanvasComment = {
      id: text.id,
      kind: "label",
      text: stripped,
      x: text.rect.x,
      y: text.rect.y,
      width: text.rect.width,
      height: text.rect.height,
    };
    if (text.strokeColor && text.strokeColor !== "transparent") {
      const candidate = { ...labelComment, strokeColor: text.strokeColor };
      if (!commentHasDefaultStroke(candidate)) {
        labelComment.strokeColor = text.strokeColor;
      }
    }
    if (text.backgroundColor && text.backgroundColor !== "transparent") {
      const candidate = { ...labelComment, backgroundColor: text.backgroundColor };
      if (!commentHasDefaultBackground(candidate)) {
        labelComment.backgroundColor = text.backgroundColor;
      }
    }
    comments.push(labelComment);
  }

  const labelsByNode = new Map<string, SceneText[]>();
  for (const text of texts) {
    if (text.containerId !== null) continue;
    if (Math.abs(text.angle) > EPSILON) continue;
    const stripped = text.text.trim();
    if (!stripped || stripped.startsWith("#")) continue;
    const center = rectCenter(text.rect);
    const owners = [...nodes.values()].filter((node) => rectContains(node.rect, center));
    if (owners.length === 0) continue;
    if (owners.length > 1) {
      addDiag(diagnostics, "error", "label-ambiguous-owner", `label '${text.id}' is inside multiple nodes`, text.id);
      continue;
    }
    const list = labelsByNode.get(owners[0].id) ?? [];
    list.push(text);
    labelsByNode.set(owners[0].id, list);
  }

  for (const node of nodes.values()) {
    const execInCount = node.pins.filter((pin) => pin.kind === "exec" && pin.side === "input").length;
    const execOutCount = node.pins.filter((pin) => pin.kind === "exec" && pin.side === "output").length;
    const candidateLabels = labelsByNode.get(node.id) ?? [];
    for (const pin of node.pins) {
      const labelable =
        pin.kind === "data" ||
        (pin.kind === "exec" && pin.side === "input" && execInCount > 1) ||
        (pin.kind === "exec" && pin.side === "output" && execOutCount > 1);
      if (!labelable || candidateLabels.length === 0) continue;
      const ranked = candidateLabels
        .map((label) => ({ distance: rectDistanceTo(label.rect, pin.center), label }))
        .sort((a, b) => a.distance - b.distance);
      const best = ranked[0];
      if (ranked.length > 1 && Math.abs(ranked[1].distance - best.distance) <= EPSILON) {
        addDiag(diagnostics, "error", "label-ambiguous-nearest", `pin '${pin.id}' has multiple nearest labels`, pin.id);
        continue;
      }
      pin.label = best.label.text.trim();
    }
  }

  const wires: SpatialWire[] = [];
  const wireCounts = new Map<string, number>();
  for (const arrow of wireCandidates) {
    if (arrow.startBindingId === null || arrow.endBindingId === null) {
      addDiag(diagnostics, "warning", "dangling-wire", `wire arrow '${arrow.id}' is dangling and was ignored`, arrow.id);
      continue;
    }
    const source = pins.get(arrow.startBindingId);
    const target = pins.get(arrow.endBindingId);
    if (!source || !target) {
      addDiag(diagnostics, "warning", "dangling-wire", `wire arrow '${arrow.id}' is dangling and was ignored`, arrow.id);
      continue;
    }
    if (source.side !== "output") {
      addDiag(diagnostics, "error", "wire-source-not-output", `wire arrow '${arrow.id}' starts at input pin '${source.id}'`, arrow.id);
      continue;
    }
    if (target.side !== "input") {
      addDiag(diagnostics, "error", "wire-target-not-input", `wire arrow '${arrow.id}' ends at output pin '${target.id}'`, arrow.id);
      continue;
    }
    if (source.kind !== target.kind) {
      addDiag(diagnostics, "error", "wire-kind-mismatch", `wire arrow '${arrow.id}' connects mismatched pin kinds`, arrow.id);
      continue;
    }
    if (source.kind === "exec") {
      if ((wireCounts.get(source.id) ?? 0) >= 1) {
        addDiag(diagnostics, "error", "exec-pin-wire-limit", `exec pin '${source.id}' is already connected to another wire`, source.id);
      }
      wireCounts.set(source.id, (wireCounts.get(source.id) ?? 0) + 1);
    } else {
      if ((wireCounts.get(target.id) ?? 0) >= 1) {
        addDiag(diagnostics, "error", "data-input-multiple-wires", `data input pin '${target.id}' already has an incoming wire`, target.id);
      }
      wireCounts.set(target.id, (wireCounts.get(target.id) ?? 0) + 1);
    }
    wires.push({
      id: arrow.id,
      sourcePinId: source.id,
      targetPinId: target.id,
      waypoints:
        arrow.elbowed && !arrow.hasFixedSegments ? [] : arrow.waypoints,
      elbowed: arrow.elbowed,
    });
  }

  if (diagnostics.some((diagnostic) => diagnostic.severity === "error")) {
    return { spatial: null, diagnostics, comments };
  }
  return {
    spatial: {
      nodes: [...nodes.values()].map((node) => ({
        id: node.id,
        title: node.title,
        rect: node.rect,
        direction: node.direction ?? { x: 1, y: 0 },
        pins: node.pins,
        config: node.config,
      })),
      wires,
    },
    diagnostics,
    comments,
  };
}

function makeDefinitionLookup(project: ProjectModel | null): Map<string, NodeDefinition> {
  const lookup = new Map<string, NodeDefinition>();
  if (!project) return lookup;
  for (const node of project.builtins) lookup.set(node.name, node);
  for (const node of project.nodes) {
    if (!lookup.has(node.name)) lookup.set(node.name, node);
  }
  return lookup;
}

function orderExecPins(
  pins: SpatialPin[],
  side: PinSide,
  diagnostics: CanvasDiagnostic[],
  nodeId: string,
): SpatialPin[] {
  if (pins.length <= 1) return [...pins];
  const parsed: Array<{ value: number; pin: SpatialPin }> = [];
  const seen = new Map<number, string>();
  let valid = true;
  for (const pin of pins) {
    if (pin.label === null) {
      addDiag(diagnostics, "error", "exec-pin-missing-label", `exec ${side} pin '${pin.id}' on node '${nodeId}' needs a numeric ordering label`, pin.id);
      valid = false;
      continue;
    }
    const text = pin.label.trim();
    if (!/^[0-9]+$/.test(text)) {
      addDiag(diagnostics, "error", "exec-pin-non-numeric-label", `exec ${side} pin '${pin.id}' on node '${nodeId}' has non-numeric label '${pin.label}'`, pin.id);
      valid = false;
      continue;
    }
    const value = Number.parseInt(text, 10);
    if (seen.has(value)) {
      addDiag(diagnostics, "error", "exec-pin-duplicate-label", `exec ${side} pin '${pin.id}' on node '${nodeId}' reuses ordering value ${value}`, pin.id);
      valid = false;
      continue;
    }
    seen.set(value, pin.id);
    parsed.push({ value, pin });
  }
  if (!valid) return [...pins];
  parsed.sort((a, b) => a.value - b.value);
  return parsed.map((item) => item.pin);
}

function mapExecPins(
  spatialPins: SpatialPin[],
  nodeId: string,
  side: PinSide,
  normalCount: number,
  errorCount: number,
  diagnostics: CanvasDiagnostic[],
): CanvasPin[] {
  const expected = normalCount + errorCount;
  if (spatialPins.length !== expected) {
    addDiag(
      diagnostics,
      "error",
      side === "input" ? "exec-input-count-mismatch" : "exec-output-count-mismatch",
      `node '${nodeId}' has ${spatialPins.length} exec ${side} pin(s) but definition expects ${expected}`,
      nodeId,
    );
  }
  const ordered = orderExecPins(spatialPins, side, diagnostics, nodeId);
  return ordered.map((pin, ordinal) => ({
    id: pin.id,
    kind: "exec",
    side,
    label: null,
    type: null,
    isError: errorCount > 0 && ordinal === normalCount,
    ordinal,
  }));
}

function mapDataPins(
  spatialPins: SpatialPin[],
  nodeId: string,
  side: PinSide,
  specs: Array<{ name: string; type: string; isError: boolean }>,
  diagnostics: CanvasDiagnostic[],
  acceptedAliases: Record<string, string> = {},
): CanvasPin[] {
  if (spatialPins.length !== specs.length) {
    addDiag(
      diagnostics,
      "error",
      side === "input" ? "data-input-count-mismatch" : "data-output-count-mismatch",
      `node '${nodeId}' has ${spatialPins.length} data ${side} pin(s) but definition expects ${specs.length}`,
      nodeId,
    );
  }
  if (specs.length === 0) {
    return spatialPins.map((pin, index) => ({
      id: pin.id,
      kind: "data",
      side,
      label: pin.label,
      type: null,
      isError: false,
      ordinal: index,
    }));
  }
  if (specs.length === 1 && spatialPins.length === 1) {
    const pin = spatialPins[0];
    const spec = specs[0];
    const canonicalLabel =
      pin.label !== null ? acceptedAliases[pin.label] ?? pin.label : null;
    if (canonicalLabel !== null && canonicalLabel !== spec.name) {
      addDiag(diagnostics, "error", "data-label-mismatch", `data ${side} pin '${pin.id}' on node '${nodeId}' is labeled '${pin.label}' but definition expects '${spec.name}'`, pin.id);
    }
    return [
      {
        id: pin.id,
        kind: "data",
        side,
        label: spec.name,
        type: spec.type,
        isError: spec.isError,
        ordinal: 0,
      },
    ];
  }
  const byName = new Map(specs.map((spec, index) => [spec.name, { spec, index }]));
  const seen = new Set<string>();
  const result: CanvasPin[] = [];
  let fallbackOrdinal = specs.length;
  for (const pin of spatialPins) {
    if (pin.label === null) {
      addDiag(diagnostics, "error", "data-pin-missing-label", `data ${side} pin '${pin.id}' on node '${nodeId}' needs a label`, pin.id);
      result.push({ id: pin.id, kind: "data", side, label: pin.label, type: null, isError: false, ordinal: fallbackOrdinal++ });
      continue;
    }
    const label = pin.label.trim();
    if (seen.has(label)) {
      addDiag(diagnostics, "error", "data-pin-duplicate-label", `data ${side} pin '${pin.id}' on node '${nodeId}' duplicates label '${label}'`, pin.id);
      result.push({ id: pin.id, kind: "data", side, label, type: null, isError: false, ordinal: fallbackOrdinal++ });
      continue;
    }
    const entry = byName.get(label);
    if (!entry) {
      addDiag(diagnostics, "error", "data-pin-unknown-label", `data ${side} pin '${pin.id}' on node '${nodeId}' has unknown label '${label}'`, pin.id);
      result.push({ id: pin.id, kind: "data", side, label, type: null, isError: false, ordinal: fallbackOrdinal++ });
      continue;
    }
    seen.add(label);
    result.push({
      id: pin.id,
      kind: "data",
      side,
      label: entry.spec.name,
      type: entry.spec.type,
      isError: entry.spec.isError,
      ordinal: entry.index,
    });
  }
  return result;
}

function mapReturnInputPins(
  spatialPins: SpatialPin[],
  diagnostics: CanvasDiagnostic[],
): CanvasPin[] {
  const ordered = [...spatialPins].sort(
    (a, b) => a.center.y - b.center.y || a.center.x - b.center.x,
  );
  return ordered.map((pin, ordinal) => {
    if (pin.label === null || !pin.label.trim()) {
      addDiag(
        diagnostics,
        "error",
        "data-pin-missing-label",
        `return data input pin '${pin.id}' needs a label`,
        pin.id,
      );
      return {
        id: pin.id,
        kind: "data",
        side: "input",
        label: null,
        type: null,
        isError: false,
        ordinal,
      };
    }
    const parsed = parseStartInputLabel(pin.label);
    return {
      id: pin.id,
      kind: "data",
      side: "input",
      label: parsed.name,
      type: parsed.type,
      isError: false,
      ordinal,
    };
  });
}

function mapStartOutputPins(
  spatialPins: SpatialPin[],
  diagnostics: CanvasDiagnostic[],
): CanvasPin[] {
  const ordered = [...spatialPins].sort(
    (a, b) => a.center.y - b.center.y || a.center.x - b.center.x,
  );
  return ordered.map((pin, ordinal) => {
    if (pin.label === null || !pin.label.trim()) {
      addDiag(
        diagnostics,
        "error",
        "data-pin-missing-label",
        `start data output pin '${pin.id}' needs a label`,
        pin.id,
      );
      return {
        id: pin.id,
        kind: "data",
        side: "output",
        label: null,
        type: null,
        isError: false,
        ordinal,
      };
    }
    const parsed = parseStartInputLabel(pin.label);
    return {
      id: pin.id,
      kind: "data",
      side: "output",
      label: parsed.name,
      type: parsed.type,
      isError: false,
      ordinal,
    };
  });
}

export interface StartInputLabel {
  name: string;
  type: string;
}

export function parseStartInputLabel(label: string): StartInputLabel {
  const trimmed = label.trim();
  const colon = trimmed.indexOf(":");
  if (colon > 0) {
    const name = trimmed.slice(0, colon).trim();
    const type = trimmed.slice(colon + 1).trim();
    if (name && type) return { name, type };
  }
  return { name: trimmed, type: "any" };
}

export function formatStartInputLabel(name: string | null, type: string | null): string {
  const trimmedName = (name ?? "").trim();
  const trimmedType = (type ?? "").trim();
  if (trimmedName && trimmedType) return `${trimmedName}: ${trimmedType}`;
  return trimmedName || trimmedType;
}

function mapLiteralOutputPins(
  spatialPins: SpatialPin[],
  nodeId: string,
  valueType: string,
  diagnostics: CanvasDiagnostic[],
): CanvasPin[] {
  if (spatialPins.length !== 1) {
    addDiag(
      diagnostics,
      "error",
      "data-output-count-mismatch",
      `node '${nodeId}' has ${spatialPins.length} data output pin(s) but definition expects 1`,
      nodeId,
    );
  }
  return spatialPins.map((pin, ordinal) => ({
    id: pin.id,
    kind: "data",
    side: "output",
    label: "value",
    type: valueType,
    isError: false,
    ordinal,
  }));
}

function mapDynamicBuiltinPins(
  spatialNode: SpatialNode,
  definition: NodeDefinition,
  diagnostics: CanvasDiagnostic[],
  variables: GraphVariableDef[] = [],
  variableName: string | null = null,
): CanvasPin[] {
  const execIns = spatialNode.pins.filter((pin) => pin.kind === "exec" && pin.side === "input");
  const execOuts = spatialNode.pins.filter((pin) => pin.kind === "exec" && pin.side === "output");
  const dataIns = spatialNode.pins.filter((pin) => pin.kind === "data" && pin.side === "input");
  const dataOuts = spatialNode.pins.filter((pin) => pin.kind === "data" && pin.side === "output");
  if (spatialNode.title === "fork" || spatialNode.title === "sequence") {
    const expectedOuts = Math.max(MIN_VARIABLE_EXEC_PINS, execOuts.length);
    if (execOuts.length < MIN_VARIABLE_EXEC_PINS) {
      addDiag(
        diagnostics,
        "error",
        "exec-output-count-mismatch",
        `node '${spatialNode.id}' (${spatialNode.title}) must have at least ${MIN_VARIABLE_EXEC_PINS} exec output pins, found ${execOuts.length}`,
        spatialNode.id,
      );
    }
    return [
      ...mapExecPins(execIns, spatialNode.id, "input", 1, 0, diagnostics),
      ...mapExecPins(execOuts, spatialNode.id, "output", expectedOuts, 0, diagnostics),
      ...mapDataPins(dataIns, spatialNode.id, "input", [], diagnostics),
      ...mapDataPins(dataOuts, spatialNode.id, "output", [], diagnostics),
    ];
  }
  if (spatialNode.title === "join") {
    const expectedIns = Math.max(MIN_VARIABLE_EXEC_PINS, execIns.length);
    if (execIns.length < MIN_VARIABLE_EXEC_PINS) {
      addDiag(
        diagnostics,
        "error",
        "exec-input-count-mismatch",
        `node '${spatialNode.id}' (join) must have at least ${MIN_VARIABLE_EXEC_PINS} exec input pins, found ${execIns.length}`,
        spatialNode.id,
      );
    }
    return [
      ...mapExecPins(execIns, spatialNode.id, "input", expectedIns, 0, diagnostics),
      ...mapExecPins(execOuts, spatialNode.id, "output", 1, 0, diagnostics),
      ...mapDataPins(dataIns, spatialNode.id, "input", [], diagnostics),
      ...mapDataPins(dataOuts, spatialNode.id, "output", [], diagnostics),
    ];
  }
  if (spatialNode.title === "var" || spatialNode.title === "var_set") {
    const variableNameTrimmed = (variableName ?? "").trim();
    const variable = variables.find((item) => item.name === variableNameTrimmed);
    const varType = variable?.type ?? (spatialNode.title === "var" ? "queue" : "any");
    const pinName = variableNameTrimmed || "value";
    const aliases = { value: pinName };
    if (spatialNode.title === "var") {
      return [
        ...mapExecPins(execIns, spatialNode.id, "input", 0, 0, diagnostics),
        ...mapExecPins(execOuts, spatialNode.id, "output", 0, 0, diagnostics),
        ...mapDataPins(dataIns, spatialNode.id, "input", [], diagnostics),
        ...mapDataPins(
          dataOuts,
          spatialNode.id,
          "output",
          [{ name: pinName, type: varType, isError: false }],
          diagnostics,
          aliases,
        ),
      ];
    }
    return [
      ...mapExecPins(execIns, spatialNode.id, "input", 1, 0, diagnostics),
      ...mapExecPins(execOuts, spatialNode.id, "output", 1, 0, diagnostics),
      ...mapDataPins(
        dataIns,
        spatialNode.id,
        "input",
        [{ name: pinName, type: varType, isError: false }],
        diagnostics,
        aliases,
      ),
      ...(dataOuts.length === 0
        ? [
            {
              id: newId("pin"),
              kind: "data" as const,
              side: "output" as const,
              label: pinName,
              type: varType,
              isError: false,
              ordinal: 0,
            },
          ]
        : mapDataPins(
            dataOuts,
            spatialNode.id,
            "output",
            [{ name: pinName, type: varType, isError: false }],
            diagnostics,
            aliases,
          )),
    ];
  }
  if (spatialNode.title === "break_tuple") {
    const inputSpecs = [{ name: "tuple", type: "any", isError: false }];
    const outPins = [...dataOuts].sort((a, b) => a.center.y - b.center.y || a.center.x - b.center.x);
    const result: CanvasPin[] = [
      ...mapExecPins(execIns, spatialNode.id, "input", 0, 0, diagnostics),
      ...mapExecPins(execOuts, spatialNode.id, "output", 0, 0, diagnostics),
      ...mapDataPins(dataIns, spatialNode.id, "input", inputSpecs, diagnostics),
    ];
    if (outPins.length < 1) {
      addDiag(
        diagnostics,
        "error",
        "data-output-count-mismatch",
        `node '${spatialNode.id}' (break_tuple) needs at least 1 data output pin`,
        spatialNode.id,
      );
    }
    result.push(
      ...outPins.map((pin, ordinal) => ({
        id: pin.id,
        kind: "data" as const,
        side: "output" as const,
        label: pin.label?.trim() || `item${ordinal}`,
        type: "any",
        isError: false,
        ordinal,
      })),
    );
    return result;
  }
  return mapPinsToDefinition(spatialNode, definition, diagnostics);
}

function mapPinsToDefinition(
  spatialNode: SpatialNode,
  definition: NodeDefinition,
  diagnostics: CanvasDiagnostic[],
  extraOutputs: Array<{ name: string; type: string; isError: boolean }> = [],
): CanvasPin[] {
  const execIns = spatialNode.pins.filter((pin) => pin.kind === "exec" && pin.side === "input");
  const execOuts = spatialNode.pins.filter((pin) => pin.kind === "exec" && pin.side === "output");
  const dataIns = spatialNode.pins.filter((pin) => pin.kind === "data" && pin.side === "input");
  const dataOuts = spatialNode.pins.filter((pin) => pin.kind === "data" && pin.side === "output");
  const errorCount = definition.error ? 1 : 0;
  const inputSpecs = definition.inputs.map((spec) => ({ ...spec, isError: false }));
  const outputSpecs = [
    ...definition.outputs.map((spec) => ({ ...spec, isError: false })),
    ...extraOutputs,
    ...(definition.error ? [{ ...definition.error, isError: true }] : []),
  ];
  return [
    ...mapExecPins(execIns, spatialNode.id, "input", definition.exec.in, 0, diagnostics),
    ...mapExecPins(execOuts, spatialNode.id, "output", definition.exec.out, errorCount, diagnostics),
    ...mapDataPins(dataIns, spatialNode.id, "input", inputSpecs, diagnostics),
    ...mapDataPins(dataOuts, spatialNode.id, "output", outputSpecs, diagnostics),
  ];
}

function signalPinSpecs(
  outputs: SignalOutputDef[],
): Array<{ name: string; type: string; isError: false }> {
  return outputs.map((output) => ({
    name: output.name,
    type: output.type,
    isError: false as const,
  }));
}

function unresolvedSignalSpecs(
  spatialNode: SpatialNode,
  side: "input" | "output",
): Array<{ name: string; type: string; isError: false }> {
  const pins = spatialNode.pins
    .filter((pin) => pin.kind === "data" && pin.side === side)
    .sort((a, b) => a.center.y - b.center.y || a.center.x - b.center.x);
  if (pins.length === 0) return [];
  if (pins.length === 1) {
    return [{ name: pins[0].label?.trim() || "payload", type: "any", isError: false }];
  }
  return pins.map((pin, index) => ({
    name: pin.label?.trim() || `value${index}`,
    type: "any",
    isError: false as const,
  }));
}

function fallbackPins(spatialNode: SpatialNode): CanvasPin[] {
  const result: CanvasPin[] = [];
  for (const side of ["input", "output"] as const) {
    for (const kind of ["exec", "data"] as const) {
      const pins = spatialNode.pins.filter((pin) => pin.side === side && pin.kind === kind);
      pins.forEach((pin, ordinal) => {
        result.push({
          id: pin.id,
          kind,
          side,
          label: pin.label,
          type: null,
          isError: false,
          ordinal,
        });
      });
    }
  }
  return result;
}

interface NodeConfigData {
  eventName: string | null;
  signalId: string | null;
  eventMode: "sequence" | "parallel" | undefined;
  exposeReference: boolean;
  callableFrozen: boolean;
  variableName: string | null;
}

function parseNodeConfig(config: string | null): NodeConfigData {
  const empty: NodeConfigData = {
    eventName: null,
    signalId: null,
    eventMode: undefined,
    exposeReference: false,
    callableFrozen: true,
    variableName: null,
  };
  if (!config) return empty;
  try {
    const parsed = JSON.parse(config) as unknown;
    if (!parsed || typeof parsed !== "object" || Array.isArray(parsed)) return empty;
    const obj = parsed as Record<string, unknown>;
    return {
      eventName: typeof obj.event === "string" ? obj.event : null,
      signalId: typeof obj.signal === "string" ? obj.signal : null,
      eventMode:
        obj.mode === "parallel" || obj.mode === "sequence" ? obj.mode : undefined,
      exposeReference: obj.expose_reference === true,
      callableFrozen: obj.frozen !== false,
      variableName: typeof obj.variable === "string" ? obj.variable : null,
    };
  } catch {
    return empty;
  }
}

export interface CanvasImportResult {
  graph: CanvasGraph;
  diagnostics: CanvasDiagnostic[];
}

export function importExcalidrawGraph(
  raw: unknown,
  project: ProjectModel | null,
  signals: GraphSignalDef[] = [],
  variables: GraphVariableDef[] = [],
): CanvasImportResult {
  let elements: SceneElement[];
  try {
    elements = parseExcalidrawScene(raw);
  } catch (error) {
    return {
      graph: { nodes: [], wires: [], comments: [] },
      diagnostics: [
        {
          severity: "error",
          code: "scene-invalid",
          message: error instanceof Error ? error.message : String(error),
          elementId: null,
        },
      ],
    };
  }
  const extraction = extractSpatial(elements);
  const diagnostics = [...extraction.diagnostics];
  if (!extraction.spatial) {
    return {
      graph: { nodes: [], wires: [], comments: extraction.comments },
      diagnostics,
    };
  }

  const definitions = makeDefinitionLookup(project);
  const nodeById = new Map<string, CanvasNode>();
  const pinInfo = new Map<string, { nodeId: string; pin: CanvasPin }>();
  for (const spatialNode of extraction.spatial.nodes) {
    const definition = definitions.get(spatialNode.title) ?? null;
    const isStart = spatialNode.title === "start" && definition !== null;
    const isReturn = spatialNode.title === "return" && definition !== null;
    const isLiteral = spatialNode.title === "literal" && definition !== null;
    const isDynamicBuiltin =
      spatialNode.title === "fork" ||
      spatialNode.title === "join" ||
      spatialNode.title === "sequence" ||
      spatialNode.title === "break_tuple" ||
      spatialNode.title === "var" ||
      spatialNode.title === "var_set";
    const parsedConfig = parseNodeConfig(spatialNode.config);
    let pins: CanvasPin[];
    let literalValue: string | null = null;
    let eventName: string | null = null;
    let signalId: string | null = null;
    let eventMode: "sequence" | "parallel" | undefined = undefined;
    if (isStart && definition) {
      pins = [
        ...mapExecPins(
          spatialNode.pins.filter((pin) => pin.kind === "exec" && pin.side === "input"),
          spatialNode.id,
          "input",
          0,
          0,
          diagnostics,
        ),
        ...mapExecPins(
          spatialNode.pins.filter((pin) => pin.kind === "exec" && pin.side === "output"),
          spatialNode.id,
          "output",
          1,
          0,
          diagnostics,
        ),
        ...mapDataPins(
          spatialNode.pins.filter((pin) => pin.kind === "data" && pin.side === "input"),
          spatialNode.id,
          "input",
          [],
          diagnostics,
        ),
        ...mapStartOutputPins(
          spatialNode.pins.filter((pin) => pin.kind === "data" && pin.side === "output"),
          diagnostics,
        ),
      ];
    } else if (isReturn && definition) {
      pins = [
        ...mapExecPins(
          spatialNode.pins.filter((pin) => pin.kind === "exec" && pin.side === "input"),
          spatialNode.id,
          "input",
          1,
          0,
          diagnostics,
        ),
        ...mapExecPins(
          spatialNode.pins.filter((pin) => pin.kind === "exec" && pin.side === "output"),
          spatialNode.id,
          "output",
          0,
          0,
          diagnostics,
        ),
        ...mapReturnInputPins(
          spatialNode.pins.filter((pin) => pin.kind === "data" && pin.side === "input"),
          diagnostics,
        ),
        ...mapDataPins(
          spatialNode.pins.filter((pin) => pin.kind === "data" && pin.side === "output"),
          spatialNode.id,
          "output",
          [],
          diagnostics,
        ),
      ];
    } else if ((spatialNode.title === "emit" || spatialNode.title === "listen") && definition) {
      const declared = parsedConfig.signalId
        ? findSignalById(signals, parsedConfig.signalId)
        : findSignalByName(signals, parsedConfig.eventName);
      signalId = parsedConfig.signalId;
      eventName = declared?.name ?? parsedConfig.eventName ?? parsedConfig.signalId ?? "";
      eventMode =
        spatialNode.title === "emit" ? (parsedConfig.eventMode ?? "sequence") : undefined;
      let outputs: SignalOutputDef[];
      if (declared) {
        outputs = declared.outputs;
      } else if (parsedConfig.signalId) {
        outputs = unresolvedSignalSpecs(
          spatialNode,
          spatialNode.title === "emit" ? "input" : "output",
        );
      } else {
        outputs = legacySignalDef(eventName).outputs;
      }
      const signalDefinition: NodeDefinition = {
        ...definition,
        inputs:
          spatialNode.title === "emit"
            ? signalPinSpecs(outputs)
            : definition.inputs,
        outputs:
          spatialNode.title === "listen"
            ? signalPinSpecs(outputs)
            : definition.outputs,
      };
      pins = mapPinsToDefinition(spatialNode, signalDefinition, diagnostics);
    } else if (isLiteral && definition) {
      const dataOutputs = spatialNode.pins.filter(
        (pin) => pin.kind === "data" && pin.side === "output",
      );
      literalValue = dataOutputs.length === 1 ? dataOutputs[0].label : null;
      const literalType = inferLiteralType(literalValue ?? "");
      pins = [
        ...mapExecPins(
          spatialNode.pins.filter((pin) => pin.kind === "exec" && pin.side === "input"),
          spatialNode.id,
          "input",
          definition.exec.in,
          0,
          diagnostics,
        ),
        ...mapExecPins(
          spatialNode.pins.filter((pin) => pin.kind === "exec" && pin.side === "output"),
          spatialNode.id,
          "output",
          definition.exec.out,
          0,
          diagnostics,
        ),
        ...mapDataPins(
          spatialNode.pins.filter((pin) => pin.kind === "data" && pin.side === "input"),
          spatialNode.id,
          "input",
          definition.inputs.map((spec) => ({ ...spec, isError: false })),
          diagnostics,
        ),
        ...mapLiteralOutputPins(dataOutputs, spatialNode.id, literalType, diagnostics),
      ];
    } else if (isDynamicBuiltin && definition) {
      pins = mapDynamicBuiltinPins(
        spatialNode,
        definition,
        diagnostics,
        variables,
        parsedConfig.variableName,
      );
    } else {
      if (definition) {
        const extraOutputs = parsedConfig.exposeReference
          ? [{ name: "callable_ref", type: "callable", isError: false }]
          : [];
        pins = mapPinsToDefinition(spatialNode, definition, diagnostics, extraOutputs);
      } else {
        pins = fallbackPins(spatialNode);
      }
    }
    const { width, height } = measureNode(pins);
    const node: CanvasNode = {
      id: spatialNode.id,
      title: spatialNode.title,
      kind: definition?.kind ?? "unresolved",
      definition,
      pins,
      x: spatialNode.rect.x,
      y: spatialNode.rect.y,
      width,
      height,
      literalValue,
      ...(spatialNode.title === "emit" || spatialNode.title === "listen"
        ? {
            eventName,
            signalId,
            ...(spatialNode.title === "emit" ? { eventMode } : {}),
          }
        : {}),
      ...(definition && definition.kind !== "builtin"
        ? { exposeReference: parsedConfig.exposeReference, callableFrozen: parsedConfig.callableFrozen }
        : {}),
      ...(spatialNode.title === "var" || spatialNode.title === "var_set"
        ? { variableName: parsedConfig.variableName }
        : {}),
    };
    nodeById.set(node.id, node);
    for (const pin of pins) pinInfo.set(pin.id, { nodeId: node.id, pin });
  }

  const wires: CanvasWire[] = [];
  for (const spatialWire of extraction.spatial.wires) {
    const source = pinInfo.get(spatialWire.sourcePinId);
    const target = pinInfo.get(spatialWire.targetPinId);
    if (!source || !target) continue;
    wires.push({
      id: spatialWire.id,
      sourceNodeId: source.nodeId,
      sourcePinId: source.pin.id,
      targetNodeId: target.nodeId,
      targetPinId: target.pin.id,
      kind: source.pin.kind,
      isError: source.pin.isError || target.pin.isError,
      dataType: source.pin.kind === "data" ? source.pin.type : null,
      waypoints: spatialWire.waypoints.map((point) => ({ x: point.x, y: point.y })),
      elbowed: spatialWire.elbowed,
    });
  }

  return {
    graph: { nodes: [...nodeById.values()], wires, comments: extraction.comments },
    diagnostics,
  };
}

let seedCounter = 1000;

function nextSeed(): number {
  seedCounter += 1;
  return seedCounter;
}

function uniqueId(base: string, used: Set<string>): string {
  if (!used.has(base)) {
    used.add(base);
    return base;
  }
  let index = 1;
  while (used.has(`${base}-${index}`)) index += 1;
  const id = `${base}-${index}`;
  used.add(id);
  return id;
}

function commonElement(
  id: string,
  type: string,
  strokeColor: string,
  backgroundColor: string,
  index: number,
  boundElements: BoundElement[] | null = null,
): Record<string, unknown> {
  return {
    id,
    type,
    angle: 0,
    strokeColor,
    backgroundColor,
    fillStyle: "solid",
    strokeWidth: 2,
    strokeStyle: "solid",
    roughness: 1,
    opacity: 100,
    groupIds: [],
    frameId: null,
    index: `a${index}`,
    roundness: null,
    seed: nextSeed(),
    version: 1,
    versionNonce: nextSeed() * 100,
    isDeleted: false,
    boundElements,
    updated: 1,
    link: null,
    locked: false,
  };
}

function pushLabel(
  elements: Record<string, unknown>[],
  used: Set<string>,
  idBase: string,
  text: string,
  x: number,
  y: number,
  width: number,
  elementIndex: () => number,
): void {
  const id = uniqueId(idBase, used);
  elements.push({
    ...commonElement(id, "text", "#1e1e1e", "transparent", elementIndex()),
    x,
    y,
    width,
    height: 20,
    text,
    fontSize: 13,
    fontFamily: 1,
    textAlign: "left",
    verticalAlign: "top",
    containerId: null,
    originalText: text,
    lineHeight: 1.25,
    autoResize: true,
  });
}

export function emptyExcalidrawDocument(): Record<string, unknown> {
  return {
    type: "excalidraw",
    version: 2,
    source: "https://excalidraw.com",
    elements: [],
    appState: { gridSize: null, viewBackgroundColor: "#ffffff" },
    files: {},
  };
}

export function serializeCanvasGraph(graph: CanvasGraph): Record<string, unknown> {
  const elements: Record<string, unknown>[] = [];
  const used = new Set<string>();
  for (const node of graph.nodes) {
    used.add(node.id);
    for (const pin of node.pins) used.add(pin.id);
  }
  for (const wire of graph.wires) used.add(wire.id);
  const comments = graph.comments ?? [];
  for (const comment of comments) used.add(comment.id);
  let elementCounter = 0;
  const nextIndex = () => {
    const value = elementCounter;
    elementCounter += 1;
    return value;
  };

  const pinElements = new Map<string, Record<string, unknown>>();
  const pinCenters = new Map<string, Point>();

  for (const comment of comments) {
    if (comment.kind !== "area") continue;
    const titleId = uniqueId(`${comment.id}__title`, used);
    elements.push({
      ...commonElement(
        comment.id,
        "rectangle",
        commentStrokeColor(comment),
        commentBackgroundColor(comment),
        nextIndex(),
        [{ type: "text", id: titleId }],
      ),
      x: comment.x,
      y: comment.y,
      width: comment.width,
      height: comment.height,
      roundness: { type: 3 },
      strokeStyle: "dashed",
      ...(comment.stickToNodes ? { groupIds: [STICKY_AREA_GROUP_ID] } : {}),
    });
    elements.push({
      ...commonElement(titleId, "text", "#8a6a1f", "transparent", nextIndex()),
      x: comment.x + 10,
      y: comment.y + 8,
      width: Math.max(40, comment.width - 20),
      height: 24,
      text: comment.text,
      fontSize: 15,
      fontFamily: 1,
      textAlign: "left",
      verticalAlign: "top",
      containerId: comment.id,
      originalText: comment.text,
      lineHeight: 1.25,
      autoResize: true,
    });
  }

  for (const node of graph.nodes) {
    const { width, height } = measureNode(node.pins);
    const nodeWidth = node.width || width;
    const nodeHeight = node.height || height;
    const headingId = uniqueId(`${node.id}__title`, used);
    const configObj: Record<string, unknown> = {};
    if (node.title === "emit") {
      if (node.signalId) configObj.signal = node.signalId;
      else configObj.event = node.eventName ?? "";
      configObj.mode = node.eventMode ?? "sequence";
    } else if (node.title === "listen") {
      if (node.signalId) configObj.signal = node.signalId;
      else configObj.event = node.eventName ?? "";
    } else if (node.definition && node.definition.kind !== "builtin") {
      if (node.exposeReference) configObj.expose_reference = true;
      if (node.exposeReference && node.callableFrozen === false) configObj.frozen = false;
    } else if (node.title === "var" || node.title === "var_set") {
      configObj.variable = node.variableName ?? "";
    }
    const hasConfig = Object.keys(configObj).length > 0;
    const configId = hasConfig ? uniqueId(`${node.id}__config`, used) : null;
    const boundElements = [{ type: "text", id: headingId }];
    if (configId) boundElements.push({ type: "text", id: configId });
    const rect: Record<string, unknown> = {
      ...commonElement(node.id, "rectangle", "#1e1e1e", "#d0ebff", nextIndex(), boundElements),
      x: node.x,
      y: node.y,
      width: nodeWidth,
      height: nodeHeight,
      roundness: { type: 3 },
    };
    elements.push(rect);
    elements.push({
      ...commonElement(headingId, "text", "#1e1e1e", "transparent", nextIndex()),
      x: node.x,
      y: node.y + 7,
      width: nodeWidth,
      height: 24,
      text: node.title,
      fontSize: 18,
      fontFamily: 1,
      textAlign: "center",
      verticalAlign: "top",
      containerId: node.id,
      originalText: node.title,
      lineHeight: 1.25,
      autoResize: true,
    });
    if (configId) {
      const eventConfig = JSON.stringify(configObj);
      elements.push({
        ...commonElement(configId, "text", "#7f8b96", "transparent", nextIndex()),
        x: node.x + 8,
        y: node.y + nodeHeight - 26,
        width: Math.max(40, nodeWidth - 16),
        height: 18,
        text: `${CONFIG_TEXT_PREFIX}${eventConfig}`,
        fontSize: 9,
        fontFamily: 1,
        textAlign: "left",
        verticalAlign: "top",
        containerId: node.id,
        originalText: `${CONFIG_TEXT_PREFIX}${eventConfig}`,
        lineHeight: 1.2,
        autoResize: true,
      });
    }

    const dirId = uniqueId(`${node.id}__dir`, used);
    elements.push({
      ...commonElement(dirId, "arrow", "#495057", "transparent", nextIndex()),
      x: node.x + nodeWidth / 2 - 20,
      y: node.y + nodeHeight - 13,
      width: 40,
      height: 0,
      roundness: { type: 2 },
      points: [[0, 0], [40, 0]],
      lastCommittedPoint: null,
      startBinding: null,
      endBinding: null,
      startArrowhead: null,
      endArrowhead: "arrow",
    });

    for (const pin of node.pins) {
      const relative = pinRelativePosition(node, pin.id);
      if (!relative) continue;
      const center = { x: node.x + relative.x, y: node.y + relative.y };
      pinCenters.set(pin.id, center);
      const pinEl: Record<string, unknown> = {
        ...commonElement(
          pin.id,
          pin.kind === "exec" ? "diamond" : "ellipse",
          "#1e1e1e",
          "#ffffff",
          nextIndex(),
          null,
        ),
        x: center.x - PIN_SIZE / 2,
        y: center.y - PIN_SIZE / 2,
        width: PIN_SIZE,
        height: PIN_SIZE,
      };
      elements.push(pinEl);
      pinElements.set(pin.id, pinEl);
    }

    const placePinLabel = (pin: CanvasPin, text: string, width: number) => {
      const center = pinCenters.get(pin.id);
      if (!center) return;
      let labelX =
        pin.side === "input" ? center.x + PIN_SIZE / 2 + 6 : center.x - PIN_SIZE / 2 - 6 - width;
      const minX = node.x + 6;
      const maxX = node.x + nodeWidth - width - 6;
      labelX = Math.max(minX, Math.min(labelX, maxX));
      pushLabel(
        elements,
        used,
        `${pin.id}__label`,
        text,
        labelX,
        center.y - 10,
        width,
        nextIndex,
      );
    };

    for (const pin of node.pins) {
      if (pin.kind === "data") {
        let text: string;
        if (node.title === "start" && pin.side === "output") {
          text = formatStartInputLabel(pin.label, pin.type);
        } else if (node.title === "return" && pin.side === "input") {
          text = formatStartInputLabel(pin.label, pin.type);
        } else if (node.title === "literal" && pin.side === "output") {
          text = node.literalValue ?? "";
        } else {
          text = pin.label ?? `pin_${pin.ordinal}`;
        }
        if (!text) continue;
        const labelWidth = Math.max(12, text.length * 8);
        placePinLabel(pin, text, labelWidth);
      }
    }
    const execInputs = sortSidePins(node.pins, "input").filter((pin) => pin.kind === "exec");
    const execOutputs = sortSidePins(node.pins, "output").filter((pin) => pin.kind === "exec");
    if (execInputs.length > 1) {
      execInputs.forEach((pin, index) => placePinLabel(pin, String(index), 12));
    }
    if (execOutputs.length > 1) {
      execOutputs.forEach((pin, index) => placePinLabel(pin, String(index), 12));
    }
  }

  for (const wire of graph.wires) {
    const sourcePin = graph.nodes
      .flatMap((node) => node.pins)
      .find((pin) => pin.id === wire.sourcePinId);
    const targetPin = graph.nodes
      .flatMap((node) => node.pins)
      .find((pin) => pin.id === wire.targetPinId);
    if (!sourcePin || !targetPin) continue;
    const sourceCenter = pinCenters.get(sourcePin.id);
    const targetCenter = pinCenters.get(targetPin.id);
    const sourceEl = pinElements.get(sourcePin.id);
    const targetEl = pinElements.get(targetPin.id);
    if (!sourceCenter || !targetCenter || !sourceEl || !targetEl) continue;
    const routePoints: Point[] = wire.elbowed
      ? orthogonalRoute(sourceCenter, wire.waypoints ?? [], targetCenter)
      : [sourceCenter, ...(wire.waypoints ?? []), targetCenter];
    const minX = Math.min(...routePoints.map((point) => point.x));
    const minY = Math.min(...routePoints.map((point) => point.y));
    const maxX = Math.max(...routePoints.map((point) => point.x));
    const maxY = Math.max(...routePoints.map((point) => point.y));
    const width = maxX - minX;
    const height = maxY - minY;
    const strokeColor = wire.isError ? "#e03131" : wire.kind === "exec" ? "#495057" : "#1971c2";
    const localPoints: Array<[number, number]> = routePoints.map((point) => [
      point.x - minX,
      point.y - minY,
    ]);
    const fixedSegments: Array<Record<string, unknown>> = [];
    if (wire.elbowed && (wire.waypoints?.length ?? 0) > 0 && localPoints.length >= 4) {
      for (let pointIndex = 2; pointIndex <= localPoints.length - 2; pointIndex += 1) {
        fixedSegments.push({
          index: pointIndex,
          start: localPoints[pointIndex - 1],
          end: localPoints[pointIndex],
        });
      }
    }
    const wireEl: Record<string, unknown> = {
      ...commonElement(wire.id, "arrow", strokeColor, "transparent", nextIndex()),
      x: minX,
      y: minY,
      width,
      height,
      roundness: wire.elbowed ? null : { type: 2 },
      points: localPoints,
      elbowed: wire.elbowed,
      ...(wire.elbowed
        ? {
            fixedSegments: fixedSegments.length > 0 ? fixedSegments : null,
            startIsSpecial: null,
            endIsSpecial: null,
          }
        : {}),
      lastCommittedPoint: null,
      startBinding: { elementId: sourcePin.id, focus: 0, gap: 0 },
      endBinding: { elementId: targetPin.id, focus: 0, gap: 0 },
      startArrowhead: null,
      endArrowhead: "arrow",
    };
    elements.push(wireEl);
    for (const pinEl of [sourceEl, targetEl]) {
      const bound = (pinEl.boundElements as BoundElement[] | null) ?? [];
      bound.push({ type: "arrow", id: wire.id });
      pinEl.boundElements = bound;
    }
  }

  for (const comment of comments) {
    if (comment.kind !== "label") continue;
    elements.push({
      ...commonElement(
        comment.id,
        "text",
        commentStrokeColor(comment),
        commentBackgroundColor(comment),
        nextIndex(),
      ),
      x: comment.x,
      y: comment.y,
      width: comment.width,
      height: comment.height,
      text: comment.text,
      fontSize: 14,
      fontFamily: 1,
      textAlign: "left",
      verticalAlign: "top",
      containerId: null,
      originalText: comment.text,
      lineHeight: 1.3,
      autoResize: true,
      ...(comment.backgroundColor && !commentHasDefaultBackground(comment)
        ? { background: true }
        : {}),
    });
  }

  return {
    type: "excalidraw",
    version: 2,
    source: "https://excalidraw.com",
    elements,
    appState: { gridSize: null, viewBackgroundColor: "#ffffff" },
    files: {},
  };
}

export function importDiagnosticsFromSerializationCheck(graph: CanvasGraph): CanvasDiagnostic[] {
  const raw = serializeCanvasGraph(graph);
  return importExcalidrawGraph(raw, null).diagnostics;
}
