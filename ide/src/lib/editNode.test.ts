import { describe, expect, it } from "vitest";
import {
  buildEditedNodeMetadata,
  composeEditNodePrompt,
  editContractPath,
  nodeContractFromDefinition,
  prepareEditedNode,
  validateEditNodeInput,
} from "./editNode";
import type { NodeDefinition, ProjectModel } from "./types";

function makeDefinition(overrides: Partial<NodeDefinition> = {}): NodeDefinition {
  return {
    name: "add_one",
    kind: "script",
    language: "python",
    languageVersion: "3.12",
    script: "nodes/add_one.py",
    graph: null,
    exec: { in: 0, out: 0 },
    inputs: [{ name: "x", type: "int" }],
    outputs: [{ name: "result", type: "int" }],
    error: null,
    catalogPath: "nodes/.saber",
    fragmentPath: null,
    directory: "nodes",
    issues: [],
    ...overrides,
  };
}

function makeProject(): ProjectModel {
  return {
    root: "/tmp/project",
    entries: [
      { relativePath: "nodes", name: "nodes", kind: "dir" },
      { relativePath: "nodes/add_one.py", name: "add_one.py", kind: "file" },
      { relativePath: "nodes/add_two.py", name: "add_two.py", kind: "file" },
      { relativePath: "nodes/.saber", name: ".saber", kind: "file" },
    ],
    nodes: [],
    builtins: [],
    catalogIssues: [],
    graphFiles: [],
    testSuites: [],
  };
}

describe("nodeContractFromDefinition", () => {
  it("converts script nodes to editable contract input", () => {
    const contract = nodeContractFromDefinition(makeDefinition());
    expect(contract).toEqual({
      name: "add_one",
      language: "python",
      scriptFile: "add_one.py",
      languageVersion: "3.12",
      execIn: 0,
      execOut: 0,
      inputs: [{ name: "x", type: "int" }],
      outputs: [{ name: "result", type: "int" }],
      errorEnabled: false,
      errorName: "error",
      errorType: "string",
    });
  });

  it("uses fragment path when pending merge", () => {
    expect(
      editContractPath(
        makeDefinition({ fragmentPath: "nodes/add_one.saber" }),
      ),
    ).toBe("nodes/add_one.saber");
  });
});

describe("validateEditNodeInput", () => {
  it("accepts the unchanged contract", () => {
    const project = makeProject();
    const definition = makeDefinition();
    const result = validateEditNodeInput(
      project,
      definition,
      nodeContractFromDefinition(definition),
    );
    expect(result).toEqual({ valid: true, errors: [] });
  });

  it("accepts relative script paths in subdirectories", () => {
    const project = makeProject();
    project.entries.push({
      relativePath: "scripts/helper.py",
      name: "helper.py",
      kind: "file",
    });
    const definition = makeDefinition({ script: null, directory: "" });
    const contract = {
      ...nodeContractFromDefinition(definition),
      scriptFile: "scripts/helper.py",
    };
    expect(validateEditNodeInput(project, definition, contract)).toEqual({
      valid: true,
      errors: [],
    });
  });

  it("rejects absolute script paths", () => {
    const project = makeProject();
    const definition = makeDefinition();
    const contract = {
      ...nodeContractFromDefinition(definition),
      scriptFile: "/tmp/helper.py",
    };
    const result = validateEditNodeInput(project, definition, contract);
    expect(result.errors).toContain(
      "Script file must be a relative path inside the project.",
    );
  });

  it("rejects renames, missing scripts, and bad pins", () => {
    const project = makeProject();
    const definition = makeDefinition();
    const contract = nodeContractFromDefinition(definition);
    const result = validateEditNodeInput(project, definition, {
      ...contract,
      name: "renamed",
      scriptFile: "missing.py",
      inputs: [{ name: "1bad", type: "nonsense" }],
      outputs: [{ name: "result", type: "int" }, { name: "result", type: "int" }],
      errorEnabled: true,
      errorName: "result",
    });
    expect(result.valid).toBe(false);
    expect(result.errors).toContain("Node name cannot be changed here.");
    expect(result.errors.some((error) => error.includes("does not exist"))).toBe(true);
    expect(result.errors.some((error) => error.includes("valid Python identifier"))).toBe(true);
    expect(result.errors.some((error) => error.includes("duplicated"))).toBe(true);
    expect(result.errors.some((error) => error.includes("conflicts"))).toBe(true);
  });

  it("requires extension to match language", () => {
    const project = makeProject();
    const definition = makeDefinition();
    const contract = nodeContractFromDefinition(definition);
    const result = validateEditNodeInput(project, definition, {
      ...contract,
      language: "rust",
      scriptFile: "add_one.py",
    });
    expect(result.errors).toContain("Script file must end with '.rs'.");
  });
});

describe("prepareEditedNode", () => {
  const existing = `${JSON.stringify(
    {
      nodes: {
        add_one: {
          kind: "script",
          language: "python",
          languageVersion: "3.12",
          script: "add_one.py",
          exec: { in: 0, out: 0 },
          inputs: [{ name: "x", type: "int", default: 7 }],
          outputs: [{ name: "result", type: "int" }],
        },
        other: { language: "python" },
      },
    },
    null,
    2,
  )}\n`;

  it("replaces only the target node and preserves pin defaults and siblings", () => {
    const definition = makeDefinition();
    const contract = {
      ...nodeContractFromDefinition(definition),
      outputs: [{ name: "sum", type: "int" }],
    };
    const prepared = prepareEditedNode(contract, "add_one", existing);
    const parsed = JSON.parse(prepared.content);
    expect(parsed.nodes.other).toEqual({ language: "python" });
    expect(parsed.nodes.add_one.outputs).toEqual([{ name: "sum", type: "int" }]);
    expect(parsed.nodes.add_one.inputs).toEqual([
      { name: "x", type: "int", default: 7 },
    ]);
  });

  it("removes defaults when the pin is removed and rejects unknown nodes", () => {
    const definition = makeDefinition();
    const contract = {
      ...nodeContractFromDefinition(definition),
      inputs: [{ name: "y", type: "int" }],
    };
    const metadata = buildEditedNodeMetadata(
      contract,
      JSON.parse(existing).nodes.add_one,
    );
    expect(metadata.inputs).toEqual([{ name: "y", type: "int" }]);
    expect(() => prepareEditedNode(contract, "missing", existing)).toThrow(
      "was not found",
    );
  });

  it("rejects invalid JSON", () => {
    expect(() =>
      prepareEditedNode(nodeContractFromDefinition(makeDefinition()), "add_one", "{"),
    ).toThrow("not valid JSON");
  });
});

describe("composeEditNodePrompt", () => {
  it("includes contract, files, constraints, and prompt", () => {
    const definition = makeDefinition({ fragmentPath: "nodes/add_one.saber" });
    const contract = nodeContractFromDefinition(definition);
    const prompt = composeEditNodePrompt({
      projectRoot: "/tmp/project",
      definition,
      contract,
      scriptPath: "nodes/add_one.py",
      testsPath: "nodes/.tests",
      prompt: "Handle negative numbers by returning 0.",
      autonomous: true,
    });
    expect(prompt).toContain("Node name: add_one");
    expect(prompt).toContain("Contract file: nodes/add_one.saber");
    expect(prompt).toContain("Script file: nodes/add_one.py");
    expect(prompt).toContain("Tests file: nodes/.tests");
    expect(prompt).toContain("Inputs: x: int");
    expect(prompt).toContain("Handle negative numbers by returning 0.");
    expect(prompt).toContain("completely autonomously");
  });

  it("warns agent to keep shared catalog siblings untouched", () => {
    const definition = makeDefinition();
    const prompt = composeEditNodePrompt({
      projectRoot: "/tmp/project",
      definition,
      contract: nodeContractFromDefinition(definition),
      scriptPath: "nodes/add_one.py",
      testsPath: "nodes/.tests",
      prompt: "Change to return x + 2.",
      autonomous: false,
    });
    expect(prompt).toContain('ONLY modify nodes["add_one"]');
    expect(prompt).toContain("Work with the user interactively");
  });
});
