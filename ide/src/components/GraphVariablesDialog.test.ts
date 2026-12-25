// @vitest-environment jsdom
import { cleanup, fireEvent, render, screen, waitFor } from "@testing-library/svelte";
import { afterEach, describe, expect, it, vi } from "vitest";
import GraphVariablesDialog from "./GraphVariablesDialog.svelte";
import type { GraphVariableDef } from "../lib/graphVars";

afterEach(() => cleanup());

function renderDialog(overrides: {
  variables?: GraphVariableDef[];
  issues?: Array<{ code: string; severity: "error" | "warning"; message: string }>;
  referenceCounts?: Record<string, number>;
  onRename?: (id: string, name: string) => Promise<void>;
  onUpdate?: (id: string, patch: Partial<Pick<GraphVariableDef, "capacity" | "onFull">>) => Promise<void>;
  onCreate?: (name: string, capacity: number, onFull: "error" | "wait") => Promise<void>;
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
    await fireEvent.input(screen.getByLabelText("New queue capacity"), {
      target: { value: "8" },
    });
    await fireEvent.change(screen.getByLabelText("New queue on full"), {
      target: { value: "wait" },
    });
    await fireEvent.click(screen.getByRole("button", { name: "Add" }));
    await waitFor(() =>
      expect(callbacks.onCreate).toHaveBeenCalledWith("jobs", 8, "wait"),
    );
  });

  it("renames variables and updates capacity/onFull", async () => {
    const variable: GraphVariableDef = {
      id: "v1",
      name: "jobs",
      type: "queue",
      capacity: 8,
      onFull: "error",
    };
    const callbacks = renderDialog({ variables: [variable] });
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
  });

  it("blocks deleting referenced variables and deletes unreferenced ones", async () => {
    const variables: GraphVariableDef[] = [
      { id: "v1", name: "jobs", type: "queue", capacity: 8, onFull: "error" },
      { id: "v2", name: "spare", type: "queue", capacity: 2, onFull: "wait" },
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
