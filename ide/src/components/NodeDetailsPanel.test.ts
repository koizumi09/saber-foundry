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
    onUpdateVariableName: vi.fn(),
    onOpenVariables: vi.fn(),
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
          { id: "v1", name: "jobs", type: "queue", capacity: 8, onFull: "wait" },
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
});
