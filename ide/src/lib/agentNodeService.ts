import { catalogPathForDirectory } from "./scaffold";
import {
  agentEditablePaths,
  agentSessionTitle,
  composeAgentPrompt,
  prepareAgentNode,
  type AgentNodeInput,
} from "./agentNode";
import {
  readOptionalFile,
  writeScaffoldFiles,
} from "./scaffoldService";
import { testsPathForCatalog } from "./testsFile";
import {
  createOpenCodeSession,
  openExternalUrl,
  testOpenCodeConnection,
} from "./tauri";
import type {
  OpenCodeConnection,
  OpenCodeSessionResult,
  ProjectModel,
} from "./types";

export interface CreatedAgentNode {
  mode: AgentNodeInput["mode"];
  autonomous: boolean;
  nodeName: string;
  directory: string;
  scriptPath: string;
  catalogPath: string;
  fragmentPath: string | null;
  testsPath: string;
  session: OpenCodeSessionResult | null;
  sessionError: string | null;
}

export async function prepareAgentNodeFiles(
  project: ProjectModel,
  directory: string,
  input: AgentNodeInput,
): Promise<ReturnType<typeof prepareAgentNode>> {
  const catalogPath = catalogPathForDirectory(directory);
  const testsPath = testsPathForCatalog(catalogPath);
  const existingCatalog = await readOptionalFile(project, catalogPath);
  const existingTests = await readOptionalFile(project, testsPath);
  const prepared = prepareAgentNode(
    project,
    directory,
    input,
    existingCatalog,
    existingTests,
  );
  await writeScaffoldFiles(project, prepared);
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
    directory,
    input,
    prepared,
  });
  const title = agentSessionTitle(prepared.nodeName);
  try {
    const session = await createOpenCodeSession(
      project.root,
      connection,
      title,
      prompt,
      input.autonomous,
      agentEditablePaths(prepared),
      [prepared.catalogPath],
    );
    if (!input.autonomous && session.frontendUrl) {
      try {
        await openExternalUrl(session.frontendUrl);
      } catch {
        // Opening the browser is best-effort; the session already exists.
      }
    }
    return {
      mode: input.mode,
      autonomous: input.autonomous,
      nodeName: prepared.nodeName,
      directory: prepared.directory,
      scriptPath: prepared.scriptPath,
      catalogPath: prepared.catalogPath,
      fragmentPath: prepared.fragmentPath,
      testsPath: prepared.testsPath,
      session,
      sessionError: null,
    };
  } catch (error) {
    return {
      mode: input.mode,
      autonomous: input.autonomous,
      nodeName: prepared.nodeName,
      directory: prepared.directory,
      scriptPath: prepared.scriptPath,
      catalogPath: prepared.catalogPath,
      fragmentPath: prepared.fragmentPath,
      testsPath: prepared.testsPath,
      session: null,
      sessionError: error instanceof Error ? error.message : String(error),
    };
  }
}
