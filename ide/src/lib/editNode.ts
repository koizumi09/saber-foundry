import { summarizeContract } from "./agentNode";
import {
  escapesRoot,
  normalizeRelativePath,
  resolveRelative,
} from "./catalog";
import {
  defaultLanguageVersion,
  isLanguageIdentifier,
  isLanguageKeyword,
  isNodeLanguage,
  languageLabel,
  scriptExtension,
  validatePinTypeForLanguage,
  type NodeLanguage,
} from "./languages";
import {
  buildNodeMetadata,
  type CreateBaseNodeInput,
  type PinInput,
  type ValidationResult,
} from "./scaffold";
import { testsPathForCatalog } from "./testsFile";
import type { NodeDefinition, ProjectModel } from "./types";

export function relativeToDirectory(directory: string, path: string): string {
  if (!directory) return path;
  const prefix = directory.endsWith("/") ? directory : `${directory}/`;
  return path.startsWith(prefix) ? path.slice(prefix.length) : path;
}

export function nodeContractFromDefinition(
  definition: NodeDefinition,
): CreateBaseNodeInput {
  const language: NodeLanguage =
    definition.language && isNodeLanguage(definition.language)
      ? definition.language
      : "python";
  return {
    name: definition.name,
    language,
    scriptFile: definition.script
      ? relativeToDirectory(definition.directory, definition.script)
      : "",
    languageVersion:
      definition.languageVersion ?? defaultLanguageVersion(language),
    execIn: definition.exec.in,
    execOut: definition.exec.out,
    inputs: definition.inputs.map((pin) => ({ name: pin.name, type: pin.type })),
    outputs: definition.outputs.map((pin) => ({ name: pin.name, type: pin.type })),
    errorEnabled: definition.error !== null,
    errorName: definition.error?.name ?? "error",
    errorType: definition.error?.type ?? "string",
  };
}

export function editContractPath(definition: NodeDefinition): string {
  const path = definition.fragmentPath ?? definition.catalogPath;
  if (!path) {
    throw new Error(`Node '${definition.name}' has no catalog or fragment file.`);
  }
  return path;
}

export function validateEditNodeInput(
  project: ProjectModel,
  definition: NodeDefinition,
  input: CreateBaseNodeInput,
): ValidationResult {
  const errors: string[] = [];
  if (definition.kind !== "script") {
    errors.push("Only script nodes can be edited in the node contract dialog.");
  }
  if (input.name.trim() !== definition.name) {
    errors.push("Node name cannot be changed here.");
  }

  const language: NodeLanguage = isNodeLanguage(input.language ?? "")
    ? (input.language as NodeLanguage)
    : "python";
  if (!isNodeLanguage(input.language ?? "")) {
    errors.push("Language must be 'python' or 'rust'.");
  }
  const label = languageLabel(language);
  if (!input.languageVersion.trim()) {
    errors.push("Language version is required.");
  }

  for (const [fieldLabel, value] of [
    ["Exec input count", input.execIn],
    ["Exec output count", input.execOut],
  ] as const) {
    if (!Number.isInteger(value) || (value !== 0 && value !== 1)) {
      errors.push(`${fieldLabel} must be 0 or 1.`);
    }
  }

  const scriptFile = input.scriptFile.trim();
  const extension = scriptExtension(language);
  if (!scriptFile) {
    errors.push("Script file name is required.");
  } else if (
    scriptFile.includes("/") ||
    scriptFile.includes("\\") ||
    scriptFile === "." ||
    scriptFile === ".."
  ) {
    errors.push("Script file must be a plain file name in the node directory.");
  } else if (!scriptFile.endsWith(extension)) {
    errors.push(`Script file must end with '${extension}'.`);
  } else {
    const scriptPath = normalizeRelativePath(
      resolveRelative(definition.directory, scriptFile),
    );
    if (escapesRoot(scriptPath)) {
      errors.push("Script file must stay inside the project root.");
    } else if (
      !project.entries.some(
        (entry) => entry.kind === "file" && entry.relativePath === scriptPath,
      )
    ) {
      errors.push(`Script file '${scriptPath}' does not exist in the project.`);
    }
  }

  const inputNames = new Set<string>();
  input.inputs.forEach((pin, index) => {
    const pinName = pin.name.trim();
    const pinType = pin.type.trim();
    const prefix = `Input ${index + 1}`;
    if (!pinName) {
      errors.push(`${prefix} name is required.`);
    } else if (!isLanguageIdentifier(pinName)) {
      errors.push(`${prefix} name '${pinName}' must be a valid ${label} identifier.`);
    } else if (isLanguageKeyword(language, pinName)) {
      errors.push(`${prefix} name '${pinName}' is a ${label} keyword.`);
    } else if (inputNames.has(pinName)) {
      errors.push(`${prefix} name '${pinName}' is duplicated.`);
    } else {
      inputNames.add(pinName);
    }
    if (!pinType) {
      errors.push(`${prefix} type is required.`);
    } else {
      const typeError = validatePinTypeForLanguage(language, pinType);
      if (typeError) errors.push(`${prefix} type: ${typeError}`);
    }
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
    if (!pinType) {
      errors.push(`${prefix} type is required.`);
    } else {
      const typeError = validatePinTypeForLanguage(language, pinType);
      if (typeError) errors.push(`${prefix} type: ${typeError}`);
    }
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

function preserveDefaults(
  pins: PinInput[],
  existingRaw: unknown,
): Array<Record<string, unknown>> {
  const existing = Array.isArray(existingRaw) ? existingRaw : [];
  return pins.map((pin) => {
    const entry: Record<string, unknown> = {
      name: pin.name.trim(),
      type: pin.type.trim(),
    };
    for (const candidate of existing) {
      if (
        candidate &&
        typeof candidate === "object" &&
        !Array.isArray(candidate) &&
        (candidate as Record<string, unknown>).name === entry.name &&
        "default" in (candidate as Record<string, unknown>)
      ) {
        entry.default = (candidate as Record<string, unknown>).default;
        break;
      }
    }
    return entry;
  });
}

function parseExistingEntry(existingText: string, nodeName: string): Record<string, unknown> {
  let parsed: unknown;
  try {
    parsed = JSON.parse(existingText);
  } catch (error) {
    throw new Error(
      `Existing catalog is not valid JSON: ${error instanceof Error ? error.message : String(error)}`,
    );
  }
  if (!parsed || typeof parsed !== "object" || Array.isArray(parsed)) {
    throw new Error("Existing catalog must be a JSON object.");
  }
  const nodes = (parsed as Record<string, unknown>).nodes;
  if (!nodes || typeof nodes !== "object" || Array.isArray(nodes)) {
    throw new Error("Existing catalog.nodes must be an object.");
  }
  const entry = (nodes as Record<string, unknown>)[nodeName];
  if (!entry || typeof entry !== "object" || Array.isArray(entry)) {
    throw new Error(`Node '${nodeName}' was not found in the catalog.`);
  }
  return entry as Record<string, unknown>;
}

export function buildEditedNodeMetadata(
  input: CreateBaseNodeInput,
  existingEntry: Record<string, unknown>,
): Record<string, unknown> {
  const metadata = buildNodeMetadata(input);
  const language: NodeLanguage = isNodeLanguage(input.language ?? "")
    ? (input.language as NodeLanguage)
    : "python";
  return {
    ...metadata,
    language,
    exec: { in: input.execIn, out: input.execOut },
    inputs: preserveDefaults(input.inputs, existingEntry.inputs),
    outputs: preserveDefaults(input.outputs, existingEntry.outputs),
  };
}

export function updateCatalogNodeJson(
  existingText: string,
  nodeName: string,
  metadata: Record<string, unknown>,
): string {
  const parsed = JSON.parse(existingText) as Record<string, unknown>;
  const nodes = parsed.nodes as Record<string, unknown>;
  if (!Object.prototype.hasOwnProperty.call(nodes, nodeName)) {
    throw new Error(`Node '${nodeName}' was not found in the catalog.`);
  }
  const updated = {
    ...parsed,
    nodes: { ...nodes, [nodeName]: metadata },
  };
  return `${JSON.stringify(updated, null, 2)}\n`;
}

export function prepareEditedNode(
  input: CreateBaseNodeInput,
  nodeName: string,
  existingText: string,
): { content: string; metadata: Record<string, unknown> } {
  const existingEntry = parseExistingEntry(existingText, nodeName);
  const metadata = buildEditedNodeMetadata(input, existingEntry);
  return {
    content: updateCatalogNodeJson(existingText, nodeName, metadata),
    metadata,
  };
}

export interface EditAgentInput {
  contract: CreateBaseNodeInput;
  prompt: string;
  autonomous: boolean;
}

export function validateEditAgentInput(
  project: ProjectModel,
  definition: NodeDefinition,
  input: EditAgentInput,
): ValidationResult {
  const contract = validateEditNodeInput(project, definition, input.contract);
  const errors = [...contract.errors];
  if (!input.prompt.trim()) errors.push("Prompt is required.");
  return { valid: errors.length === 0, errors };
}

export function editAgentSessionTitle(nodeName: string): string {
  return `Saber · edit node ${nodeName}`;
}

export function editAgentEditablePaths(
  definition: NodeDefinition,
  scriptPath: string,
  testsPath: string,
): string[] {
  return [editContractPath(definition), scriptPath, testsPath];
}

function languageConstraints(language: NodeLanguage): string[] {
  if (language !== "rust") {
    return [
      "- Pin names used as function parameters must be valid Python identifiers; pin types are contract strings.",
    ];
  }
  return [
    "- Rust scripts provide a top-level function named after the node; use synchronous functions and panic! for failures.",
    "- Map catalog types to Rust as: int -> i64, float -> f64, string -> String, bytes -> Vec<u8>, any -> SaberValue, list<T> -> Vec<T>, map<string, T> -> HashMap<String, T>.",
    "- Return the single output directly, multiple outputs as a tuple `(T1, T2, ...)`, and zero outputs as `()`.",
    "- `any` values are JSON-compatible SaberValue variants (Null, Bool, Int, Float, String, List, Map).",
  ];
}

function testFormatLines(nodeName: string, language: NodeLanguage): string[] {
  const exceptionLine =
    language === "rust"
      ? "- Panic case: {\"name\": \"...\", \"inputs\": {\"x\": 0}, \"raises\": {\"type\": \"panic\", \"messageContains\": \"...\"}} (wrong input types raise TypeError)"
      : "- Exception case: {\"name\": \"...\", \"inputs\": {\"x\": 0}, \"raises\": {\"type\": \"ValueError\", \"messageContains\": \"...\"}}";
  return [
    "Test format reminder (JSON array under nodes[nodeName]):",
    "- Success case: {\"name\": \"...\", \"inputs\": {\"x\": 1}, \"outputs\": {\"result\": 2}}",
    exceptionLine,
    "- Error-pin case (only if the node declares an error pin): {\"name\": \"...\", \"inputs\": {\"x\": 0}, \"error\": {\"messageContains\": \"...\"}}",
    "Every declared input pin must be present in inputs, and success cases must include every normal output pin.",
    `Update cases under nodes["${nodeName}"] in the tests file; preserve all other node entries.`,
  ];
}

export interface EditPromptContext {
  projectRoot: string;
  definition: NodeDefinition;
  contract: CreateBaseNodeInput;
  scriptPath: string;
  testsPath: string;
  prompt: string;
  autonomous: boolean;
}

export function composeEditNodePrompt(context: EditPromptContext): string {
  const { definition, contract } = context;
  const language: NodeLanguage = isNodeLanguage(contract.language ?? "")
    ? (contract.language as NodeLanguage)
    : "python";
  const contractPath = editContractPath(definition);
  const isFragment = Boolean(definition.fragmentPath);
  return [
    "You are editing an existing Saber Foundry node inside an existing project.",
    "",
    `Project root: ${context.projectRoot}`,
    `Node directory: ${definition.directory || "(project root)"}`,
    `Node name: ${definition.name}`,
    `Node language: ${languageLabel(language)} ${contract.languageVersion.trim()}`,
    "",
    "The IDE has persisted the current node contract before starting this session.",
    `Contract file: ${contractPath}${isFragment ? " (single-node fragment)" : " (shared catalog)"}`,
    `Script file: ${context.scriptPath}`,
    `Tests file: ${context.testsPath}`,
    "",
    "Contract:",
    summarizeContract(contract)
      .split("\n")
      .map((line) => `  ${line}`)
      .join("\n"),
    "",
    "Files you are allowed to edit:",
    `- ${contractPath} — ${isFragment
      ? "the node's single-node fragment; keep the filename and node key unchanged"
      : `the shared catalog; ONLY modify nodes["${definition.name}"] and leave every other node entry untouched`}`,
    `- ${context.scriptPath} — the node implementation`,
    `- ${context.testsPath} — JSON test catalog; update cases under nodes["${definition.name}"]`,
    "",
    "Hard constraints:",
    "- Only edit the three files listed above.",
    "- Do not edit graph files, other nodes, or any other project files.",
    `- Keep the node name '${definition.name}' and the contract pin names, pin order, and types consistent with the function signature in ${context.scriptPath}.`,
    "- If the contract changes, update the script signature to match and keep the tests valid for the new contract.",
    `- The script must define a function named ${definition.name}.`,
    "- Shell access is disabled; do not attempt to run commands.",
    ...languageConstraints(language),
    "",
    ...testFormatLines(definition.name, language),
    "",
    "Task:",
    context.prompt.trim(),
    "",
    "Mode:",
    context.autonomous
      ? "Make the requested changes completely autonomously in one pass. Do not ask the user questions; make reasonable assumptions and finish the implementation and tests."
      : "Work with the user interactively. If the requirements are ambiguous, ask clarifying questions in this session before making major assumptions.",
  ].join("\n");
}

export function editTestsPath(definition: NodeDefinition): string {
  if (!definition.catalogPath) {
    throw new Error(`Node '${definition.name}' has no catalog file.`);
  }
  return testsPathForCatalog(definition.catalogPath);
}
