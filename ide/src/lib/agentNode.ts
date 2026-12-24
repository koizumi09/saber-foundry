import { languageLabel, languageOrDefault, type NodeLanguage } from "./languages";
import {
  ScaffoldError,
  prepareScaffold,
  prepareSimpleScaffold,
  simpleContractInput,
  validateBaseNodeInput,
  validateSimpleNodeInput,
  type CreateBaseNodeInput,
  type PreparedScaffold,
  type ValidationResult,
} from "./scaffold";
import type { ProjectModel } from "./types";

export type AgentNodeMode = "simple" | "expanded";

export interface SimpleAgentNodeInput {
  mode: "simple";
  name: string;
  language: NodeLanguage;
  languageVersion: string;
  prompt: string;
  autonomous: boolean;
}

export interface ExpandedAgentNodeInput {
  mode: "expanded";
  contract: CreateBaseNodeInput;
  prompt: string;
  autonomous: boolean;
}

export type AgentNodeInput = SimpleAgentNodeInput | ExpandedAgentNodeInput;

export interface AgentPromptContext {
  projectRoot: string;
  directory: string;
  input: AgentNodeInput;
  prepared: PreparedScaffold;
}

function contractFor(input: AgentNodeInput): CreateBaseNodeInput {
  return input.mode === "simple"
    ? simpleContractInput({
        name: input.name,
        language: input.language,
        languageVersion: input.languageVersion,
      })
    : input.contract;
}

function formatPins(pins: Array<{ name: string; type: string }>): string {
  if (pins.length === 0) return "(none)";
  return pins.map((pin) => `${pin.name.trim()}: ${pin.type.trim()}`).join(", ");
}

export function summarizeContract(contract: CreateBaseNodeInput): string {
  const language = languageOrDefault(contract.language);
  const version = contract.languageVersion.trim();
  const lines = [
    `Function: ${contract.name.trim()}()`,
    `Language: ${languageLabel(language)}${version ? ` ${version}` : ""}`,
    `Exec pins: ${contract.execIn} input(s), ${contract.execOut} output(s)`,
    `Inputs: ${formatPins(contract.inputs)}`,
    `Outputs: ${formatPins(contract.outputs)}`,
  ];
  if (contract.errorEnabled) {
    lines.push(`Error output: ${contract.errorName.trim()}: ${contract.errorType.trim()}`);
  } else {
    lines.push("Error output: (none)");
  }
  return lines.join("\n");
}

export function validateAgentNodeInput(
  project: ProjectModel,
  directory: string,
  input: AgentNodeInput,
): ValidationResult {
  const contractValidation =
    input.mode === "simple"
      ? validateSimpleNodeInput(project, directory, {
          name: input.name,
          language: input.language,
          languageVersion: input.languageVersion,
        })
      : validateBaseNodeInput(project, directory, input.contract);
  const errors = [...contractValidation.errors];
  if (!input.prompt.trim()) {
    errors.push("Prompt is required.");
  }
  return { valid: errors.length === 0, errors };
}

export function prepareAgentNode(
  project: ProjectModel,
  directory: string,
  input: AgentNodeInput,
  existingCatalogText: string | null,
  existingTestsText: string | null,
): PreparedScaffold {
  const validation = validateAgentNodeInput(project, directory, input);
  if (!validation.valid) {
    throw new ScaffoldError(validation.errors.join("\n"));
  }
  if (input.mode === "simple") {
    return prepareSimpleScaffold(
      project,
      directory,
      {
        name: input.name.trim(),
        language: input.language,
        languageVersion: input.languageVersion.trim(),
      },
      existingTestsText,
    );
  }
  return prepareScaffold(
    project,
    directory,
    input.contract,
    existingCatalogText,
    existingTestsText,
  );
}

export function agentSessionTitle(nodeName: string): string {
  return `Saber · create node ${nodeName.trim()}`;
}

export function agentEditablePaths(prepared: PreparedScaffold): string[] {
  return prepared.fragmentPath
    ? [prepared.fragmentPath, prepared.scriptPath, prepared.testsPath]
    : [prepared.scriptPath, prepared.testsPath];
}

function languageConstraints(language: NodeLanguage): string[] {
  if (language !== "rust") {
    return [];
  }
  return [
    "- Rust scripts provide a top-level function named after the node; use synchronous functions and panic! for failures.",
    "- Map catalog types to Rust as: int -> i64, float -> f64, string -> String, bytes -> Vec<u8>, any -> SaberValue, list<T> -> Vec<T>, map<string, T> -> HashMap<String, T>.",
    "- Return the single output directly, multiple outputs as a tuple `(T1, T2, ...)`, and zero outputs as `()`.",
    "- `any` values are JSON-compatible SaberValue variants (Null, Bool, Int, Float, String, List, Map).",
  ];
}

function testFormatLines(input: AgentNodeInput, language: NodeLanguage): string[] {
  const contract = contractFor(input);
  const nodeName = contract.name.trim();
  const exceptionLine =
    language === "rust"
      ? "- Panic case: {\"name\": \"...\", \"inputs\": {\"x\": 0}, \"raises\": {\"type\": \"panic\", \"messageContains\": \"...\"}} (wrong input types raise TypeError)"
      : "- Exception case: {\"name\": \"...\", \"inputs\": {\"x\": 0}, \"raises\": {\"type\": \"ValueError\", \"messageContains\": \"...\"}}";
  return [
    "Test format reminder (JSON array under nodes[nodeName]):",
    "- Success case: {\"name\": \"...\", \"inputs\": {\"x\": 1}, \"outputs\": {\"result\": 2}}",
    exceptionLine,
    `- Error-pin case (only if the node declares an error pin): {"name": "...", "inputs": {"x": 0}, "error": {"messageContains": "..."}}`,
    "Every declared input pin must be present in inputs, and success cases must include every normal output pin.",
    `Add cases under nodes["${nodeName}"] in the tests file; preserve all existing node entries.`,
  ];
}

function modeInstruction(autonomous: boolean): string {
  return autonomous
    ? "Build this node completely autonomously in one pass. Do not ask the user questions; make reasonable assumptions and finish the implementation and tests."
    : "Work with the user interactively. If the requirements are ambiguous, ask clarifying questions in this session before making major assumptions.";
}

function composeSimplePrompt(context: AgentPromptContext): string {
  const input = context.input;
  if (input.mode !== "simple") throw new Error("simple mode required");
  const prepared = context.prepared;
  if (!prepared.fragmentPath) throw new Error("simple mode scaffold has no fragment");
  const label = languageLabel(input.language);
  const directoryLabel = context.directory || "(project root)";
  return [
    "You are creating a Saber Foundry node inside an existing project.",
    "",
    `Project root: ${context.projectRoot}`,
    `Node directory: ${directoryLabel}`,
    `Node name: ${prepared.nodeName} (fixed — do not rename it)`,
    `Language: ${label} ${input.languageVersion.trim()}`,
    "",
    "The IDE has scaffolded three files for you:",
    `- ${prepared.fragmentPath} — single-node catalog fragment that defines this node's contract`,
    `- ${prepared.scriptPath} — script stub for the node function`,
    `- ${prepared.testsPath} — JSON test catalog`,
    `The existing catalog ${prepared.catalogPath} is protected and will receive your node when the fragment is consumed on first compilation. Do NOT edit ${prepared.catalogPath}.`,
    "",
    "Files you are allowed to edit:",
    `- ${prepared.fragmentPath} — populate the node contract`,
    `- ${prepared.scriptPath} — implement the node function`,
    `- ${prepared.testsPath} — add test cases under nodes["${prepared.nodeName}"]`,
    "",
    "Hard constraints:",
    "- Only edit the three files listed above.",
    `- Do not edit ${prepared.catalogPath}, graph files, or other nodes.`,
    `- Keep the fragment file a single-node catalog object: {"nodes": {"${prepared.nodeName}": { ... }}}. Its filename and node key must remain ${prepared.nodeName}.saber and ${prepared.nodeName}.`,
    `- Keep language "${input.language}" and script value "${prepared.metadata.script}" in the node contract; define exec pins, inputs, outputs, and the optional error pin in the fragment.`,
    `- The script must define a function named ${prepared.nodeName} matching the final contract pin order and types.`,
    "- Shell access is disabled; do not attempt to run commands.",
    ...languageConstraints(input.language),
    "",
    "Node contract fields (.saber node entry):",
    "- kind: \"script\" (optional, default)",
    `- language: "${input.language}"`,
    "- languageVersion: string",
    `- script: "${String(prepared.metadata.script ?? "")}" (file name relative to the node directory)`,
    "- exec: {\"in\": 0 or 1, \"out\": 0 or 1}",
    "- inputs: [{\"name\": \"x\", \"type\": \"int\"}, ...]",
    "- outputs: [{\"name\": \"result\", \"type\": \"int\"}, ...]",
    "- error: {\"name\": \"error\", \"type\": \"string\"} (optional; requires at least one normal exec pin)",
    input.language === "rust"
      ? "- Rust pin types must use: bool, int, float, string, bytes, any, list<T>, map<string, T>."
      : "- Pin names used as function parameters must be valid Python identifiers; pin types are documentation/contract strings.",
    "",
    ...testFormatLines(input, input.language),
    "",
    "Task:",
    input.prompt.trim(),
    "",
    "Mode:",
    modeInstruction(input.autonomous),
  ].join("\n");
}

function composeExpandedPrompt(context: AgentPromptContext): string {
  const input = context.input;
  if (input.mode !== "expanded") throw new Error("expanded mode required");
  const contract = input.contract;
  const prepared = context.prepared;
  const language = languageOrDefault(contract.language);
  const label = languageLabel(language);
  const directoryLabel = context.directory || "(project root)";
  return [
    "You are implementing a Saber Foundry node inside an existing project.",
    "",
    `Project root: ${context.projectRoot}`,
    `Node directory: ${directoryLabel}`,
    `Node name: ${contract.name.trim()}`,
    "",
    "The IDE has already defined this node contract and written it to the catalog.",
    `Catalog file: ${prepared.catalogPath} (managed by the IDE — do NOT edit it)`,
    "Contract:",
    summarizeContract(contract)
      .split("\n")
      .map((line) => `  ${line}`)
      .join("\n"),
    "",
    "Files you are allowed to edit:",
    `- ${prepared.scriptPath} — contains a ${label} function stub with the exact required signature`,
    `- ${prepared.testsPath} — JSON test catalog; add test cases under nodes["${contract.name.trim()}"]`,
    "",
    "Hard constraints:",
    "- Only edit the two files listed above.",
    `- Do not edit ${prepared.catalogPath}, graph files, other nodes, or any other project files.`,
    "- Preserve the function name, parameter names/order, and signature in the script stub.",
    "- Shell access is disabled; do not attempt to run commands.",
    ...languageConstraints(language),
    "",
    ...testFormatLines(input, language),
    "",
    "Task:",
    input.prompt.trim(),
    "",
    "Mode:",
    modeInstruction(input.autonomous),
  ].join("\n");
}

export function composeAgentPrompt(context: AgentPromptContext): string {
  return context.input.mode === "simple"
    ? composeSimplePrompt(context)
    : composeExpandedPrompt(context);
}
