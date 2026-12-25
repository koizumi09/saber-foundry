import { normalizeRelativePath, resolveRelative } from "./catalog";
import {
  composeEditNodePrompt,
  editAgentEditablePaths,
  editAgentSessionTitle,
  editContractPath,
  editTestsPath,
  prepareEditedNode,
  validateEditAgentInput,
  validateEditNodeInput,
  type EditAgentInput,
} from "./editNode";
import { type CreateBaseNodeInput } from "./scaffold";
import { createOpenCodeSession, openExternalUrl, readTextFile, testOpenCodeConnection, writeTextFile } from "./tauri";
import type {
  NodeDefinition,
  OpenCodeConnection,
  OpenCodeSessionResult,
  ProjectModel,
} from "./types";

export interface SavedNodeContract {
  nodeName: string;
  directory: string;
  contractPath: string;
  scriptPath: string;
  testsPath: string;
  metadata: Record<string, unknown>;
}

export interface EditedNodeWithAgent extends SavedNodeContract {
  autonomous: boolean;
  session: OpenCodeSessionResult | null;
  sessionError: string | null;
}

export function resolveEditedScriptPath(
  definition: NodeDefinition,
  contract: CreateBaseNodeInput,
): string {
  return normalizeRelativePath(
    resolveRelative(definition.directory, contract.scriptFile.trim()),
  );
}

export async function saveEditedNodeContract(
  project: ProjectModel,
  definition: NodeDefinition,
  input: CreateBaseNodeInput,
): Promise<SavedNodeContract> {
  const validation = validateEditNodeInput(project, definition, input);
  if (!validation.valid) {
    throw new Error(validation.errors.join("\n"));
  }
  const contractPath = editContractPath(definition);
  const existingText = await readTextFile(project.root, contractPath);
  const prepared = prepareEditedNode(input, definition.name, existingText);
  await writeTextFile(project.root, contractPath, prepared.content);
  return {
    nodeName: definition.name,
    directory: definition.directory,
    contractPath,
    scriptPath: resolveEditedScriptPath(definition, input),
    testsPath: editTestsPath(definition),
    metadata: prepared.metadata,
  };
}

export async function editNodeWithAgent(
  project: ProjectModel,
  definition: NodeDefinition,
  input: EditAgentInput,
  connection: OpenCodeConnection,
): Promise<EditedNodeWithAgent> {
  const validation = validateEditAgentInput(project, definition, input);
  if (!validation.valid) {
    throw new Error(validation.errors.join("\n"));
  }
  const status = await testOpenCodeConnection(connection);
  if (!status.ok) {
    throw new Error(status.message ?? "OpenCode connection test failed.");
  }
  const saved = await saveEditedNodeContract(project, definition, input.contract);
  const prompt = composeEditNodePrompt({
    projectRoot: project.root,
    definition,
    contract: input.contract,
    scriptPath: saved.scriptPath,
    testsPath: saved.testsPath,
    prompt: input.prompt,
    autonomous: input.autonomous,
  });
  const title = editAgentSessionTitle(definition.name);
  try {
    const session = await createOpenCodeSession(
      project.root,
      connection,
      title,
      prompt,
      input.autonomous,
      editAgentEditablePaths(definition, saved.scriptPath, saved.testsPath),
      [],
    );
    if (!input.autonomous && session.frontendUrl) {
      try {
        await openExternalUrl(session.frontendUrl);
      } catch {
        // Opening the browser is best-effort; the session already exists.
      }
    }
    return { ...saved, autonomous: input.autonomous, session, sessionError: null };
  } catch (error) {
    return {
      ...saved,
      autonomous: input.autonomous,
      session: null,
      sessionError: error instanceof Error ? error.message : String(error),
    };
  }
}
