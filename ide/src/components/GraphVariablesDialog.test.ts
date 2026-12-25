// @vitest-environment jsdom
import { cleanup, fireEvent, render, screen, waitFor } from "@testing-library/svelte";
import { afterEach, describe, expect, it, vi } from "vitest";
import GraphVariablesDialog from "./GraphVariablesDialog.svelte";
import type {
  GraphVariableDef,
  GraphVariablePatch,
  NewGraphVariableInput,
} from "../lib/graphVars";

afterEach(() => cleanup());

function queueVariable(overrides: Partial<GraphVariableDef> = {}): GraphVariableDef {
  return {
    id: "v1",
    name: "jobs",
    type: "queue",
    scope: "agnostic",
    language: null,
    declaredType: null,
    kind: "queue",
    capacity: 8,
    onFull: "error",
    initialValue: null,
    ...overrides,
  };
}

function renderDialog(overrides: {
  variables?: GraphVariableDef[];
  issues?: Array<{ code: string; severity: "error" | "warning"; message: string }>;
  referenceCounts?: Record<string, number>;
  onRename?: (id: string, name: string) => Promise<void>;
  onUpdate?: (id: string, patch: GraphVariablePatch) => Promise<void>;
  onCreate?: (input: NewGraphVariableInput) => Promise<void>;
  onDelete?: (id: string) => Promise<void>;
} = {}) {
  const callbacks = {
    onRename: overrides.onRename ?? vi.fn(async () => {}),
    onUpdate: overrides.onUpdate ?? vi.fn(async () => {}),
    onCreate: overrides.onCreate ?? vi.fn(async () => {}),
    onDelete: overrides.onDelete ?? vi.fn(async () => {}),
    onClose: vi.fn(),
  };
  render(GraphVariablesDialog, {
    variables: overrides.variables ?? [],
    issues: overrides.issues ?? [],
    referenceCounts: overrides.referenceCounts ?? {},
    ...callbacks,
  });
  return callbacks;
}

describe("GraphVariablesDialog", () => {
  it("creates a queue variable with capacity and onFull", async () => {
    const callbacks = renderDialog();
    await fireEvent.input(screen.getByLabelText("New graph variable name"), {
      target: { value: "jobs" },
    });
    await fireEvent.click(screen.getByLabelText("New variable type"));
    await fireEvent.input(screen.getByLabelText("Search types"), {
      target: { value: "queue" },
    });
    await fireEvent.click(screen.getByRole("option", { name: /queue/ }));
    await fireEvent.input(screen.getByLabelText("New queue capacity"), {
      target: { value: "8" },
    });
    await fireEvent.change(screen.getByLabelText("New queue on full"), {
      target: { value: "wait" },
    });
    await fireEvent.click(screen.getByRole("button", { name: "Add" }));
    await waitFor(() =>
      expect(callbacks.onCreate).toHaveBeenCalledWith({
        name: "jobs",
        scope: "agnostic",
        language: null,
        type: "queue",
        initialValue: null,
        capacity: 8,
        onFull: "wait",
      }),
    );
  });

  it("creates Python and Rust language-specific variables", async () => {
    const callbacks = renderDialog();
    await fireEvent.change(screen.getByLabelText("New variable category"), {
      target: { value: "python" },
    });
    await fireEvent.input(screen.getByLabelText("New graph variable name"), {
      target: { value: "py_state" },
    });
    await fireEvent.input(screen.getByLabelText("New variable initial value"), {
      target: { value: '{"count": 2}' },
    });
    expect(screen.getByLabelText("Inferred Python type").textContent).toContain(
      "map<string, int>",
    );
    await fireEvent.click(screen.getByRole("button", { name: "Add" }));
    await waitFor(() =>
      expect(callbacks.onCreate).toHaveBeenCalledWith({
        name: "py_state",
        scope: "language",
        language: "python",
        type: undefined,
        initialValue: { count: 2 },
        capacity: 64,
        onFull: "error",
      }),
    );

    await fireEvent.change(screen.getByLabelText("New variable category"), {
      target: { value: "rust" },
    });
    await fireEvent.input(screen.getByLabelText("New graph variable name"), {
      target: { value: "rs_state" },
    });
    await fireEvent.click(screen.getByLabelText("New variable type"));
    await fireEvent.input(screen.getByLabelText("Search types"), {
      target: { value: "i64" },
    });
    await fireEvent.click(screen.getByRole("option", { name: /^i64/ }));
    await fireEvent.input(screen.getByLabelText("New variable initial value"), {
      target: { value: "7" },
    });
    await fireEvent.click(screen.getByRole("button", { name: "Add" }));
    await waitFor(() =>
      expect(callbacks.onCreate).toHaveBeenCalledWith({
        name: "rs_state",
        scope: "language",
        language: "rust",
        type: "i64",
        initialValue: 7,
        capacity: 64,
        onFull: "error",
      }),
    );
  });

  it("renames variables and updates queue settings and value initializers", async () => {
    const jobs = queueVariable();
    const count = queueVariable({
      id: "v2",
      name: "count",
      type: "int",
      kind: "value",
      capacity: 64,
      initialValue: 1,
    });
    const callbacks = renderDialog({ variables: [jobs, count] });
    await fireEvent.change(screen.getByLabelText("Variable name jobs"), {
      target: { value: "work" },
    });
    await waitFor(() =>
      expect(callbacks.onRename).toHaveBeenCalledWith("v1", "work"),
    );
    await fireEvent.change(screen.getByLabelText("Queue capacity jobs"), {
      target: { value: "16" },
    });
    await waitFor(() =>
      expect(callbacks.onUpdate).toHaveBeenCalledWith("v1", { capacity: 16 }),
    );
    await fireEvent.change(screen.getByLabelText("Queue capacity jobs"), {
      target: { value: "0" },
    });
    expect(await screen.findByText("Queue capacity must be a positive integer.")).toBeTruthy();
    await fireEvent.change(screen.getByLabelText("On full jobs"), {
      target: { value: "wait" },
    });
    await waitFor(() =>
      expect(callbacks.onUpdate).toHaveBeenCalledWith("v1", { onFull: "wait" }),
    );
    await fireEvent.change(screen.getByLabelText("Initial value count"), {
      target: { value: "42" },
    });
    await waitFor(() =>
      expect(callbacks.onUpdate).toHaveBeenCalledWith("v2", { initialValue: 42 }),
    );
    await fireEvent.click(screen.getByLabelText("Variable type count"));
    await fireEvent.input(screen.getByLabelText("Search types"), {
      target: { value: "string" },
    });
    await fireEvent.click(screen.getByRole("option", { name: /^string/ }));
    await waitFor(() =>
      expect(callbacks.onUpdate).toHaveBeenCalledWith("v2", { type: "string" }),
    );
  });

  it("edits Python initial values and Rust declared types", async () => {
    const py = queueVariable({
      id: "v1",
      name: "py_state",
      type: "int",
      scope: "language",
      language: "python",
      kind: "value",
      capacity: 64,
      initialValue: 1,
    });
    const rs = queueVariable({
      id: "v2",
      name: "rs_state",
      type: "int",
      scope: "language",
      language: "rust",
      declaredType: "i32",
      kind: "value",
      capacity: 64,
      initialValue: 1,
    });
    const callbacks = renderDialog({ variables: [py, rs] });
    expect(screen.getByText("int (inferred)")).toBeTruthy();
    await fireEvent.change(screen.getByLabelText("Initial value py_state"), {
      target: { value: '"now"' },
    });
    await waitFor(() =>
      expect(callbacks.onUpdate).toHaveBeenCalledWith("v1", { initialValue: "now" }),
    );
    await fireEvent.click(screen.getByLabelText("Rust type rs_state"));
    await fireEvent.input(screen.getByLabelText("Search types"), {
      target: { value: "i64" },
    });
    await fireEvent.click(screen.getByRole("option", { name: /^i64/ }));
    await waitFor(() =>
      expect(callbacks.onUpdate).toHaveBeenCalledWith("v2", { declaredType: "i64" }),
    );
  });

  it("blocks deleting referenced variables and deletes unreferenced ones", async () => {
    const variables: GraphVariableDef[] = [
      queueVariable(),
      queueVariable({ id: "v2", name: "spare", capacity: 2, onFull: "wait" }),
    ];
    const callbacks = renderDialog({ variables, referenceCounts: { jobs: 2 } });
    const deleteJobs = screen.getByLabelText("Delete variable jobs") as HTMLButtonElement;
    expect(deleteJobs.disabled).toBe(true);
    await fireEvent.click(screen.getByLabelText("Delete variable spare"));
    await waitFor(() => expect(callbacks.onDelete).toHaveBeenCalledWith("v2"));
    expect(callbacks.onDelete).not.toHaveBeenCalledWith("v1");
  });

  it("shows sidecar parse issues", () => {
    renderDialog({
      issues: [
        {
          code: "vars-invalid",
          severity: "error",
          message: "flow.vars: invalid graph variables JSON",
        },
      ],
    });
    expect(screen.getByText("vars-invalid")).toBeTruthy();
    expect(screen.getByText(/invalid graph variables JSON/)).toBeTruthy();
  });
});
