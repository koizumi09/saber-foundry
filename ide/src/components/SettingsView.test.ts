// @vitest-environment jsdom
import { cleanup, fireEvent, render, screen } from "@testing-library/svelte";
import { afterEach, describe, expect, it, vi } from "vitest";

vi.mock("../lib/tauri", () => ({
  testOpenCodeConnection: vi.fn(),
}));

import SettingsView from "./SettingsView.svelte";
import { defaultKeybindings } from "../lib/keybindings";

function renderSettings(overrides: Record<string, unknown> = {}) {
  const onThemeChange = vi.fn();
  const onThemeModeChange = vi.fn();
  render(SettingsView, {
    bindings: defaultKeybindings(),
    onBindingsChange: vi.fn(),
    edgeStyle: "curved",
    onEdgeStyleChange: vi.fn(),
    overlayInset: 32,
    onOverlayInsetChange: vi.fn(),
    theme: "saber",
    themeMode: "dark",
    onThemeChange,
    onThemeModeChange,
    onClose: vi.fn(),
    ...overrides,
  });
  return { onThemeChange, onThemeModeChange };
}

afterEach(() => cleanup());

describe("SettingsView appearance", () => {
  it("renders theme choices including Tokyo Night and emits changes", async () => {
    const { onThemeChange, onThemeModeChange } = renderSettings();
    await fireEvent.click(screen.getByRole("button", { name: /Tokyo Night/ }));
    expect(onThemeChange).toHaveBeenCalledWith("tokyo-night");
    await fireEvent.click(screen.getByRole("button", { name: "Light" }));
    expect(onThemeModeChange).toHaveBeenCalledWith("light");
  });

  it("marks the active theme and mode as pressed", () => {
    renderSettings({ theme: "nord", themeMode: "light" });
    expect(screen.getByRole("button", { name: "Light" }).getAttribute("aria-pressed")).toBe("true");
    expect(screen.getByRole("button", { name: "Dark" }).getAttribute("aria-pressed")).toBe("false");
    expect(screen.getByRole("button", { name: /Nord/ }).getAttribute("aria-pressed")).toBe("true");
  });

  it("keeps the close button accessible with an icon", async () => {
    const onClose = vi.fn();
    renderSettings({ onClose });
    await fireEvent.click(screen.getByRole("button", { name: "Close settings" }));
    expect(onClose).toHaveBeenCalled();
  });
});
