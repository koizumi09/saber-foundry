import { readTextFile, writeTextFile } from "./tauri";
import { catalogPathForDirectory } from "./scaffold";
import {
  graphNodeCatalogDirectory,
  prepareGraphNode,
  type CreateGraphNodeInput,
  type CreatedGraphNode,
} from "./graphNode";
import type { ProjectModel } from "./types";

export async function createGraphNodeEntry(
  project: ProjectModel,
  graphPath: string,
  input: CreateGraphNodeInput,
): Promise<CreatedGraphNode> {
  const catalogPath = catalogPathForDirectory(graphNodeCatalogDirectory(graphPath));
  const catalogExists = project.entries.some(
    (entry) => entry.kind === "file" && entry.relativePath === catalogPath,
  );
  const existingCatalogText = catalogExists
    ? await readTextFile(project.root, catalogPath)
    : null;
  const prepared = prepareGraphNode(project, graphPath, input, existingCatalogText);
  await writeTextFile(project.root, prepared.catalogPath, prepared.catalogContent);
  return {
    nodeName: prepared.nodeName,
    directory: prepared.directory,
    graphPath: prepared.graphPath,
    catalogPath: prepared.catalogPath,
  };
}
