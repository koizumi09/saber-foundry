import { describe, expect, it } from "vitest";
import { buildFileTree, flattenTree } from "./tree";
import type { FileEntry, NodeDefinition } from "./types";

const entries: FileEntry[] = [
  { relativePath: "graphs", name: "graphs", kind: "dir" },
  { relativePath: "graphs/flow.excalidraw", name: "flow.excalidraw", kind: "file" },
  { relativePath: "scripts", name: "scripts", kind: "dir" },
  { relativePath: "scripts/.saber", name: ".saber", kind: "file" },
  { relativePath: "scripts/math.py", name: "math.py", kind: "file" },
];

const nodes: NodeDefinition[] = [
  {
    name: "increment",
    kind: "script",
    language: "python",
    languageVersion: "3.14",
    script: "scripts/math.py",
    graph: null,
    exec: { in: 1, out: 1 },
    inputs: [{ name: "x", type: "int" }],
    outputs: [{ name: "result", type: "int" }],
    error: null,
    catalogPath: "scripts/.saber",
    directory: "scripts",
    issues: [],
  },
];

describe("buildFileTree", () => {
  it("keeps files and attaches directory nodes", () => {
    const tree = buildFileTree(entries, nodes, [], "project");
    const scripts = tree.children.find(
      (child) => child.type === "directory" && child.name === "scripts",
    );
    expect(scripts).toBeDefined();
    if (!scripts || scripts.type !== "directory") return;
    expect(scripts.children.map((child) => child.name)).toEqual([".saber", "math.py"]);
    expect(scripts.nodes.map((node) => node.name)).toEqual(["increment"]);
  });

  it("flattens directories with collapsible state", () => {
    const tree = buildFileTree(entries, nodes, [], "project");
    const rows = flattenTree(tree, {});
    expect(rows.some((row) => row.type === "directory" && row.node.name === "scripts")).toBe(
      true,
    );
    expect(rows.some((row) => row.type === "node" && row.node.name === "increment")).toBe(true);
    expect(rows.some((row) => row.type === "file" && row.file.name === ".saber")).toBe(true);

    const collapsedRows = flattenTree(tree, { scripts: true });
    expect(
      collapsedRows.some((row) => row.type === "node" && row.node.name === "increment"),
    ).toBe(false);
  });
});
