import { readTextFile, createNewTextFile, writeTextFile } from "./tauri";
import {
  catalogPathForDirectory,
  prepareScaffold,
  type CreateBaseNodeInput,
  type CreatedBaseNode,
} from "./scaffold";
import type { ProjectModel } from "./types";

export async function createBaseNodeFiles(
  project: ProjectModel,
  directory: string,
  input: CreateBaseNodeInput,
): Promise<CreatedBaseNode> {
  const catalogPath = catalogPathForDirectory(directory);
  const catalogExists = project.entries.some(
    (entry) => entry.kind === "file" && entry.relativePath === catalogPath,
  );
  const existingCatalogText = catalogExists
    ? await readTextFile(project.root, catalogPath)
    : null;
  const prepared = prepareScaffold(project, directory, input, existingCatalogText);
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
  return {
    nodeName: prepared.nodeName,
    directory: prepared.directory,
    scriptPath: prepared.scriptPath,
    catalogPath: prepared.catalogPath,
  };
}
