import { createNewTextFile } from "./tauri";
import { prepareNewGraph, type CreateGraphInput, type CreatedGraph } from "./graphFile";
import type { ProjectModel } from "./types";

export async function createGraphFile(
  project: ProjectModel,
  directory: string,
  input: CreateGraphInput,
): Promise<CreatedGraph> {
  const prepared = prepareNewGraph(project, directory, input);
  await createNewTextFile(project.root, prepared.relativePath, prepared.content);
  return {
    graphName: prepared.graphName,
    directory: prepared.directory,
    fileName: prepared.fileName,
    relativePath: prepared.relativePath,
  };
}
