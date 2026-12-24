import { basename, escapesRoot, parentDirectory } from "./catalog";
import {
  catalogPathForDirectory,
  updateCatalogJson,
  type PinInput,
  type ValidationResult,
} from "./scaffold";
import type { CanvasGraph } from "./canvas/types";
import type { ProjectModel } from "./types";

export type GraphNodeMode = "pure" | "control";

export interface CreateGraphNodeInput {
  name: string;
  mode: GraphNodeMode;
  inputs: PinInput[];
  outputs: PinInput[];
  errorEnabled: boolean;
  errorName: string;
  errorType: string;
}

export interface GraphNodeInterface {
  inputs: PinInput[];
  outputs: PinInput[];
  hasStart: boolean;
  hasReturn: boolean;
  warnings: string[];
}

export interface CreatedGraphNode {
  nodeName: string;
  directory: string;
  graphPath: string;
  catalogPath: string;
}

export interface PreparedGraphNode extends CreatedGraphNode {
  metadata: Record<string, unknown>;
  catalogContent: string;
}

const RESERVED_NODE_NAMES = new Set(["start", "branch", "return", "literal", "fork", "join"]);

function normalizePins(pins: PinInput[]): PinInput[] {
  return pins.map((pin) => ({ name: pin.name.trim(), type: pin.type.trim() }));
}

export function extractGraphNodeInterface(graph: CanvasGraph): GraphNodeInterface {
  const warnings: string[] = [];
  const starts = graph.nodes.filter((node) => node.title === "start");
  const returns = graph.nodes.filter((node) => node.title === "return");
  if (starts.length === 0) warnings.push("No start node found; inputs default to empty.");
  if (starts.length > 1) warnings.push("Multiple start nodes found; using the first.");
  if (returns.length === 0) warnings.push("No return node found; outputs default to empty.");
  if (returns.length > 1) warnings.push("Multiple return nodes found; using the first.");

  const start = starts[0];
  const ret = returns[0];
  const inputs = start
    ? start.pins
        .filter((pin) => pin.kind === "data" && pin.side === "output")
        .sort((a, b) => a.ordinal - b.ordinal)
        .map((pin) => ({ name: (pin.label ?? "").trim(), type: (pin.type ?? "").trim() }))
    : [];
  const outputs = ret
    ? ret.pins
        .filter((pin) => pin.kind === "data" && pin.side === "input")
        .sort((a, b) => a.ordinal - b.ordinal)
        .map((pin) => ({ name: (pin.label ?? "").trim(), type: (pin.type ?? "").trim() }))
    : [];

  return {
    inputs,
    outputs,
    hasStart: starts.length > 0,
    hasReturn: returns.length > 0,
    warnings,
  };
}

export function graphNodeCatalogDirectory(graphPath: string): string {
  return parentDirectory(graphPath);
}

export function validateGraphNodeInput(
  project: ProjectModel,
  graphPath: string,
  input: CreateGraphNodeInput,
): ValidationResult {
  const errors: string[] = [];
  const graphEntry = project.entries.find(
    (entry) => entry.kind === "file" && entry.relativePath === graphPath,
  );
  if (!graphEntry) {
    errors.push(`Graph file '${graphPath}' is not in the project.`);
  } else if (!graphPath.endsWith(".excalidraw")) {
    errors.push("Only '.excalidraw' files can be used as graph nodes.");
  }

  const name = input.name.trim();
  if (!name) {
    errors.push("Node name is required.");
  } else if (RESERVED_NODE_NAMES.has(name)) {
    errors.push(`Node name '${name}' is reserved for a built-in node.`);
  } else if (project.nodes.some((node) => node.name === name)) {
    errors.push(`A node named '${name}' already exists in the project.`);
  }

  const inputNames = new Set<string>();
  input.inputs.forEach((pin, index) => {
    const pinName = pin.name.trim();
    const pinType = pin.type.trim();
    const prefix = `Input ${index + 1}`;
    if (!pinName) {
      errors.push(`${prefix} name is required.`);
    } else if (inputNames.has(pinName)) {
      errors.push(`${prefix} name '${pinName}' is duplicated.`);
    } else {
      inputNames.add(pinName);
    }
    if (!pinType) errors.push(`${prefix} type is required.`);
  });

  const outputNames = new Set<string>();
  input.outputs.forEach((pin, index) => {
    const pinName = pin.name.trim();
    const pinType = pin.type.trim();
    const prefix = `Output ${index + 1}`;
    if (!pinName) {
      errors.push(`${prefix} name is required.`);
    } else if (outputNames.has(pinName)) {
      errors.push(`${prefix} name '${pinName}' is duplicated.`);
    } else {
      outputNames.add(pinName);
    }
    if (!pinType) errors.push(`${prefix} type is required.`);
  });

  if (input.mode !== "pure" && input.mode !== "control") {
    errors.push("Mode must be pure (0/0) or control (1/1).");
  }
  if (input.mode === "pure" && input.outputs.length === 0) {
    errors.push("Pure graph nodes require at least one output.");
  }
  if (input.errorEnabled) {
    if (input.mode !== "control") {
      errors.push("Error pins are only available for control graph nodes.");
    } else {
      const errorName = input.errorName.trim();
      const errorType = input.errorType.trim();
      if (!errorName) errors.push("Error pin name is required.");
      if (!errorType) errors.push("Error pin type is required.");
      if (errorName && outputNames.has(errorName)) {
        errors.push(`Error pin name '${errorName}' conflicts with an output pin name.`);
      }
    }
  }

  return { valid: errors.length === 0, errors };
}

export function prepareGraphNode(
  project: ProjectModel,
  graphPath: string,
  input: CreateGraphNodeInput,
  existingCatalogText: string | null,
): PreparedGraphNode {
  const validation = validateGraphNodeInput(project, graphPath, input);
  if (!validation.valid) {
    throw new Error(validation.errors.join("\n"));
  }
  const nodeName = input.name.trim();
  const directory = graphNodeCatalogDirectory(graphPath);
  const catalogPath = catalogPathForDirectory(directory);
  const relativeGraph = basename(graphPath);
  if (!relativeGraph || escapesRoot(relativeGraph)) {
    throw new Error("Graph path must stay inside the project root.");
  }
  const metadata: Record<string, unknown> = {
    kind: "graph",
    graph: relativeGraph,
    exec: input.mode === "pure" ? { in: 0, out: 0 } : { in: 1, out: 1 },
    inputs: normalizePins(input.inputs),
    outputs: normalizePins(input.outputs),
  };
  if (input.errorEnabled && input.mode === "control") {
    metadata.error = {
      name: input.errorName.trim(),
      type: input.errorType.trim(),
    };
  }
  const catalogContent = updateCatalogJson(existingCatalogText, nodeName, metadata);
  return {
    nodeName,
    directory,
    graphPath,
    catalogPath,
    metadata,
    catalogContent,
  };
}
