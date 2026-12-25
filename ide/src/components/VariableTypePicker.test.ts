// @vitest-environment jsdom
import { cleanup, fireEvent, render, screen } from "@testing-library/svelte";
import { afterEach, describe, expect, it, vi } from "vitest";
import VariableTypePicker from "./VariableTypePicker.svelte";

afterEach(() => cleanup());

describe("VariableTypePicker", () => {
  it("searches and selects a canonical type", async () => {
    const onChange = vi.fn();
    render(VariableTypePicker, {
      mode: "canonical",
      value: "int",
      ariaLabel: "Test type",
      onChange,
    });
    await fireEvent.click(screen.getByLabelText("Test type"));
    await fireEvent.input(screen.getByLabelText("Search types"), {
      target: { value: "queue" },
    });
    await fireEvent.click(screen.getByRole("option", { name: /queue/ }));
    expect(onChange).toHaveBeenCalledWith("queue");
  });

  it("edits nested canonical container element types", async () => {
    const onChange = vi.fn();
    render(VariableTypePicker, {
      mode: "canonical",
      value: "list<int>",
      ariaLabel: "Test type",
      onChange,
    });
    await fireEvent.click(screen.getByLabelText("Test type inner type"));
    await fireEvent.input(screen.getByLabelText("Search types"), {
      target: { value: "string" },
    });
    await fireEvent.click(screen.getByRole("option", { name: /^string/ }));
    expect(onChange).toHaveBeenCalledWith("list<string>");
  });

  it("can hide resource types for node pin pickers", async () => {
    render(VariableTypePicker, {
      mode: "canonical",
      value: "int",
      ariaLabel: "Pin type",
      allowResource: false,
      onChange: vi.fn(),
    });
    await fireEvent.click(screen.getByLabelText("Pin type"));
    expect(screen.queryByRole("option", { name: /queue/ })).toBeNull();
    expect(screen.getByRole("option", { name: /^list<T>/ })).toBeTruthy();
  });

  it("builds and edits Rust container types", async () => {
    const onChange = vi.fn();
    render(VariableTypePicker, {
      mode: "rust",
      value: "i32",
      ariaLabel: "Rust type",
      onChange,
    });
    await fireEvent.click(screen.getByLabelText("Rust type"));
    await fireEvent.input(screen.getByLabelText("Search types"), {
      target: { value: "Vec" },
    });
    await fireEvent.click(screen.getByRole("option", { name: /^Vec<T>/ }));
    expect(onChange).toHaveBeenCalledWith("Vec<i32>");
  });
});
