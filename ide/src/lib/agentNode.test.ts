import { describe, expect, it } from "vitest";
import {
  agentSessionTitle,
  composeAgentPrompt,
  prepareAgentNode,
  summarizeContract,
  validateAgentNodeInput,
} from "./agentNode";
import type { CreateBaseNodeInput } from "./scaffold";
import type { ProjectModel } from "./types";

function contract(overrides: Partial<CreateBaseNodeInput> = {}): CreateBaseNodeInput {
  return {
    name: "add",
    scriptFile: "add.py",
    languageVersion: "3.14",
    execIn: 0,
    execOut: 0,
    inputs: [
      { name: "x", type: "int" },
      { name: "y", type: "int" },
    ],
    outputs: [{ name: "result", type: "int" }],
    errorEnabled: false,
    errorName: "error",
    errorType: "string",
    ...overrides,
  };
}

function project(entries: Array<[string, "file" | "dir"]>): ProjectModel {
  return {
    root: "/project",
    entries: entries.map(([relativePath, kind]) => ({
      relativePath,
      kind,
      name: relativePath.slice(relativePath.lastIndexOf("/") + 1),
    })),
    nodes: [],
    builtins: [],
    catalogIssues: [],
    graphFiles: [],
    testSuites: [],
  };
}

describe("agent node preparation", () => {
  it("validates prompt and contract together", () => {
    const model = project([
      ["scripts", "dir"],
      ["scripts/.saber", "file"],
    ]);
    const errors = validateAgentNodeInput(model, "scripts", {
      contract: contract(),
      prompt: "   ",
      autonomous: false,
    }).errors;
    expect(errors).toContain("Prompt is required.");
    const ok = validateAgentNodeInput(model, "scripts", {
      contract: contract(),
      prompt: "Add x and y",
      autonomous: false,
    });
    expect(ok.valid).toBe(true);
  });

  it("builds catalog, script stub, and .tests scaffolding while preserving existing entries", () => {
    const model = project([
      ["scripts", "dir"],
      ["scripts/.saber", "file"],
      ["scripts/.tests", "file"],
    ]);
    const prepared = prepareAgentNode(
      model,
      "scripts",
      contract(),
      JSON.stringify({ nodes: { existing: { language: "python" } } }),
      JSON.stringify({ nodes: { existing: [{ name: "ok", inputs: {}, outputs: {} }] } }),
    );
    expect(prepared.nodeName).toBe("add");
    expect(prepared.scriptPath).toBe("scripts/add.py");
    expect(prepared.catalogPath).toBe("scripts/.saber");
    expect(prepared.testsPath).toBe("scripts/.tests");
    expect(prepared.scriptContent).toContain("def add(x: int, y: int) -> int:");
    expect(prepared.scriptContent).toContain("NotImplementedError");
    const catalog = JSON.parse(prepared.catalogContent);
    expect(catalog.nodes.existing).toEqual({ language: "python" });
    expect(catalog.nodes.add.inputs).toEqual([
      { name: "x", type: "int" },
      { name: "y", type: "int" },
    ]);
    const tests = JSON.parse(prepared.testsContent);
    expect(tests.nodes.existing).toHaveLength(1);
    expect(tests.nodes.add).toEqual([]);
    expect(prepared.metadata).toMatchObject({ kind: "script", script: "add.py" });
  });

  it("rejects duplicate node names", () => {
    const model = project([
      ["scripts", "dir"],
      ["scripts/.saber", "file"],
    ]);
    model.nodes.push({
      name: "add",
      kind: "script",
      language: "python",
      languageVersion: "3.14",
      script: "scripts/add.py",
      graph: null,
      exec: { in: 0, out: 0 },
      inputs: [],
      outputs: [],
      error: null,
      catalogPath: "scripts/.saber",
      directory: "scripts",
      issues: [],
    });
    expect(() => prepareAgentNode(model, "scripts", contract(), null, null)).toThrow(/already exists/);
  });
});

describe("agent prompt composition", () => {
  it("includes target paths, contract, and restricted permissions instructions", () => {
    const prompt = composeAgentPrompt({
      projectRoot: "/project",
      nodeName: "add",
      directory: "scripts",
      scriptPath: "scripts/add.py",
      testsPath: "scripts/.tests",
      catalogPath: "scripts/.saber",
      contract: contract(),
      prompt: "Add the two integers.",
      autonomous: false,
    });
    expect(prompt).toContain("scripts/add.py");
    expect(prompt).toContain("scripts/.tests");
    expect(prompt).toContain("scripts/.saber");
    expect(prompt).toContain("do NOT edit it");
    expect(prompt).toContain("Shell access is disabled");
    expect(prompt).toContain("Inputs: x: int, y: int");
    expect(prompt).toContain("Add the two integers.");
    expect(prompt).toContain("ask clarifying questions");
    expect(prompt).not.toContain("Do not ask the user questions");
  });

  it("switches autonomous mode wording and includes error-pin contract", () => {
    const prompt = composeAgentPrompt({
      projectRoot: "/project",
      nodeName: "safe_add",
      directory: "",
      scriptPath: "safe_add.py",
      testsPath: ".tests",
      catalogPath: ".saber",
      contract: contract({
        name: "safe_add",
        scriptFile: "safe_add.py",
        execIn: 1,
        execOut: 1,
        errorEnabled: true,
        errorName: "error",
        errorType: "string",
      }),
      prompt: "Handle errors.",
      autonomous: true,
    });
    expect(prompt).toContain("Do not ask the user questions");
    expect(prompt).toContain("Error output: error: string");
    expect(prompt).toContain("Node directory: (project root)");
  });


  it("prepares Rust contracts with Rust stubs and language-aware prompts", () => {
    const model = project([
      ["scripts", "dir"],
      ["scripts/.saber", "file"],
    ]);
    const rustContract = contract({
      language: "rust",
      scriptFile: "add.rs",
      languageVersion: "1.99",
    });
    const prepared = prepareAgentNode(model, "scripts", rustContract, null, null);
    expect(prepared.scriptPath).toBe("scripts/add.rs");
    expect(prepared.scriptContent).toContain("pub fn add(x: i64, y: i64) -> i64 {");
    expect(JSON.parse(prepared.catalogContent).nodes.add.language).toBe("rust");
    expect(summarizeContract(rustContract)).toContain("Language: Rust 1.99");
    expect(summarizeContract(rustContract)).toContain("Inputs: x: int, y: int");

    const prompt = composeAgentPrompt({
      projectRoot: "/project",
      nodeName: "add",
      directory: "scripts",
      scriptPath: "scripts/add.rs",
      testsPath: "scripts/.tests",
      catalogPath: "scripts/.saber",
      contract: rustContract,
      prompt: "Add the two integers.",
      autonomous: false,
    });
    expect(prompt).toContain("Rust function stub");
    expect(prompt).toContain("SaberValue");
    expect(prompt).toContain("HashMap<String, T>");
    expect(prompt).toContain('"type": "panic"');
    expect(prompt).not.toContain("ValueError");
    expect(prompt).toContain("Language: Rust 1.99");
  });

  it("summarizes contracts and titles sessions", () => {
    expect(summarizeContract(contract())).toContain("Exec pins: 0 input(s), 0 output(s)");
    expect(summarizeContract(contract())).toContain("Error output: (none)");
    expect(agentSessionTitle(" add ")).toBe("Saber · create node add");
  });
});
