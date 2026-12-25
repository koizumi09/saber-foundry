// @vitest-environment jsdom
import { cleanup, fireEvent, render, screen, waitFor } from "@testing-library/svelte";
import { afterEach, describe, expect, it, vi } from "vitest";
import CreateNodeDialog from "./CreateNodeDialog.svelte";
import EditNodeDialog from "./EditNodeDialog.svelte";
import type { NodeDefinition, ProjectModel } from "../lib/types";

vi.mock("../lib/tauri", async () => {
  const actual = await vi.importActual<typeof import("../lib/tauri")>("../lib/tauri");
  return {
    ...actual,
    detectPythonVersion: vi.fn(async () => "3.14"),
    detectRustVersion: vi.fn(async () => "1.85"),
  };
});

afterEach(() => cleanup());

function project(): ProjectModel {
  return {
    root: "/project",
    entries: [
      { relativePath: "nodes", name: "nodes", kind: "dir" },
      { relativePath: "nodes/add_one.py", name: "add_one.py", kind: "file" },
      { relativePath: "nodes/.saber", name: ".saber", kind: "file" },
    ],
    nodes: [],
    builtins: [],
    catalogIssues: [],
    graphFiles: [],
    testSuites: [],
  };
}

function definition(): NodeDefinition {
  return {
    name: "add_one",
    kind: "script",
    language: "python",
    languageVersion: "3.14",
    script: "nodes/add_one.py",
    graph: null,
    exec: { in: 1, out: 1 },
    inputs: [{ name: "x", type: "int" }],
    outputs: [{ name: "result", type: "int" }],
    error: null,
    catalogPath: "nodes/.saber",
    directory: "nodes",
    issues: [],
  };
}

async function chooseType(label: string, search: string, option: RegExp): Promise<void> {
  await fireEvent.click(screen.getByLabelText(label));
  await fireEvent.input(screen.getByLabelText("Search types"), {
    target: { value: search },
  });
  await fireEvent.click(screen.getByRole("option", { name: option }));
}

describe("node contract pin type pickers", () => {
  it("uses the searchable type picker for new node inputs and outputs", async () => {
    render(CreateNodeDialog, {
      project: project(),
      directory: "nodes",
      onClose: vi.fn(),
      onCreated: vi.fn(),
    });
    await fireEvent.click(screen.getByLabelText("Build node with Agent"));

    await waitFor(() => expect(screen.getByLabelText("Input 1 type")).toBeTruthy());
    expect(screen.queryByPlaceholderText("type")).toBeNull();

    await fireEvent.click(screen.getByLabelText("Input 1 type"));
    expect(screen.queryByRole("option", { name: /queue/ })).toBeNull();
    await fireEvent.click(screen.getByLabelText("Input 1 type"));
    await chooseType("Input 1 type", "string", /^string/);
    expect(screen.getByLabelText("Input 1 type").textContent).toContain("string");

    await chooseType("Output 1 type", "list", /^list<T>/);
    expect(screen.getByLabelText("Output 1 type").textContent).toContain("list");
    expect(screen.getByLabelText("Output 1 type inner type").textContent).toContain("int");
  });

  it("uses the same type picker when editing an existing node contract", async () => {
    render(EditNodeDialog, {
      project: project(),
      definition: definition(),
      onClose: vi.fn(),
      onSaved: vi.fn(),
    });
    await waitFor(() => expect(screen.getByLabelText("Input 1 type")).toBeTruthy());

    await chooseType("Input 1 type", "bool", /^bool/);
    expect(screen.getByLabelText("Input 1 type").textContent).toContain("bool");

    await chooseType("Output 1 type", "map", /^map<string, T>/);
    expect(screen.getByLabelText("Output 1 type").textContent).toContain("map");
    expect(screen.getByLabelText("Output 1 type inner type").textContent).toContain("int");
  });
});
