import { beforeEach, describe, expect, it, vi } from "vitest";
import {
  SKIP_DIRTY_OVERLAY_RUN_WARNING_KEY,
  readSkipDirtyOverlayRunWarning,
  writeSkipDirtyOverlayRunWarning,
} from "./runSettings";

describe("dirty overlay run warning setting", () => {
  beforeEach(() => {
    const store = new Map<string, string>();
    vi.stubGlobal("localStorage", {
      getItem: (key: string) => store.get(key) ?? null,
      setItem: (key: string, value: string) => store.set(key, value),
      removeItem: (key: string) => store.delete(key),
      clear: () => store.clear(),
    });
  });

  it("defaults to showing the warning and persists opt-out", () => {
    expect(readSkipDirtyOverlayRunWarning()).toBe(false);
    writeSkipDirtyOverlayRunWarning(true);
    expect(localStorage.getItem(SKIP_DIRTY_OVERLAY_RUN_WARNING_KEY)).toBe("true");
    expect(readSkipDirtyOverlayRunWarning()).toBe(true);
    writeSkipDirtyOverlayRunWarning(false);
    expect(readSkipDirtyOverlayRunWarning()).toBe(false);
  });
});
