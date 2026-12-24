import { describe, expect, it } from "vitest";
import {
  buildNodeMetadata,
  defaultScriptFileName,
  generateScriptStub,
  prepareScaffold,
  prepareSimpleScaffold,
  validateSimpleNodeInput,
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


  it("generates a Rust skeleton and metadata", () => {
    const rustInput = (overrides: Partial<CreateBaseNodeInput> = {}) =>
      input({
        language: "rust",
        scriptFile: "add_one.rs",
        ...overrides,
      });
    const script = generateScriptStub(
      rustInput({
        inputs: [
          { name: "x", type: "int" },
          { name: "label", type: "string" },
          { name: "items", type: "list<int>" },
        ],
        outputs: [
          { name: "result", type: "int" },
          { name: "ok", type: "bool" },
        ],
      }),
    );
    expect(script).toContain(
      "pub fn add_one(x: i64, label: String, items: Vec<i64>) -> (i64, bool) {",
    );
    expect(script).toContain("/// TODO: implement the add_one node.");
    expect(script).toContain('panic!("add_one is not implemented yet")');
    expect(script).not.toContain("use std::collections::HashMap;");

    const mapScript = generateScriptStub(
      rustInput({
        inputs: [{ name: "values", type: "map<string, list<int>>" }],
        outputs: [{ name: "value", type: "any" }],
      }),
    );
    expect(mapScript).toContain("use std::collections::HashMap;");
    expect(mapScript).toContain(
      "pub fn add_one(values: HashMap<String, Vec<i64>>) -> SaberValue {",
    );

    expect(generateScriptStub(rustInput({ outputs: [] }))).toContain(
      "pub fn add_one(x: i64) -> () {",
    );
    expect(
      generateScriptStub(rustInput({ outputs: [{ name: "y", type: "float" }] })),
    ).toContain("pub fn add_one(x: i64) -> f64 {");

    const metadata = buildNodeMetadata(rustInput({ errorEnabled: true }));
    expect(metadata).toMatchObject({
      kind: "script",
      language: "rust",
      languageVersion: "3.14",
      script: "add_one.rs",
      error: { name: "error", type: "string" },
    });
    expect(defaultScriptFileName("add_one", "rust")).toBe("add_one.rs");
  });

  it("validates Rust names, extensions and canonical pin types", () => {
    const rust = (overrides: Partial<CreateBaseNodeInput> = {}) =>
      input({ language: "rust", scriptFile: "add_one.rs", ...overrides });
    expect(validateBaseNodeInput(project, "scripts", rust()).errors).toEqual([]);
    expect(
      validateBaseNodeInput(project, "scripts", rust({ name: "not-valid" })).errors.join(" "),
    ).toContain("valid Rust identifier");
    expect(
      validateBaseNodeInput(project, "scripts", rust({ name: "match" })).errors.join(" "),
    ).toContain("Rust keyword");
    expect(
      validateBaseNodeInput(project, "scripts", rust({ scriptFile: "add_one.py" })).errors.join(" "),
    ).toContain("must end with '.rs'");
    expect(
      validateBaseNodeInput(
        project,
        "scripts",
        rust({ inputs: [{ name: "x", type: "list<" }] }),
      ).errors.join(" "),
    ).toContain("Invalid type");
    expect(
      validateBaseNodeInput(
        project,
        "scripts",
        rust({ inputs: [{ name: "fn", type: "int" }] }),
      ).errors.join(" "),
    ).toContain("Rust keyword");
    expect(
      validateBaseNodeInput(
        project,
        "scripts",
        input({ language: "ruby" as never }),
      ).errors.join(" "),
    ).toContain("Language must be 'python' or 'rust'");

    const prepared = prepareScaffold(project, "scripts", rust(), null);
    expect(prepared.scriptPath).toBe("scripts/add_one.rs");
    expect(JSON.parse(prepared.catalogContent!).nodes.add_one.language).toBe("rust");
  });

  it("prepares script, catalog path, tests and metadata", () => {
    const prepared = prepareScaffold(project, "scripts", input(), null);
    expect(prepared.scriptPath).toBe("scripts/add_one.py");
    expect(prepared.catalogPath).toBe("scripts/.saber");
    expect(prepared.fragmentPath).toBeNull();
    expect(prepared.testsPath).toBe("scripts/.tests");
    expect(prepared.scriptContent).toContain("def add_one(x: int) -> int:");
    const catalog = JSON.parse(prepared.catalogContent!);
    expect(catalog.nodes.add_one.script).toBe("add_one.py");
    expect(JSON.parse(prepared.testsContent)).toEqual({ nodes: { add_one: [] } });
    expect(defaultScriptFileName("add_one")).toBe("add_one.py");

    const withTests = prepareScaffold(
      project,
      "scripts",
      input(),
      null,
      JSON.stringify({ nodes: { existing: [{ name: "ok", inputs: {}, outputs: {} }] } }),
    );
    const tests = JSON.parse(withTests.testsContent);
    expect(tests.nodes.existing).toHaveLength(1);
    expect(tests.nodes.add_one).toEqual([]);
  });

  it("prepares simple agent fragment, script and tests scaffolding", () => {
    const prepared = prepareSimpleScaffold(
      project,
      "scripts",
      { name: "add_one", language: "rust", languageVersion: "1.99" },
      JSON.stringify({ nodes: { existing: [] } }),
    );
    expect(prepared.scriptPath).toBe("scripts/add_one.rs");
    expect(prepared.catalogPath).toBe("scripts/.saber");
    expect(prepared.fragmentPath).toBe("scripts/add_one.saber");
    expect(prepared.catalogContent).toBeNull();
    expect(prepared.scriptContent).toContain("pub fn add_one() -> () {");
    expect(JSON.parse(prepared.fragmentContent)).toEqual({
      nodes: {
        add_one: {
          kind: "script",
          language: "rust",
          languageVersion: "1.99",
          script: "add_one.rs",
          exec: { in: 0, out: 0 },
          inputs: [],
          outputs: [],
        },
      },
    });
    const tests = JSON.parse(prepared.testsContent);
    expect(tests.nodes.existing).toEqual([]);
    expect(tests.nodes.add_one).toEqual([]);

    expect(
      validateSimpleNodeInput(
        project,
        "scripts",
        { name: "existing", language: "python", languageVersion: "3.14" },
      ).errors.join(" "),
    ).toContain("already exists");
    expect(
      validateSimpleNodeInput(
        project,
        "scripts",
        { name: "", language: "python", languageVersion: "3.14" },
      ).errors.join(" "),
    ).toContain("Node name is required");
    const withFragment = {
      ...project,
      entries: [
        ...project.entries,
        {
          relativePath: "scripts/add_one.saber",
          name: "add_one.saber",
          kind: "file" as const,
        },
      ],
    };
    expect(
      validateSimpleNodeInput(
        withFragment,
        "scripts",
        { name: "add_one", language: "python", languageVersion: "3.14" },
      ).errors.join(" "),
    ).toContain("Fragment file 'scripts/add_one.saber' already exists");
  });
});
