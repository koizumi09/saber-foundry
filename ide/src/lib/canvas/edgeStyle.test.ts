import { beforeEach, describe, expect, it, vi } from "vitest";
import {
  EDGE_STYLE_STORAGE_KEY,
  normalizeEdgeStyle,
  readEdgeStyle,
  writeEdgeStyle,
} from "./edgeStyle";

describe("canvas edge style setting", () => {
  beforeEach(() => {
    const store = new Map<string, string>();
    vi.stubGlobal("localStorage", {
      getItem: (key: string) => store.get(key) ?? null,
      setItem: (key: string, value: string) => store.set(key, value),
      removeItem: (key: string) => store.delete(key),
      clear: () => store.clear(),
    });
  });

  it("defaults to curved when nothing is stored", () => {
    expect(readEdgeStyle()).toBe("curved");
  });

  it("normalizes stored values to curved or orthogonal", () => {
    expect(normalizeEdgeStyle("orthogonal")).toBe("orthogonal");
    expect(normalizeEdgeStyle("curved")).toBe("curved");
    expect(normalizeEdgeStyle("diagonal")).toBe("curved");
    expect(normalizeEdgeStyle(null)).toBe("curved");
  });

  it("persists and reads the selected style", () => {
    writeEdgeStyle("orthogonal");
    expect(localStorage.getItem(EDGE_STYLE_STORAGE_KEY)).toBe("orthogonal");
    expect(readEdgeStyle()).toBe("orthogonal");
    writeEdgeStyle("curved");
    expect(readEdgeStyle()).toBe("curved");
  });
});
