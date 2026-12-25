import { beforeEach, describe, expect, it, vi } from "vitest";
import {
  DEFAULT_OVERLAY_INSET,
  OVERLAY_INSET_STORAGE_KEY,
  normalizeOverlayInset,
  readOverlayInset,
  writeOverlayInset,
} from "./overlaySettings";

describe("graph overlay inset setting", () => {
  beforeEach(() => {
    const store = new Map<string, string>();
    vi.stubGlobal("localStorage", {
      getItem: (key: string) => store.get(key) ?? null,
      setItem: (key: string, value: string) => store.set(key, value),
      removeItem: (key: string) => store.delete(key),
      clear: () => store.clear(),
    });
  });

  it("defaults and clamps values", () => {
    expect(readOverlayInset()).toBe(DEFAULT_OVERLAY_INSET);
    expect(normalizeOverlayInset(-5)).toBe(0);
    expect(normalizeOverlayInset(999)).toBe(200);
    expect(normalizeOverlayInset("48")).toBe(48);
    expect(normalizeOverlayInset("nope")).toBe(DEFAULT_OVERLAY_INSET);
  });

  it("persists and reads the inset", () => {
    writeOverlayInset(64);
    expect(localStorage.getItem(OVERLAY_INSET_STORAGE_KEY)).toBe("64");
    expect(readOverlayInset()).toBe(64);
  });
});
