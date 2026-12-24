import { describe, expect, it } from "vitest";
import {
  agentEditablePaths,
  agentSessionTitle,
  composeAgentPrompt,
  prepareAgentNode,
  summarizeContract,
  validateAgentNodeInput,
  type AgentNodeInput,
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

function expanded(
  overrides: Partial<Omit<Extract<AgentNodeInput, { mode: "expanded" }>, "mode">> = {},
): AgentNodeInput {
  return {
    mode: "expanded",
    contract: contract(),
    prompt: "Add x and y.",
    autonomous: false,
    ...overrides,
  };
}

function simple(
  overrides: Partial<Omit<Extract<AgentNodeInput, { mode: "simple" }>, "mode">> = {},
): AgentNodeInput {
  return {
    mode: "simple",
    name: "add",
    language: "python",
    languageVersion: "3.14",
    prompt: "Add x and y.",
    autonomous: false,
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

describe("agent node validation", () => {
  const model = project([
    ["scripts", "dir"],
    ["scripts/.saber", "file"],
    ["scripts/.tests", "file"],
  ]);

  it("validates prompt and expanded contract together", () => {
    const errors = validateAgentNodeInput(model, "scripts", expanded({ prompt: "   " })).errors;
    expect(errors).toContain("Prompt is required.");
    expect(validateAgentNodeInput(model, "scripts", expanded()).valid).toBe(true);
  });

  it("validates simple input name, language and fragment collisions", () => {
    expect(validateAgentNodeInput(model, "scripts", simple()).valid).toBe(true);
    expect(
      validateAgentNodeInput(model, "scripts", simple({ prompt: "" })).errors,
    ).toContain("Prompt is required.");
    expect(
      validateAgentNodeInput(model, "scripts", simple({ name: "" })).errors.join(" "),
    ).toContain("Node name is required");
    expect(
      validateAgentNodeInput(model, "scripts", simple({ name: "match", language: "rust" }))
        .errors.join(" "),
    ).toContain("Rust keyword");
    const withFragment = project([
      ["scripts", "dir"],
      ["scripts/.saber", "file"],
      ["scripts/add.saber", "file"],
    ]);
    expect(
      validateAgentNodeInput(withFragment, "scripts", simple()).errors.join(" "),
    ).toContain("Fragment file 'scripts/add.saber' already exists");
  });

  it("rejects duplicate node names for both agent modes", () => {
    const duplicateModel = project([
      ["scripts", "dir"],
      ["scripts/.saber", "file"],
    ]);
    duplicateModel.nodes.push({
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
    expect(() =>
      prepareAgentNode(duplicateModel, "scripts", expanded(), null, null),
    ).toThrow(/already exists/);
    expect(() =>
      prepareAgentNode(duplicateModel, "scripts", simple(), null, null),
    ).toThrow(/already exists/);
  });
});

describe("agent node preparation", () => {
  it("builds expanded catalog, script stub, and .tests while preserving existing entries", () => {
    const model = project([
      ["scripts", "dir"],
      ["scripts/.saber", "file"],
      ["scripts/.tests", "file"],
    ]);
    const prepared = prepareAgentNode(
      model,
      "scripts",
      expanded(),
      JSON.stringify({ nodes: { existing: { language: "python" } } }),
      JSON.stringify({ nodes: { existing: [{ name: "ok", inputs: {}, outputs: {} }] } }),
    );
    expect(prepared.nodeName).toBe("add");
    expect(prepared.scriptPath).toBe("scripts/add.py");
    expect(prepared.catalogPath).toBe("scripts/.saber");
    expect(prepared.fragmentPath).toBeNull();
    expect(prepared.testsPath).toBe("scripts/.tests");
    expect(prepared.scriptContent).toContain("def add(x: int, y: int) -> int:");
    expect(prepared.scriptContent).toContain("NotImplementedError");
    const catalog = JSON.parse(prepared.catalogContent!);
    expect(catalog.nodes.existing).toEqual({ language: "python" });
    expect(catalog.nodes.add.language).toBe("python");
    expect(catalog.nodes.add.inputs).toEqual([
      { name: "x", type: "int" },
      { name: "y", type: "int" },
    ]);
    const tests = JSON.parse(prepared.testsContent);
    expect(tests.nodes.existing).toHaveLength(1);
    expect(tests.nodes.add).toEqual([]);
    expect(agentEditablePaths(prepared)).toEqual(["scripts/add.py", "scripts/.tests"]);
  });

  it("builds simple fragment, script stub and .tests without touching .saber content", () => {
    const model = project([
      ["scripts", "dir"],
      ["scripts/.saber", "file"],
      ["scripts/.tests", "file"],
    ]);
    const prepared = prepareAgentNode(
      model,
      "scripts",
      simple({
        name: "collect",
        language: "rust",
        languageVersion: "1.99",
        prompt: "Collect values into a map.",
      }),
      JSON.stringify({ nodes: { existing: { language: "python" } } }),
      JSON.stringify({ nodes: { existing: [{ name: "ok", inputs: {}, outputs: {} }] } }),
    );
    expect(prepared.scriptPath).toBe("scripts/collect.rs");
    expect(prepared.catalogPath).toBe("scripts/.saber");
    expect(prepared.fragmentPath).toBe("scripts/collect.saber");
    expect(prepared.catalogContent).toBeNull();
    expect(prepared.scriptContent).toContain("pub fn collect() -> () {");
    expect(prepared.scriptContent).toContain("panic!");
    const fragment = JSON.parse(prepared.fragmentContent!);
    expect(fragment).toEqual({
      nodes: {
        collect: {
          kind: "script",
          language: "rust",
          languageVersion: "1.99",
          script: "collect.rs",
          exec: { in: 0, out: 0 },
          inputs: [],
          outputs: [],
        },
      },
    });
    const tests = JSON.parse(prepared.testsContent);
    expect(tests.nodes.existing).toHaveLength(1);
    expect(tests.nodes.collect).toEqual([]);
    expect(agentEditablePaths(prepared)).toEqual([
      "scripts/collect.saber",
      "scripts/collect.rs",
      "scripts/.tests",
    ]);
  });
});

describe("agent prompt composition", () => {
  it("expanded prompt includes managed catalog, contract, and script/tests restrictions", () => {
    const model = project([
      ["scripts", "dir"],
      ["scripts/.saber", "file"],
    ]);
    const input = expanded();
    const prepared = prepareAgentNode(model, "scripts", input, null, null);
    const prompt = composeAgentPrompt({
      projectRoot: "/project",
      directory: "scripts",
      input,
      prepared,
    });
    expect(prompt).toContain("scripts/add.py");
    expect(prompt).toContain("scripts/.tests");
    expect(prompt).toContain("scripts/.saber");
    expect(prompt).toContain("do NOT edit it");
    expect(prompt).toContain("Shell access is disabled");
    expect(prompt).toContain("Inputs: x: int, y: int");
    expect(prompt).toContain("Add x and y.");
    expect(prompt).toContain("ask clarifying questions");
    expect(prompt).not.toContain("Do not ask the user questions");
    expect(prompt).not.toContain("fragment");
  });

  it("simple prompt tells the agent to populate the fragment, script and tests", () => {
    const model = project([
      ["scripts", "dir"],
      ["scripts/.saber", "file"],
    ]);
    const input = simple({
      name: "collect",
      language: "rust",
      languageVersion: "1.99",
      prompt: "Collect ints into a map.",
      autonomous: true,
    });
    const prepared = prepareAgentNode(model, "scripts", input, null, null);
    const prompt = composeAgentPrompt({
      projectRoot: "/project",
      directory: "scripts",
      input,
      prepared,
    });
    expect(prompt).toContain("Node name: collect (fixed — do not rename it)");
    expect(prompt).toContain("scripts/collect.saber");
    expect(prompt).toContain("scripts/collect.rs");
    expect(prompt).toContain("scripts/.tests");
    expect(prompt).toContain("Do NOT edit scripts/.saber");
    expect(prompt).toContain("single-node catalog");
    expect(prompt).toContain("do not rename");
    expect(prompt).toContain("SaberValue");
    expect(prompt).toContain('"type": "panic"');
    expect(prompt).not.toContain("ValueError");
    expect(prompt).toContain("Do not ask the user questions");
    expect(prompt).toContain("Collect ints into a map.");
  });

  it("switches expanded prompt for Rust and error-pin contract", () => {
    const model = project([
      ["scripts", "dir"],
      ["scripts/.saber", "file"],
    ]);
    const rustContract = contract({
      language: "rust",
      scriptFile: "add.rs",
      languageVersion: "1.99",
      execIn: 1,
      execOut: 1,
      errorEnabled: true,
    });
    const input = expanded({
      contract: rustContract,
      prompt: "Handle errors.",
      autonomous: true,
    });
    const prepared = prepareAgentNode(model, "scripts", input, null, null);
    expect(prepared.scriptContent).toContain("pub fn add(x: i64, y: i64) -> i64 {");
    const prompt = composeAgentPrompt({
      projectRoot: "/project",
      directory: "",
      input,
      prepared,
    });
    expect(prompt).toContain("Rust function stub");
    expect(prompt).toContain("SaberValue");
    expect(prompt).toContain("HashMap<String, T>");
    expect(prompt).toContain('"type": "panic"');
    expect(prompt).not.toContain("ValueError");
    expect(prompt).toContain("Error output: error: string");
    expect(prompt).toContain("Node directory: (project root)");
    expect(prompt).toContain("Do not ask the user questions");
  });

  it("summarizes contracts and titles sessions", () => {
    expect(summarizeContract(contract())).toContain("Language: Python 3.14");
    expect(summarizeContract(contract())).toContain("Exec pins: 0 input(s), 0 output(s)");
    expect(summarizeContract(contract())).toContain("Error output: (none)");
    expect(agentSessionTitle(" add ")).toBe("Saber · create node add");
  });
});
