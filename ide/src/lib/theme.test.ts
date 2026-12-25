// @vitest-environment jsdom
import { beforeEach, describe, expect, it, vi } from "vitest";
import {
  DEFAULT_THEME,
  DEFAULT_THEME_MODE,
  THEME_MODE_STORAGE_KEY,
  THEME_OPTIONS,
  THEME_STORAGE_KEY,
  applyTheme,
  normalizeThemeId,
  normalizeThemeMode,
  readThemeSettings,
  writeThemeSettings,
} from "./theme";

describe("appearance theme settings", () => {
  beforeEach(() => {
    const store = new Map<string, string>();
    vi.stubGlobal("localStorage", {
      getItem: (key: string) => store.get(key) ?? null,
      setItem: (key: string, value: string) => store.set(key, value),
      removeItem: (key: string) => store.delete(key),
      clear: () => store.clear(),
    });
    document.documentElement.removeAttribute("data-theme");
    document.documentElement.removeAttribute("data-mode");
  });

  it("includes Tokyo Night and other common themes", () => {
    const ids = THEME_OPTIONS.map((option) => option.id);
    expect(ids).toContain("tokyo-night");
    expect(ids).toContain("dracula");
    expect(ids).toContain("nord");
    expect(ids).toContain("catppuccin");
    expect(ids.length).toBeGreaterThanOrEqual(8);
  });

  it("defaults and normalizes invalid values", () => {
    expect(normalizeThemeId("bogus")).toBe(DEFAULT_THEME);
    expect(normalizeThemeId("tokyo-night")).toBe("tokyo-night");
    expect(normalizeThemeMode("sepia")).toBe(DEFAULT_THEME_MODE);
    expect(normalizeThemeMode("light")).toBe("light");
    expect(readThemeSettings()).toEqual({ theme: DEFAULT_THEME, mode: DEFAULT_THEME_MODE });
  });

  it("persists theme and mode", () => {
    writeThemeSettings("tokyo-night", "light");
    expect(localStorage.getItem(THEME_STORAGE_KEY)).toBe("tokyo-night");
    expect(localStorage.getItem(THEME_MODE_STORAGE_KEY)).toBe("light");
    expect(readThemeSettings()).toEqual({ theme: "tokyo-night", mode: "light" });
  });

  it("applies data attributes to the document root", () => {
    applyTheme("gruvbox", "light");
    expect(document.documentElement.dataset.theme).toBe("gruvbox");
    expect(document.documentElement.dataset.mode).toBe("light");
  });
});
