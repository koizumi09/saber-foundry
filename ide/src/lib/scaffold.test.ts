import { describe, expect, it } from "vitest";
import {
  buildNodeMetadata,
  defaultScriptFileName,
  generateScriptStub,
  prepareScaffold,
  ScaffoldError,
  updateCatalogJson,
  validateBaseNodeInput,
  type CreateBaseNodeInput,
} from "./scaffold";
import type { NodeDefinition, ProjectModel } from "./types";

function existingNode(name: string): NodeDefinition {
  return {
    name,
    kind: "script",
    language: "python",
    languageVersion: "3.14",
    script: `scripts/${name}.py`,
    graph: null,
    exec: { in: 1, out: 1 },
    inputs: [],
    outputs: [],
    error: null,
    catalogPath: "scripts/.saber",
    directory: "scripts",
    issues: [],
  };
}

const project: ProjectModel = {
  root: "/project",
  entries: [
    { relativePath: ".saber", name: ".saber", kind: "file" },
    { relativePath: "scripts", name: "scripts", kind: "dir" },
    { relativePath: "scripts/.saber", name: ".saber", kind: "file" },
    { relativePath: "scripts/existing.py", name: "existing.py", kind: "file" },
  ],
  nodes: [existingNode("existing")],
  builtins: [],
  catalogIssues: [],
  graphFiles: [],
  testSuites: [],
};

function input(overrides: Partial<CreateBaseNodeInput> = {}): CreateBaseNodeInput {
  return {
    name: "add_one",
    scriptFile: "add_one.py",
    languageVersion: "3.14",
    execIn: 1,
    execOut: 1,
    inputs: [{ name: "x", type: "int" }],
    outputs: [{ name: "result", type: "int" }],
    errorEnabled: false,
    errorName: "error",
    errorType: "string",
    ...overrides,
  };
}

describe("base node scaffolding", () => {
  it("generates a Python skeleton with mapped type annotations", () => {
    const script = generateScriptStub(
      input({
        inputs: [
          { name: "x", type: "int" },
          { name: "label", type: "string" },
          { name: "custom", type: "MyType" },
        ],
        outputs: [
          { name: "result", type: "int" },
          { name: "ok", type: "bool" },
        ],
      }),
    );
    expect(script).toContain(
      "def add_one(x: int, label: str, custom) -> tuple[int, bool]:",
    );
    expect(script).toContain('"""TODO: implement the add_one node."""');
    expect(script).toContain('raise NotImplementedError("add_one is not implemented yet")');
  });

  it("handles zero and single outputs", () => {
    expect(generateScriptStub(input({ outputs: [] }))).toContain("def add_one(x: int) -> None:");
    expect(generateScriptStub(input({ outputs: [{ name: "y", type: "string" }] }))).toContain(
      "def add_one(x: int) -> str:",
    );
    expect(generateScriptStub(input({ outputs: [{ name: "y", type: "Custom" }] }))).toContain(
      "def add_one(x: int):",
    );
  });

  it("builds metadata and optional error pins", () => {
    const metadata = buildNodeMetadata(
      input({
        errorEnabled: true,
        errorName: "err",
        errorType: "string",
      }),
    );
    expect(metadata).toMatchObject({
      kind: "script",
      language: "python",
      languageVersion: "3.14",
      script: "add_one.py",
      exec: { in: 1, out: 1 },
      inputs: [{ name: "x", type: "int" }],
      outputs: [{ name: "result", type: "int" }],
      error: { name: "err", type: "string" },
    });
  });

  it("creates or updates .saber while preserving existing entries", () => {
    const metadata = buildNodeMetadata(input());
    const created = updateCatalogJson(null, "add_one", metadata);
    expect(JSON.parse(created)).toEqual({ nodes: { add_one: metadata } });

    const existing = JSON.stringify({
      nodes: {
        existing: { kind: "script", script: "existing.py" },
      },
    });
    const updated = JSON.parse(updateCatalogJson(existing, "add_one", metadata));
    expect(Object.keys(updated.nodes)).toEqual(["existing", "add_one"]);
    expect(updated.nodes.add_one).toEqual(metadata);
  });

  it("rejects invalid existing catalogs and duplicate entries", () => {
    const metadata = buildNodeMetadata(input());
    expect(() => updateCatalogJson("{bad", "add_one", metadata)).toThrow(ScaffoldError);
    const existing = JSON.stringify({ nodes: { add_one: {} } });
    expect(() => updateCatalogJson(existing, "add_one", metadata)).toThrow(/already exists/);
  });

  it("validates names, scripts, pins and error pins", () => {
    expect(validateBaseNodeInput(project, "scripts", input()).errors).toEqual([]);
    expect(validateBaseNodeInput(project, "scripts", input({ name: "start" })).errors.join(" ")).toContain(
      "reserved",
    );
    expect(validateBaseNodeInput(project, "scripts", input({ name: "existing" })).errors.join(" ")).toContain(
      "already exists",
    );
    expect(
      validateBaseNodeInput(project, "scripts", input({ name: "class" })).errors.join(" "),
    ).toContain("Python keyword");
    expect(
      validateBaseNodeInput(project, "scripts", input({ scriptFile: "existing.py" })).errors.join(
        " ",
      ),
    ).toContain("already exists");
    expect(
      validateBaseNodeInput(project, "scripts", input({ scriptFile: "nested/add.py" })).errors.join(
        " ",
      ),
    ).toContain("plain file name");
    expect(
      validateBaseNodeInput(
        project,
        "scripts",
        input({ inputs: [{ name: "not-valid", type: "int" }] }),
      ).errors.join(" "),
    ).toContain("valid Python identifier");
    expect(
      validateBaseNodeInput(
        project,
        "scripts",
        input({
          outputs: [{ name: "error", type: "string" }],
          errorEnabled: true,
          errorName: "error",
        }),
      ).errors.join(" "),
    ).toContain("conflicts with an output pin name");
    expect(
      validateBaseNodeInput(
        project,
        "scripts",
        input({ execIn: 0, execOut: 0, errorEnabled: true }),
      ).errors.join(" "),
    ).toContain("require at least one normal exec pin");
    expect(
      validateBaseNodeInput(project, "scripts", input({ execIn: 2 })).errors.join(" "),
    ).toContain("must be 0 or 1");
  });

  it("prepares script, catalog path and metadata", () => {
    const prepared = prepareScaffold(project, "scripts", input(), null);
    expect(prepared.scriptPath).toBe("scripts/add_one.py");
    expect(prepared.catalogPath).toBe("scripts/.saber");
    expect(prepared.scriptContent).toContain("def add_one(x: int) -> int:");
    const catalog = JSON.parse(prepared.catalogContent);
    expect(catalog.nodes.add_one.script).toBe("add_one.py");
    expect(defaultScriptFileName("add_one")).toBe("add_one.py");
  });
});
