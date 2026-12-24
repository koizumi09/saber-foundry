import { languageLabel, languageOrDefault } from "./languages";
import {
  buildNodeMetadata,
  prepareScaffold,
  validateBaseNodeInput,
  type CreateBaseNodeInput,
  type PreparedScaffold,
  type ValidationResult,
} from "./scaffold";
import { ensureTestsNodeEntry, testsPathForCatalog } from "./testsFile";
import type { ProjectModel } from "./types";

export interface AgentNodeInput {
  contract: CreateBaseNodeInput;
  prompt: string;
  autonomous: boolean;
}

export interface PreparedAgentNode extends PreparedScaffold {
  testsPath: string;
  testsContent: string;
  contractSummary: string;
}

export interface AgentPromptContext {
  projectRoot: string;
  nodeName: string;
  directory: string;
  scriptPath: string;
  testsPath: string;
  catalogPath: string;
  contract: CreateBaseNodeInput;
  prompt: string;
  autonomous: boolean;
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
  const contractValidation = validateBaseNodeInput(project, directory, input.contract);
  const errors = [...contractValidation.errors];
  if (!input.prompt.trim()) {
    errors.push("Prompt is required.");
  }
  return { valid: errors.length === 0, errors };
}

export function prepareAgentNode(
  project: ProjectModel,
  directory: string,
  contract: CreateBaseNodeInput,
  existingCatalogText: string | null,
  existingTestsText: string | null,
): PreparedAgentNode {
  const validation = validateBaseNodeInput(project, directory, contract);
  if (!validation.valid) {
    throw new Error(validation.errors.join("\n"));
  }
  const prepared = prepareScaffold(project, directory, contract, existingCatalogText);
  const testsPath = testsPathForCatalog(prepared.catalogPath);
  const testsContent = ensureTestsNodeEntry(existingTestsText, prepared.nodeName);
  // Rebuild metadata explicitly so the contract summary stays in sync with what is written.
  const metadata = buildNodeMetadata(contract);
  return {
    ...prepared,
    metadata,
    testsPath,
    testsContent,
    contractSummary: summarizeContract(contract),
  };
}

export function agentSessionTitle(nodeName: string): string {
  return `Saber · create node ${nodeName.trim()}`;
}

export function composeAgentPrompt(context: AgentPromptContext): string {
  const nodeName = context.nodeName.trim();
  const directoryLabel = context.directory || "(project root)";
  const language = languageOrDefault(context.contract.language);
  const label = languageLabel(language);
  const modeInstruction = context.autonomous
    ? "Build this node completely autonomously in one pass. Do not ask the user questions; make reasonable assumptions and finish the implementation and tests."
    : "Work with the user interactively. If the requirements are ambiguous, ask clarifying questions in this session before making major assumptions.";
  const scriptConstraint =
    language === "rust"
      ? [
          "- Rust scripts provide a top-level function named after the node; use synchronous functions and panic! for failures.",
          "- Map catalog types to Rust as: int -> i64, float -> f64, string -> String, bytes -> Vec<u8>, any -> SaberValue, list<T> -> Vec<T>, map<string, T> -> HashMap<String, T>.",
          "- Return the single output directly, multiple outputs as a tuple `(T1, T2, ...)`, and zero outputs as `()`.",
          "- `any` values are JSON-compatible SaberValue variants (Null, Bool, Int, Float, String, List, Map).",
          "- Preserve all existing entries in the tests file and only add cases for the node.",
        ]
      : [
          "- Preserve all existing entries in the tests file and only add cases for the node.",
        ];
  const exceptionHelp =
    language === "rust"
      ? "- Panic case: {\"name\": \"...\", \"inputs\": {\"x\": 0}, \"raises\": {\"type\": \"panic\", \"messageContains\": \"...\"}} (wrong input types raise TypeError)"
      : "- Exception case: {\"name\": \"...\", \"inputs\": {\"x\": 0}, \"raises\": {\"type\": \"ValueError\", \"messageContains\": \"...\"}}";
  return [
    "You are implementing a Saber Foundry node inside an existing project.",
    "",
    `Project root: ${context.projectRoot}`,
    `Node directory: ${directoryLabel}`,
    `Node name: ${nodeName}`,
    "",
    "The IDE has already defined this node contract and written it to the catalog.",
    `Catalog file: ${context.catalogPath} (managed by the IDE — do NOT edit it)`,
    "Contract:",
    summarizeContract(context.contract)
      .split("\n")
      .map((line) => `  ${line}`)
      .join("\n"),
    "",
    "Files you are allowed to edit:",
    `- ${context.scriptPath} — contains a ${label} function stub with the exact required signature`,
    `- ${context.testsPath} — JSON test catalog; add test cases under nodes["${nodeName}"]`,
    "",
    "Hard constraints:",
    "- Only edit the two files listed above.",
    "- Do not edit .saber, graph files, other nodes, or any other project files.",
    "- Preserve the function name, parameter names/order, and signature in the script stub.",
    "- Shell access is disabled; do not attempt to run commands.",
    ...scriptConstraint,
    "- Tests are run by the Saber IDE after you finish; write test cases in the .tests format.",
    "",
    "Test format reminder (JSON array under nodes[nodeName]):",
    "- Success case: {\"name\": \"...\", \"inputs\": {\"x\": 1}, \"outputs\": {\"result\": 2}}",
    exceptionHelp,
    "- Error-pin case: {\"name\": \"...\", \"inputs\": {\"x\": 0}, \"error\": {\"messageContains\": \"...\"}}",
    "Every declared input pin must be present in inputs, and success cases must include every normal output pin.",
    "",
    "Task:",
    context.prompt.trim(),
    "",
    "Mode:",
    modeInstruction,
  ].join("\n");
}
