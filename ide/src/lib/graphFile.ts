import { escapesRoot, normalizeRelativePath, resolveRelative } from "./catalog";
import { emptyExcalidrawDocument } from "./canvas/excalidraw";
import type { ProjectModel } from "./types";

export interface CreateGraphInput {
  name: string;
  fileName: string;
}

export interface ValidationResult {
  valid: boolean;
  errors: string[];
}

export interface CreatedGraph {
  graphName: string;
  directory: string;
  fileName: string;
  relativePath: string;
}

export interface PreparedNewGraph extends CreatedGraph {
  content: string;
}

export class GraphFileError extends Error {
  constructor(message: string) {
    super(message);
    this.name = "GraphFileError";
  }
}

export function defaultGraphFileName(name: string): string {
  const trimmed = name.trim();
  return trimmed ? `${trimmed}.excalidraw` : "";
}

export function validateNewGraphInput(
  project: ProjectModel,
  directory: string,
  input: CreateGraphInput,
): ValidationResult {
  const errors: string[] = [];
  if (
    directory !== "" &&
    !project.entries.some((entry) => entry.kind === "dir" && entry.relativePath === directory)
  ) {
    errors.push("The selected directory no longer exists in the project. Reload the project.");
  }

  const name = input.name.trim();
  if (!name) {
    errors.push("Graph name is required.");
  }

  const fileName = input.fileName.trim();
  if (!fileName) {
    errors.push("File name is required.");
  } else if (
    fileName.includes("/") ||
    fileName.includes("\\") ||
    fileName === "." ||
    fileName === ".."
  ) {
    errors.push("File name must be a plain file name in the selected directory.");
  } else if (!fileName.endsWith(".excalidraw") || fileName === ".excalidraw") {
    errors.push("File name must end with '.excalidraw' and include a name before it.");
  } else {
    const relativePath = normalizeRelativePath(resolveRelative(directory, fileName));
    if (escapesRoot(relativePath)) {
      errors.push("Graph file must stay inside the project root.");
    } else if (
      project.entries.some(
        (entry) => entry.relativePath === relativePath,
      )
    ) {
      errors.push(`'${relativePath}' already exists.`);
    }
  }

  return { valid: errors.length === 0, errors };
}

export function prepareNewGraph(
  project: ProjectModel,
  directory: string,
  input: CreateGraphInput,
): PreparedNewGraph {
  const validation = validateNewGraphInput(project, directory, input);
  if (!validation.valid) {
    throw new GraphFileError(validation.errors.join("\n"));
  }
  const graphName = input.name.trim();
  const fileName = input.fileName.trim();
  const relativePath = normalizeRelativePath(resolveRelative(directory, fileName));
  return {
    graphName,
    directory,
    fileName,
    relativePath,
    content: JSON.stringify(emptyExcalidrawDocument(), null, 2) + "\n",
  };
}
