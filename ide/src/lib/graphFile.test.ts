import { describe, expect, it } from "vitest";
import { parentDirectory } from "./catalog";
import {
  defaultGraphFileName,
  prepareNewGraph,
  validateNewGraphInput,
} from "./graphFile";
import type { ProjectModel } from "./types";

function project(entries: Array<{ relativePath: string; kind: "file" | "dir" }>): ProjectModel {
  return {
    root: "/project",
    entries: entries.map((entry) => ({
      ...entry,
      name: entry.relativePath.slice(entry.relativePath.lastIndexOf("/") + 1),
    })),
    nodes: [],
    builtins: [],
    catalogIssues: [],
    graphFiles: entries
      .filter((entry) => entry.kind === "file" && entry.relativePath.endsWith(".excalidraw"))
      .map((entry) => ({
        ...entry,
        name: entry.relativePath.slice(entry.relativePath.lastIndexOf("/") + 1),
      })),
    testSuites: [],
  };
}

describe("new graph validation", () => {
  const model = project([
    { relativePath: "graphs", kind: "dir" },
    { relativePath: "graphs/existing.excalidraw", kind: "file" },
  ]);

  it("derives a default file name", () => {
    expect(defaultGraphFileName("flow")).toBe("flow.excalidraw");
    expect(defaultGraphFileName("  flow  ")).toBe("flow.excalidraw");
    expect(defaultGraphFileName("")).toBe("");
  });

  it("accepts a new graph file in an existing directory", () => {
    const result = validateNewGraphInput(model, "graphs", {
      name: "flow",
      fileName: "flow.excalidraw",
    });
    expect(result).toEqual({ valid: true, errors: [] });
    const prepared = prepareNewGraph(model, "graphs", {
      name: "flow",
      fileName: "flow.excalidraw",
    });
    expect(prepared.relativePath).toBe("graphs/flow.excalidraw");
    const parsed = JSON.parse(prepared.content) as Record<string, unknown>;
    expect(parsed.type).toBe("excalidraw");
    expect(parsed.elements).toEqual([]);
  });

  it("rejects missing names, wrong extensions, existing files and path traversal", () => {
    const cases: Array<{ directory: string; name: string; fileName: string; match: string }> = [
      { directory: "graphs", name: "", fileName: "flow.excalidraw", match: "Graph name is required" },
      { directory: "graphs", name: "flow", fileName: "", match: "File name is required" },
      { directory: "graphs", name: "flow", fileName: "flow.json", match: "end with '.excalidraw'" },
      { directory: "graphs", name: "flow", fileName: ".excalidraw", match: "include a name" },
      { directory: "graphs", name: "flow", fileName: "../flow.excalidraw", match: "plain file name" },
      { directory: "graphs", name: "flow", fileName: "sub/flow.excalidraw", match: "plain file name" },
      { directory: "graphs", name: "flow", fileName: "existing.excalidraw", match: "already exists" },
      { directory: "missing", name: "flow", fileName: "flow.excalidraw", match: "no longer exists" },
    ];
    for (const testCase of cases) {
      const result = validateNewGraphInput(model, testCase.directory, {
        name: testCase.name,
        fileName: testCase.fileName,
      });
      expect(result.valid, testCase.fileName).toBe(false);
      expect(result.errors.join(" ")).toContain(testCase.match);
    }
  });

  it("tracks selected directories via the parent helper", () => {
    expect(parentDirectory("graphs/flow.excalidraw")).toBe("graphs");
  });
});
