// @vitest-environment jsdom
import { cleanup, fireEvent, render, screen, waitFor } from "@testing-library/svelte";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";

const createProjectDirectory = vi.fn();
const openDialog = vi.fn();

vi.mock("../lib/tauri", () => ({
  createProjectDirectory: (...args: unknown[]) => createProjectDirectory(...args),
}));
vi.mock("@tauri-apps/plugin-dialog", () => ({
  open: (...args: unknown[]) => openDialog(...args),
}));

import NewProjectDialog from "./NewProjectDialog.svelte";

beforeEach(() => {
  createProjectDirectory.mockReset();
  openDialog.mockReset();
});
afterEach(() => cleanup());

describe("NewProjectDialog", () => {
  it("selects a location, previews the path, and creates the project folder", async () => {
    openDialog.mockResolvedValue("/home/me/work");
    createProjectDirectory.mockResolvedValue("/home/me/work/demo");
    const onCreated = vi.fn(async () => {});
    const onClose = vi.fn();
    render(NewProjectDialog, { onCreated, onClose });

    expect(
      (screen.getByRole("button", { name: "Create Project" }) as HTMLButtonElement).disabled,
    ).toBe(true);
    await fireEvent.click(screen.getByRole("button", { name: "Browse…" }));
    await waitFor(() =>
      expect((screen.getByLabelText("Project location") as HTMLInputElement).value).toBe(
        "/home/me/work",
      ),
    );
    await fireEvent.input(screen.getByLabelText("Project folder name"), {
      target: { value: "demo" },
    });
    expect(await screen.findByText("/home/me/work/demo")).toBeTruthy();
    await fireEvent.click(screen.getByRole("button", { name: "Create Project" }));
    await waitFor(() =>
      expect(createProjectDirectory).toHaveBeenCalledWith("/home/me/work", "demo"),
    );
    expect(onCreated).toHaveBeenCalledWith("/home/me/work/demo");
    await waitFor(() => expect(onClose).toHaveBeenCalled());
  });

  it("shows backend creation errors", async () => {
    createProjectDirectory.mockRejectedValue(new Error("directory already exists"));
    const onCreated = vi.fn();
    render(NewProjectDialog, { onCreated, onClose: vi.fn() });
    await fireEvent.input(screen.getByLabelText("Project location"), {
      target: { value: "/home/me/work" },
    });
    await fireEvent.input(screen.getByLabelText("Project folder name"), {
      target: { value: "existing" },
    });
    await fireEvent.click(screen.getByRole("button", { name: "Create Project" }));
    expect(await screen.findByText("directory already exists")).toBeTruthy();
    expect(onCreated).not.toHaveBeenCalled();
  });
});
