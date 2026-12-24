import { catalogPathForDirectory, type CreateBaseNodeInput } from "./scaffold";
import {
  agentSessionTitle,
  composeAgentPrompt,
  prepareAgentNode,
  validateAgentNodeInput,
  type AgentNodeInput,
  type PreparedAgentNode,
} from "./agentNode";
import { createNewTextFile, createOpenCodeSession, openExternalUrl, readTextFile, testOpenCodeConnection, writeTextFile } from "./tauri";
import type { OpenCodeConnection, OpenCodeSessionResult, ProjectModel } from "./types";

export interface CreatedAgentNode {
  nodeName: string;
  directory: string;
  scriptPath: string;
  catalogPath: string;
  testsPath: string;
  session: OpenCodeSessionResult | null;
  sessionError: string | null;
}

async function readOptionalFile(
  project: ProjectModel,
  relativePath: string,
): Promise<string | null> {
  if (!project.entries.some((entry) => entry.kind === "file" && entry.relativePath === relativePath)) {
    return null;
  }
  return readTextFile(project.root, relativePath);
}

export async function prepareAgentNodeFiles(
  project: ProjectModel,
  directory: string,
  input: AgentNodeInput,
): Promise<PreparedAgentNode> {
  const validation = validateAgentNodeInput(project, directory, input);
  if (!validation.valid) {
    throw new Error(validation.errors.join("\n"));
  }
  const catalogPath = catalogPathForDirectory(directory);
  const testsPath = catalogPath === ".saber" ? ".tests" : `${directory}/.tests`;
  const existingCatalog = await readOptionalFile(project, catalogPath);
  const existingTests = await readOptionalFile(project, testsPath);
  const prepared = prepareAgentNode(
    project,
    directory,
    input.contract,
    existingCatalog,
    existingTests,
  );
  await createNewTextFile(project.root, prepared.scriptPath, prepared.scriptContent);
  try {
    await writeTextFile(project.root, prepared.catalogPath, prepared.catalogContent);
  } catch (error) {
    throw new Error(
      `Script '${prepared.scriptPath}' was created, but updating the catalog failed: ${
        error instanceof Error ? error.message : String(error)
      }`,
    );
  }
  try {
    await writeTextFile(project.root, prepared.testsPath, prepared.testsContent);
  } catch (error) {
    throw new Error(
      `Node '${prepared.nodeName}' was added to the catalog, but initializing '${prepared.testsPath}' failed: ${
        error instanceof Error ? error.message : String(error)
      }`,
    );
  }
  return prepared;
}

export async function createAgentNode(
  project: ProjectModel,
  directory: string,
  input: AgentNodeInput,
  connection: OpenCodeConnection,
): Promise<CreatedAgentNode> {
  const status = await testOpenCodeConnection(connection);
  if (!status.ok) {
    throw new Error(status.message ?? "OpenCode connection test failed.");
  }
  const prepared = await prepareAgentNodeFiles(project, directory, input);
  const prompt = composeAgentPrompt({
    projectRoot: project.root,
    nodeName: prepared.nodeName,
    directory,
    scriptPath: prepared.scriptPath,
    testsPath: prepared.testsPath,
    catalogPath: prepared.catalogPath,
    contract: input.contract,
    prompt: input.prompt,
    autonomous: input.autonomous,
  });
  const title = agentSessionTitle(prepared.nodeName);
  try {
    const session = await createOpenCodeSession(
      project.root,
      connection,
      title,
      prompt,
      input.autonomous,
      prepared.scriptPath,
      prepared.testsPath,
    );
    if (session.frontendUrl) {
      try {
        await openExternalUrl(session.frontendUrl);
      } catch {
        // Opening the browser is best-effort; the session already exists.
      }
    }
    return {
      nodeName: prepared.nodeName,
      directory: prepared.directory,
      scriptPath: prepared.scriptPath,
      catalogPath: prepared.catalogPath,
      testsPath: prepared.testsPath,
      session,
      sessionError: null,
    };
  } catch (error) {
    return {
      nodeName: prepared.nodeName,
      directory: prepared.directory,
      scriptPath: prepared.scriptPath,
      catalogPath: prepared.catalogPath,
      testsPath: prepared.testsPath,
      session: null,
      sessionError: error instanceof Error ? error.message : String(error),
    };
  }
}
