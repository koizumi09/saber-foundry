import type { ProjectModel } from "./types";
import { escapesRoot, normalizeRelativePath, resolveRelative } from "./catalog";

export interface PinInput {
  name: string;
  type: string;
}

export interface CreateBaseNodeInput {
  name: string;
  scriptFile: string;
  languageVersion: string;
  execIn: number;
  execOut: number;
  inputs: PinInput[];
  outputs: PinInput[];
  errorEnabled: boolean;
  errorName: string;
  errorType: string;
}

export interface ValidationResult {
  valid: boolean;
  errors: string[];
}

export interface PreparedScaffold {
  nodeName: string;
  directory: string;
  scriptPath: string;
  catalogPath: string;
  scriptContent: string;
  catalogContent: string;
  metadata: Record<string, unknown>;
}

export class ScaffoldError extends Error {
  constructor(message: string) {
    super(message);
    this.name = "ScaffoldError";
  }
}

const PYTHON_KEYWORDS = new Set([
  "False",
  "None",
  "True",
  "and",
  "as",
  "assert",
  "async",
  "await",
  "break",
  "class",
  "continue",
  "def",
  "del",
  "elif",
  "else",
  "except",
  "finally",
  "for",
  "from",
  "global",
  "if",
  "import",
  "in",
  "is",
  "lambda",
  "nonlocal",
  "not",
  "or",
  "pass",
  "raise",
  "return",
  "try",
  "while",
  "with",
  "yield",
]);

const RESERVED_NAMES = new Set(["start", "branch", "return", "literal"]);

export function isPythonIdentifier(value: string): boolean {
  return /^[A-Za-z_][A-Za-z0-9_]*$/.test(value);
}

export function defaultScriptFileName(nodeName: string): string {
  const trimmed = nodeName.trim();
  return trimmed ? `${trimmed}.py` : "";
}

export function catalogPathForDirectory(directory: string): string {
  return directory ? `${directory}/.saber` : ".saber";
}

function normalizedPins(pins: PinInput[]): PinInput[] {
  return pins.map((pin) => ({ name: pin.name.trim(), type: pin.type.trim() }));
}

function pythonTypeAnnotation(typeName: string): string | null {
  switch (typeName.trim().toLowerCase()) {
    case "int":
    case "int64":
      return "int";
    case "float":
    case "float64":
    case "double":
      return "float";
    case "bool":
    case "boolean":
      return "bool";
    case "string":
    case "str":
      return "str";
    case "bytes":
      return "bytes";
    case "none":
      return "None";
    case "any":
      return "object";
    default:
      return null;
  }
}

export function generateScriptStub(input: CreateBaseNodeInput): string {
  const name = input.name.trim();
  const inputs = normalizedPins(input.inputs);
  const outputs = normalizedPins(input.outputs);
  const params = inputs
    .map((pin) => {
      const annotation = pythonTypeAnnotation(pin.type);
      return annotation ? `${pin.name}: ${annotation}` : pin.name;
    })
    .join(", ");

  let returnAnnotation = "";
  if (outputs.length === 0) {
    returnAnnotation = " -> None";
  } else if (outputs.length === 1) {
    const annotation = pythonTypeAnnotation(outputs[0].type);
    if (annotation) returnAnnotation = ` -> ${annotation}`;
  } else {
    const annotations = outputs.map((pin) => pythonTypeAnnotation(pin.type));
    if (annotations.every((annotation): annotation is string => annotation !== null)) {
      returnAnnotation = ` -> tuple[${annotations.join(", ")}]`;
    }
  }

  return [
    `def ${name}(${params})${returnAnnotation}:`,
    `    """TODO: implement the ${name} node."""`,
    `    raise NotImplementedError("${name} is not implemented yet")`,
    "",
  ].join("\n");
}

export function buildNodeMetadata(input: CreateBaseNodeInput): Record<string, unknown> {
  const inputs = normalizedPins(input.inputs);
  const outputs = normalizedPins(input.outputs);
  const metadata: Record<string, unknown> = {
    kind: "script",
    language: "python",
    languageVersion: input.languageVersion.trim(),
    script: input.scriptFile.trim(),
    exec: { in: input.execIn, out: input.execOut },
    inputs: inputs.map((pin) => ({ name: pin.name, type: pin.type })),
    outputs: outputs.map((pin) => ({ name: pin.name, type: pin.type })),
  };
  if (input.errorEnabled) {
    metadata.error = {
      name: input.errorName.trim(),
      type: input.errorType.trim(),
    };
  }
  return metadata;
}

export function updateCatalogJson(
  existingText: string | null,
  nodeName: string,
  metadata: Record<string, unknown>,
): string {
  if (existingText === null) {
    return JSON.stringify({ nodes: { [nodeName]: metadata } }, null, 2) + "\n";
  }
  let parsed: unknown;
  try {
    parsed = JSON.parse(existingText);
  } catch (error) {
    throw new ScaffoldError(
      `Existing .saber is not valid JSON: ${error instanceof Error ? error.message : String(error)}`,
    );
  }
  if (!parsed || typeof parsed !== "object" || Array.isArray(parsed)) {
    throw new ScaffoldError("Existing catalog must be a JSON object.");
  }
  const catalog = parsed as Record<string, unknown>;
  if (!catalog.nodes || typeof catalog.nodes !== "object" || Array.isArray(catalog.nodes)) {
    throw new ScaffoldError("Existing catalog.nodes must be an object.");
  }
  const nodes = catalog.nodes as Record<string, unknown>;
  if (Object.prototype.hasOwnProperty.call(nodes, nodeName)) {
    throw new ScaffoldError(`Node '${nodeName}' already exists in the catalog.`);
  }
  const updated = { ...catalog, nodes: { ...nodes, [nodeName]: metadata } };
  return JSON.stringify(updated, null, 2) + "\n";
}

export function validateBaseNodeInput(
  project: ProjectModel,
  directory: string,
  input: CreateBaseNodeInput,
): ValidationResult {
  const errors: string[] = [];
  if (
    directory !== "" &&
    !project.entries.some((entry) => entry.kind === "dir" && entry.relativePath === directory)
  ) {
    errors.push("The selected directory no longer exists in the project. Reload the project.");
  }

  const name = input.name.trim();
  if (!name) {
    errors.push("Node name is required.");
  } else if (!isPythonIdentifier(name)) {
    errors.push("Node name must be a valid Python identifier.");
  } else if (PYTHON_KEYWORDS.has(name)) {
    errors.push(`Node name '${name}' is a Python keyword.`);
  } else if (RESERVED_NAMES.has(name)) {
    errors.push(`Node name '${name}' is reserved for a built-in node.`);
  } else if (project.nodes.some((node) => node.name === name)) {
    errors.push(`A node named '${name}' already exists in the project.`);
  }

  const scriptFile = input.scriptFile.trim();
  if (!scriptFile) {
    errors.push("Script file name is required.");
  } else if (scriptFile.includes("/") || scriptFile.includes("\\") || scriptFile === "." || scriptFile === "..") {
    errors.push("Script file must be a plain file name in the selected directory.");
  } else if (!scriptFile.endsWith(".py")) {
    errors.push("Script file must end with '.py'.");
  } else {
    const scriptPath = normalizeRelativePath(resolveRelative(directory, scriptFile));
    if (escapesRoot(scriptPath)) {
      errors.push("Script file must stay inside the project root.");
    } else if (
      project.entries.some(
        (entry) => entry.relativePath === scriptPath && entry.kind === "file",
      )
    ) {
      errors.push(`Script file '${scriptPath}' already exists.`);
    }
  }

  if (!input.languageVersion.trim()) {
    errors.push("Language version is required.");
  }

  for (const [label, value] of [
    ["Exec input count", input.execIn],
    ["Exec output count", input.execOut],
  ] as const) {
    if (!Number.isInteger(value) || (value !== 0 && value !== 1)) {
      errors.push(`${label} must be 0 or 1.`);
    }
  }

  const inputNames = new Set<string>();
  input.inputs.forEach((pin, index) => {
    const pinName = pin.name.trim();
    const pinType = pin.type.trim();
    const prefix = `Input ${index + 1}`;
    if (!pinName) {
      errors.push(`${prefix} name is required.`);
    } else if (!isPythonIdentifier(pinName)) {
      errors.push(`${prefix} name '${pinName}' must be a valid Python identifier.`);
    } else if (PYTHON_KEYWORDS.has(pinName)) {
      errors.push(`${prefix} name '${pinName}' is a Python keyword.`);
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

  if (input.errorEnabled) {
    const errorName = input.errorName.trim();
    const errorType = input.errorType.trim();
    if (!errorName) errors.push("Error pin name is required.");
    if (!errorType) errors.push("Error pin type is required.");
    if (errorName && outputNames.has(errorName)) {
      errors.push(`Error pin name '${errorName}' conflicts with an output pin name.`);
    }
    if (input.execIn + input.execOut === 0) {
      errors.push("Error pins require at least one normal exec pin.");
    }
  }

  return { valid: errors.length === 0, errors };
}

export function prepareScaffold(
  project: ProjectModel,
  directory: string,
  input: CreateBaseNodeInput,
  existingCatalogText: string | null,
): PreparedScaffold {
  const validation = validateBaseNodeInput(project, directory, input);
  if (!validation.valid) {
    throw new ScaffoldError(validation.errors.join("\n"));
  }
  const nodeName = input.name.trim();
  const scriptPath = resolveRelative(directory, input.scriptFile.trim());
  const catalogPath = catalogPathForDirectory(directory);
  const normalizedInput: CreateBaseNodeInput = {
    ...input,
    name: nodeName,
    scriptFile: input.scriptFile.trim(),
    languageVersion: input.languageVersion.trim(),
    inputs: normalizedPins(input.inputs),
    outputs: normalizedPins(input.outputs),
    errorName: input.errorName.trim(),
    errorType: input.errorType.trim(),
  };
  const scriptContent = generateScriptStub(normalizedInput);
  const metadata = buildNodeMetadata(normalizedInput);
  const catalogContent = updateCatalogJson(existingCatalogText, nodeName, metadata);
  return {
    nodeName,
    directory,
    scriptPath,
    catalogPath,
    scriptContent,
    catalogContent,
    metadata,
  };
}

export interface CreatedBaseNode {
  nodeName: string;
  directory: string;
  scriptPath: string;
  catalogPath: string;
}
