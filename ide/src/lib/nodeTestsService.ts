import { readTextFile, writeTextFile } from "./tauri";
import { TESTS_FILE, testsPathForCatalog, updateTestsJson } from "./testsFile";
import type { NodeDefinition, ProjectModel, TestCase } from "./types";

export async function saveNodeTests(
  project: ProjectModel,
  definition: NodeDefinition,
  cases: TestCase[],
): Promise<{ testsPath: string; content: string }> {
  if (!definition.catalogPath) {
    throw new Error(`Node '${definition.name}' has no catalog file.`);
  }
  const testsPath = testsPathForCatalog(definition.catalogPath);
  const exists = project.entries.some(
    (entry) => entry.kind === "file" && entry.relativePath === testsPath,
  );
  const existing = exists ? await readTextFile(project.root, testsPath) : null;
  const content = updateTestsJson(existing, definition.name, cases);
  await writeTextFile(project.root, testsPath, content);
  return { testsPath, content };
}

export function testsPathForDefinition(definition: NodeDefinition): string | null {
  if (!definition.catalogPath) return null;
  return testsPathForCatalog(definition.catalogPath);
}

export function describeTestsPath(testsPath: string): string {
  if (testsPath === TESTS_FILE) return TESTS_FILE;
  return testsPath;
}
