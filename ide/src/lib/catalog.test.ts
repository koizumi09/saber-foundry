import { describe, expect, it } from "vitest";
import {
  getHighestSeverity,
  loadProjectModel,
  normalizeRelativePath,
  parentDirectory,
} from "./catalog";
import type { FileEntry, ScriptCheckResult, WorkspaceFiles } from "./types";

function files(entries: Array<[string, "file" | "dir"]>): WorkspaceFiles {
  return {
    root: "/project",
    entries: entries.map(([relativePath, kind]) => ({
      relativePath,
      kind,
      name: relativePath.slice(relativePath.lastIndexOf("/") + 1),
    })),
  };
}

function scriptMeta(overrides: Record<string, unknown> = {}) {
  return {
    language: "python",
    languageVersion: "3.14",
    script: "math.py",
    exec: { in: 1, out: 1 },
    inputs: [{ name: "x", type: "int" }],
    outputs: [{ name: "result", type: "int" }],
    ...overrides,
  };
}

function graphMeta(overrides: Record<string, unknown> = {}) {
  return {
    kind: "graph",
    graph: "../graphs/flow.excalidraw",
    exec: { in: 0, out: 0 },
    inputs: [{ name: "x", type: "int" }],
    outputs: [{ name: "y", type: "int" }],
    ...overrides,
  };
}

const okCheck = (_catalogPath: string, nodeName: string): ScriptCheckResult =>
  nodeName === "broken"
    ? {
        ok: false,
        available: true,
        message: "SyntaxError: invalid syntax (line 1, column 8)",
        interpreter: "python3",
      }
    : { ok: true, available: true, message: null, interpreter: "python3" };

function helpers(
  sabers: Record<string, string>,
  checkNodeCompiles: (
    catalogPath: string,
    nodeName: string,
  ) => Promise<ScriptCheckResult> = async (catalogPath, nodeName) =>
    okCheck(catalogPath, nodeName),
) {
  return {
    readTextFile: async (path: string) => {
      const value = sabers[path];
      if (value === undefined) throw new Error(`missing test file ${path}`);
      return value;
    },
    checkNodeCompiles,
  };
}

describe("path helpers", () => {
  it("normalizes relative paths", () => {
    expect(normalizeRelativePath("scripts/../graphs/./flow.excalidraw")).toBe(
      "graphs/flow.excalidraw",
    );
    expect(parentDirectory("scripts/.saber")).toBe("scripts");
    expect(parentDirectory(".saber")).toBe("");
  });
});

describe("loadProjectModel", () => {
  it("loads script and graph nodes with compile checks", async () => {
    const workspace = files([
      ["scripts", "dir"],
      ["scripts/.saber", "file"],
      ["scripts/math.py", "file"],
      ["scripts/broken.py", "file"],
      ["graphs", "dir"],
      ["graphs/flow.excalidraw", "file"],
    ]);
    const model = await loadProjectModel(
      workspace,
      helpers({
        "scripts/.saber": JSON.stringify({
          nodes: {
            increment: scriptMeta(),
            broken: scriptMeta({ script: "broken.py" }),
            double: graphMeta(),
          },
        }),
      }),
    );

    expect(new Set(model.nodes.map((node) => node.name))).toEqual(
      new Set(["increment", "broken", "double"]),
    );
    expect(model.graphFiles.map((entry) => entry.relativePath)).toEqual([
      "graphs/flow.excalidraw",
    ]);
    expect(model.builtins.map((node) => node.name)).toEqual([
      "start",
      "branch",
      "return",
      "literal",
      "fork",
      "join",
      "sequence",
      "emit",
      "listen",
      "var",
      "var_set",
      "queue_add",
      "queue_pop",
      "queue_close",
      "queue_wait",
      "activation",
      "callable_runner",
      "await",
      "break_tuple",
    ]);

    const increment = model.nodes.find((node) => node.name === "increment")!;
    expect(increment.kind).toBe("script");
    expect(increment.script).toBe("scripts/math.py");
    expect(increment.catalogPath).toBe("scripts/.saber");
    expect(increment.directory).toBe("scripts");
    expect(increment.issues).toEqual([]);

    const broken = model.nodes.find((node) => node.name === "broken")!;
    expect(broken.issues.map((issue) => issue.code)).toContain("script-compile-error");
    expect(getHighestSeverity(broken.issues)).toBe("error");

    const double = model.nodes.find((node) => node.name === "double")!;
    expect(double.kind).toBe("graph");
    expect(double.graph).toBe("graphs/flow.excalidraw");
    expect(double.issues).toEqual([]);
  });

  it("reports graph metadata contract errors", async () => {
    const workspace = files([
      [".saber", "file"],
      ["graphs", "dir"],
      ["graphs/flow.excalidraw", "file"],
    ]);
    const sabers = {
      ".saber": JSON.stringify({
        nodes: {
          badExec: graphMeta({ graph: "graphs/flow.excalidraw", exec: { in: 1, out: 0 } }),
          pureNoOut: graphMeta({ graph: "graphs/flow.excalidraw", outputs: [] }),
          missingGraph: graphMeta({ graph: "graphs/missing.excalidraw" }),
        },
      }),
    };
    const model = await loadProjectModel(workspace, helpers(sabers));
    const codes = (name: string) =>
      model.nodes.find((node) => node.name === name)!.issues.map((issue) => issue.code);

    expect(codes("badExec")).toContain("invalid-graph-exec");
    expect(codes("pureNoOut")).toContain("pure-graph-requires-output");
    expect(codes("missingGraph")).toContain("missing-file");
  });

  it("rejects resource handle pin types on script nodes but allows them on graph nodes", async () => {
    const workspace = files([
      [".saber", "file"],
      ["lib.py", "file"],
      ["inner.excalidraw", "file"],
    ]);
    const model = await loadProjectModel(
      workspace,
      helpers({
        ".saber": JSON.stringify({
          nodes: {
            handle: scriptMeta({ inputs: [{ name: "q", type: "queue" }], outputs: [] }),
            wrapper: graphMeta({
              graph: "inner.excalidraw",
              inputs: [{ name: "q", type: "queue" }],
              outputs: [{ name: "job", type: "job" }],
            }),
          },
        }),
      }),
    );
    const handle = model.nodes.find((node) => node.name === "handle")!;
    expect(handle.issues.map((issue) => issue.code)).toContain("invalid-pin-type");
    const wrapper = model.nodes.find((node) => node.name === "wrapper")!;
    expect(wrapper.issues).toEqual([]);
  });

  it("reports invalid catalog JSON as a catalog issue", async () => {
    const workspace = files([[".saber", "file"]]);
    const model = await loadProjectModel(workspace, helpers({ ".saber": "{bad" }));
    expect(model.nodes).toEqual([]);
    expect(model.catalogIssues).toHaveLength(1);
    expect(model.catalogIssues[0].severity).toBe("error");
    expect(model.catalogIssues[0].message).toContain("invalid JSON");
  });

  it("flags reserved and duplicate node names", async () => {
    const workspace = files([
      ["scripts", "dir"],
      ["scripts/math.py", "file"],
      ["one", "dir"],
      ["one/.saber", "file"],
      ["two", "dir"],
      ["two/.saber", "file"],
    ]);
    const model = await loadProjectModel(
      workspace,
      helpers({
        "one/.saber": JSON.stringify({
          nodes: {
            start: scriptMeta({ script: "../scripts/math.py" }),
            shared: scriptMeta({ script: "../scripts/math.py" }),
          },
        }),
        "two/.saber": JSON.stringify({
          nodes: {
            shared: scriptMeta({ script: "../scripts/math.py" }),
          },
        }),
      }),
    );
    const start = model.nodes.find((node) => node.name === "start")!;
    expect(start.issues.map((issue) => issue.code)).toContain("reserved-node-name");
    const shared = model.nodes.filter((node) => node.name === "shared");
    expect(shared).toHaveLength(2);
    for (const definition of shared) {
      expect(definition.issues.map((issue) => issue.code)).toContain("duplicate-node");
    }
  });

  it("turns unavailable compile checkers into warnings", async () => {
    const workspace = files([
      [".saber", "file"],
      ["scripts", "dir"],
      ["scripts/math.py", "file"],
    ]);
    const model = await loadProjectModel(
      workspace,
      {
        readTextFile: async () =>
          JSON.stringify({
            nodes: {
              increment: scriptMeta({ script: "scripts/math.py" }),
            },
          }),
        checkNodeCompiles: async () => ({
          ok: true,
          available: false,
          message: "Python interpreter not found",
          interpreter: null,
        }),
      },
    );
    const node = model.nodes[0];
    expect(node.issues.map((issue) => issue.code)).toEqual(["compile-check-unavailable"]);
    expect(getHighestSeverity(node.issues)).toBe("warning");
  });

  it("loads and validates Rust nodes", async () => {
    const workspace = files([
      [".saber", "file"],
      ["scripts", "dir"],
      ["scripts/lib.rs", "file"],
    ]);
    const checked: string[] = [];
    const model = await loadProjectModel(workspace, {
      readTextFile: async () =>
        JSON.stringify({
          nodes: {
            add: scriptMeta({
              language: "rust",
              languageVersion: "1.99",
              script: "scripts/lib.rs",
            }),
            badTypes: scriptMeta({
              name: "badTypes",
              language: "rust",
              script: "scripts/lib.rs",
              inputs: [{ name: "x", type: "list<" }],
            }),
            ruby: scriptMeta({ language: "ruby", script: "scripts/lib.rs" }),
          },
        }),
      checkNodeCompiles: async (catalogPath, nodeName) => {
        checked.push(`${catalogPath}:${nodeName}`);
        return { ok: true, available: true, message: null, interpreter: "python3" };
      },
    });
    const add = model.nodes.find((node) => node.name === "add")!;
    expect(add.language).toBe("rust");
    expect(add.issues).toEqual([]);
    expect(checked).toEqual([".saber:add"]);
    const badTypes = model.nodes.find((node) => node.name === "badTypes")!;
    expect(badTypes.issues.map((issue) => issue.code)).toContain("invalid-pin-type");
    // Node name validation is by catalog key, so exercise it via a keyword key.
    const ruby = model.nodes.find((node) => node.name === "ruby")!;
    expect(ruby.issues.map((issue) => issue.code)).toContain("invalid-language");
  });

  it("flags Rust keyword node names and bad Rust pin types", async () => {
    const workspace = files([
      [".saber", "file"],
      ["math.rs", "file"],
    ]);
    const model = await loadProjectModel(workspace, {
      readTextFile: async () =>
        JSON.stringify({
          nodes: {
            match: scriptMeta({
              language: "rust",
              languageVersion: "1.99",
              script: "math.rs",
              inputs: [{ name: "x", type: "unknown_type" }],
            }),
          },
        }),
      checkNodeCompiles: async () => ({
        ok: true,
        available: true,
        message: null,
        interpreter: "python3",
      }),
    });
    const node = model.nodes[0];
    expect(node.issues.map((issue) => issue.code)).toEqual([
      "invalid-node-name",
      "invalid-pin-type",
    ]);
  });


  it("parses and validates declared helper files relative to the catalog directory", async () => {
    const workspace = files([
      ["nodes", "dir"],
      ["nodes/.saber", "file"],
      ["nodes/code.py", "file"],
      ["nodes/helper.py", "file"],
      ["nodes/lib", "dir"],
      ["nodes/lib/util.py", "file"],
      ["shared", "dir"],
      ["shared/outside.py", "file"],
    ]);
    const model = await loadProjectModel(
      workspace,
      helpers({
        "nodes/.saber": JSON.stringify({
          nodes: {
            ok: scriptMeta({ script: "code.py", files: ["helper.py", "lib"] }),
            escape: scriptMeta({
              script: "code.py",
              files: ["../shared/outside.py"],
            }),
            absolute: scriptMeta({ script: "code.py", files: ["/tmp/x.py"] }),
            missing: scriptMeta({ script: "code.py", files: ["missing.py"] }),
            wrongType: scriptMeta({ script: "code.py", files: "helper.py" }),
            nonString: scriptMeta({ script: "code.py", files: [1] }),
          },
        }),
      }),
    );
    const byName = (name: string) => model.nodes.find((node) => node.name === name)!;

    expect(byName("ok").files).toEqual(["nodes/helper.py", "nodes/lib"]);
    expect(byName("ok").issues).toEqual([]);
    expect(byName("escape").issues.map((issue) => issue.code)).toContain("path-escape");
    expect(byName("absolute").issues.map((issue) => issue.code)).toContain("absolute-path");
    expect(byName("missing").issues.map((issue) => issue.code)).toContain("missing-file");
    expect(byName("wrongType").issues.map((issue) => issue.code)).toContain("invalid-files");
    expect(byName("nonString").issues.map((issue) => issue.code)).toContain("invalid-files");
  });

  it("compile-checks fragment nodes from the fragment source path", async () => {
    const workspace = files([
      [".saber", "file"],
      ["lib.py", "file"],
      ["add.saber", "file"],
    ]);
    const checked: string[] = [];
    await loadProjectModel(
      workspace,
      helpers(
        {
          ".saber": JSON.stringify({
            nodes: {
              increment: scriptMeta({ script: "lib.py" }),
            },
          }),
          "add.saber": JSON.stringify({
            nodes: {
              add: scriptMeta({ script: "lib.py" }),
            },
          }),
        },
        async (catalogPath, nodeName) => {
          checked.push(`${catalogPath}:${nodeName}`);
          return { ok: true, available: true, message: null, interpreter: "python3" };
        },
      ),
    );
    expect(checked.sort()).toEqual([".saber:increment", "add.saber:add"]);
  });

  it("loads uncompiled nodes from node_name.saber fragments and associates tests", async () => {
    const workspace = files([
      [".saber", "file"],
      ["lib.py", "file"],
      ["add.saber", "file"],
      [".tests", "file"],
    ]);
    const model = await loadProjectModel(
      workspace,
      helpers({
        ".saber": JSON.stringify({
          nodes: {
            increment: scriptMeta({ script: "lib.py" }),
          },
        }),
        "add.saber": JSON.stringify({
          nodes: {
            add: scriptMeta({ script: "lib.py" }),
          },
        }),
        ".tests": JSON.stringify({
          nodes: {
            add: [{ name: "adds", inputs: { x: 1 }, outputs: { result: 2 } }],
          },
        }),
      }),
    );
    const pending = model.nodes.find((node) => node.name === "add")!;
    expect(pending.fragmentPath).toBe("add.saber");
    expect(pending.catalogPath).toBe(".saber");
    expect(pending.directory).toBe("");
    expect(pending.issues).toEqual([]);
    const suite = model.testSuites.find((entry) => entry.nodeName === "add")!;
    expect(suite).toBeTruthy();
    expect(suite.issues).toEqual([]);
    expect(pending.fragmentPath).toBe("add.saber");
  });

  it("reports malformed fragments without hiding valid catalog nodes", async () => {
    const workspace = files([
      [".saber", "file"],
      ["lib.py", "file"],
      ["wrong.saber", "file"],
      ["multi.saber", "file"],
    ]);
    const model = await loadProjectModel(
      workspace,
      helpers({
        ".saber": JSON.stringify({ nodes: { increment: scriptMeta({ script: "lib.py" }) } }),
        "wrong.saber": JSON.stringify({
          nodes: { other: scriptMeta({ script: "lib.py" }) },
        }),
        "multi.saber": JSON.stringify({
          nodes: {
            a: scriptMeta({ script: "lib.py" }),
            b: scriptMeta({ script: "lib.py" }),
          },
        }),
      }),
    );
    expect(model.nodes.map((node) => node.name)).toEqual(["increment"]);
    const messages = model.catalogIssues.map((issue) => issue.message).join("\n");
    expect(messages).toContain("must match file name 'wrong.saber'");
    expect(messages).toContain("exactly one node");
  });

  it("loads .tests files and associates them with catalog nodes", async () => {
    const workspace = files([
      ["scripts", "dir"],
      ["scripts/.saber", "file"],
      ["scripts/.tests", "file"],
      ["scripts/math.py", "file"],
    ]);
    const model = await loadProjectModel(
      workspace,
      helpers({
        "scripts/.saber": JSON.stringify({ nodes: { increment: scriptMeta() } }),
        "scripts/.tests": JSON.stringify({
          nodes: {
            increment: [
              { name: "adds", inputs: { x: 1 }, outputs: { result: 2 } },
            ],
            orphan: [{ name: "oops", inputs: {}, outputs: {} }],
          },
        }),
      }),
    );
    expect(model.testSuites).toHaveLength(2);
    const increment = model.testSuites.find((suite) => suite.nodeName === "increment")!;
    expect(increment.catalogPath).toBe("scripts/.saber");
    expect(increment.cases).toHaveLength(1);
    expect(increment.issues).toEqual([]);
    const orphan = model.testSuites.find((suite) => suite.nodeName === "orphan")!;
    expect(orphan.issues.map((issue) => issue.code)).toContain("unknown-test-node");
    expect(model.catalogIssues.some((issue) => issue.catalogPath === "scripts/.tests")).toBe(true);
  });
  it("validates canonical pin defaults and mismatch rules", async () => {
    const workspace = files([
      [".saber", "file"],
      ["math.py", "file"],
      ["inner.excalidraw", "file"],
    ]);
    const model = await loadProjectModel(
      workspace,
      helpers({
        ".saber": JSON.stringify({
          nodes: {
            validDefaults: scriptMeta({
              inputs: [
                { name: "x", type: "float", default: 1 },
                { name: "y", type: "any", default: null },
              ],
              outputs: [],
            }),
            invalidDefault: scriptMeta({
              inputs: [{ name: "x", type: "int", default: "nope" }],
              outputs: [],
            }),
            outputDefault: scriptMeta({
              inputs: [],
              outputs: [{ name: "result", type: "int", default: 1 }],
            }),
            resourceDefault: graphMeta({
              graph: "inner.excalidraw",
              inputs: [{ name: "q", type: "queue", default: null }],
              outputs: [{ name: "y", type: "int" }],
            }),
          },
        }),
      }),
    );
    const node = (name: string) => model.nodes.find((candidate) => candidate.name === name)!;
    const valid = node("validDefaults");
    expect(valid.issues).toEqual([]);
    expect(valid.inputs[0].hasDefault).toBe(true);
    expect(valid.inputs[0].default).toBe(1);
    expect(valid.inputs[1].hasDefault).toBe(true);
    expect(valid.inputs[1].default).toBeNull();
    expect(node("invalidDefault").issues.map((issue) => issue.code)).toContain(
      "invalid-default",
    );
    expect(node("outputDefault").issues.map((issue) => issue.code)).toContain(
      "default-not-allowed",
    );
    expect(node("resourceDefault").issues.map((issue) => issue.code)).toContain(
      "default-not-allowed",
    );
  });

});
