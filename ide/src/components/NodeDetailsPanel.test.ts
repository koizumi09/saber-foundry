// @vitest-environment jsdom
import { cleanup, fireEvent, render, screen } from "@testing-library/svelte";
import { afterEach, describe, expect, it, vi } from "vitest";
import NodeDetailsPanel from "./NodeDetailsPanel.svelte";
import { BUILTIN_NODES } from "../lib/catalog";
import { createNodeFromDefinition } from "../lib/canvas/layout";

afterEach(() => cleanup());

function panelProps(overrides: Record<string, unknown> = {}) {
  return {
    canvas: null,
    diagnostics: [],
    onFocusDiagnostic: vi.fn(),
    docstring: null,
    docstringLoading: false,
    testSuite: null,
    testReport: null,
    testRunning: false,
    onRunTests: vi.fn(),
    onSaveTests: vi.fn(async () => {}),
    onClose: vi.fn(),
    onAddStartInput: vi.fn(),
    onUpdateStartInput: vi.fn(),
    onRemoveStartInput: vi.fn(),
    onAddReturnOutput: vi.fn(),
    onUpdateReturnOutput: vi.fn(),
    onRemoveReturnOutput: vi.fn(),
    onAddExecPin: vi.fn(),
    onRemoveExecPin: vi.fn(),
    onUpdateEventName: vi.fn(),
    onUpdateEventMode: vi.fn(),
    graphVariables: [],
    graphSignals: [],
    onUpdateVariableName: vi.fn(),
    onOpenVariables: vi.fn(),
    onEditGraphInPlace: vi.fn(),
    onUpdateSignalId: vi.fn(),
    onUpdateExposeReference: vi.fn(),
    onUpdateCallableFrozen: vi.fn(),
    onAddDataOutputPin: vi.fn(),
    onRemoveDataOutputPin: vi.fn(),
    onUpdateDataOutputPinLabel: vi.fn(),
    ...overrides,
  };
}

describe("NodeDetailsPanel", () => {
  it("edits break_tuple output labels", async () => {
    const definition = BUILTIN_NODES.find((node) => node.name === "break_tuple")!;
    const canvas = createNodeFromDefinition(definition, 0, 0);
    const firstOutput = canvas.pins.find(
      (pin) => pin.kind === "data" && pin.side === "output",
    )!;
    const onUpdateDataOutputPinLabel = vi.fn();
    render(
      NodeDetailsPanel,
      panelProps({
        canvas,
        onUpdateDataOutputPinLabel,
      }),
    );
    const input = screen.getByLabelText("Tuple output label 1");
    await fireEvent.change(input, { target: { value: "order_id" } });
    expect(onUpdateDataOutputPinLabel).toHaveBeenCalledWith(
      firstOutput.id,
      "order_id",
    );
  });

  it("selects declared signal ids while displaying their names", async () => {
    const definition = BUILTIN_NODES.find((node) => node.name === "emit")!;
    const canvas = createNodeFromDefinition(definition, 0, 0);
    const onUpdateSignalId = vi.fn();
    render(
      NodeDetailsPanel,
      panelProps({
        canvas,
        graphSignals: [
          {
            id: "sig-order",
            name: "order_ready",
            passthrough: false,
            outputs: [{ name: "order", type: "int" }],
          },
        ],
        onUpdateSignalId,
      }),
    );
    const select = screen.getByLabelText("Signal");
    await fireEvent.change(select, { target: { value: "sig-order" } });
    expect(onUpdateSignalId).toHaveBeenCalledWith("sig-order");
    expect(screen.getByText(/order_ready/)).toBeTruthy();
  });

  it("opens graph variables manager from a var node and lists queue options", async () => {
    const definition = BUILTIN_NODES.find((node) => node.name === "var")!;
    const canvas = {
      ...createNodeFromDefinition(definition, 0, 0),
      variableName: "jobs",
    };
    const onOpenVariables = vi.fn();
    render(
      NodeDetailsPanel,
      panelProps({
        canvas,
        graphVariables: [
          {
            id: "v1",
            name: "jobs",
            type: "queue",
            scope: "agnostic",
            language: null,
            declaredType: null,
            kind: "queue",
            capacity: 8,
            onFull: "wait",
            initialValue: null,
          },
        ],
        onOpenVariables,
      }),
    );
    expect(screen.getByText(/on full: wait/)).toBeTruthy();
    await fireEvent.click(
      screen.getByRole("button", { name: "Manage graph variables…" }),
    );
    expect(onOpenVariables).toHaveBeenCalled();
  });

  it("shows value variable types and var_set configuration", async () => {
    const definition = BUILTIN_NODES.find((node) => node.name === "var_set")!;
    const canvas = {
      ...createNodeFromDefinition(definition, 0, 0),
      variableName: "count",
    };
    const onUpdateVariableName = vi.fn();
    render(
      NodeDetailsPanel,
      panelProps({
        canvas,
        graphVariables: [
          {
            id: "v1",
            name: "count",
            type: "int",
            scope: "agnostic",
            language: null,
            declaredType: null,
            kind: "value",
            capacity: 64,
            onFull: "error",
            initialValue: 0,
          },
          {
            id: "v2",
            name: "rs_state",
            type: "int",
            scope: "language",
            language: "rust",
            declaredType: "i32",
            kind: "value",
            capacity: 64,
            onFull: "error",
            initialValue: 0,
          },
        ],
        onUpdateVariableName,
      }),
    );
    expect(screen.getByText(/Sets the selected value variable/)).toBeTruthy();
    expect(screen.getByText(/rs_state \(rust, i32 → int\)/)).toBeTruthy();
    await fireEvent.change(screen.getByLabelText("Graph variable"), {
      target: { value: "rs_state" },
    });
    expect(onUpdateVariableName).toHaveBeenCalledWith("rs_state");
  });
});
