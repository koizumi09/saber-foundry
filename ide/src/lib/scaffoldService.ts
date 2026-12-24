import { readTextFile, createNewTextFile, writeTextFile } from "./tauri";
import {
  catalogPathForDirectory,
  prepareScaffold,
  type CreateBaseNodeInput,
  type CreatedBaseNode,
  type PreparedScaffold,
} from "./scaffold";
import { testsPathForCatalog } from "./testsFile";
import type { ProjectModel } from "./types";

export async function readOptionalFile(
  project: ProjectModel,
  relativePath: string,
): Promise<string | null> {
  if (
    !project.entries.some(
      (entry) => entry.kind === "file" && entry.relativePath === relativePath,
    )
  ) {
    return null;
  }
  return readTextFile(project.root, relativePath);
}

export async function writeScaffoldFiles(
  project: ProjectModel,
  prepared: PreparedScaffold,
): Promise<void> {
  await createNewTextFile(project.root, prepared.scriptPath, prepared.scriptContent);
  try {
    if (prepared.fragmentContent !== null) {
      await createNewTextFile(
        project.root,
        prepared.fragmentPath!,
        prepared.fragmentContent,
      );
    } else {
      await writeTextFile(project.root, prepared.catalogPath, prepared.catalogContent!);
    }
  } catch (error) {
    const target = prepared.fragmentPath
      ? `fragment '${prepared.fragmentPath}'`
      : `catalog '${prepared.catalogPath}'`;
    throw new Error(
      `Script '${prepared.scriptPath}' was created, but writing ${target} failed: ${
        error instanceof Error ? error.message : String(error)
      }`,
    );
  }
  try {
    await writeTextFile(project.root, prepared.testsPath, prepared.testsContent);
  } catch (error) {
    throw new Error(
      `Node '${prepared.nodeName}' was scaffolded, but initializing '${prepared.testsPath}' failed: ${
        error instanceof Error ? error.message : String(error)
      }`,
    );
  }
}

export async function createBaseNodeFiles(
  project: ProjectModel,
  directory: string,
  input: CreateBaseNodeInput,
): Promise<CreatedBaseNode> {
  const catalogPath = catalogPathForDirectory(directory);
  const testsPath = testsPathForCatalog(catalogPath);
  const existingCatalogText = await readOptionalFile(project, catalogPath);
  const existingTestsText = await readOptionalFile(project, testsPath);
  const prepared = prepareScaffold(
    project,
    directory,
    input,
    existingCatalogText,
    existingTestsText,
  );
  await writeScaffoldFiles(project, prepared);
  return {
    nodeName: prepared.nodeName,
    directory: prepared.directory,
    scriptPath: prepared.scriptPath,
    catalogPath: prepared.catalogPath,
  };
}
