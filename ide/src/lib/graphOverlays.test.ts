import { describe, expect, it } from "vitest";
import {
  EMPTY_OVERLAY_STATE,
  closeOverlayFrom,
  dirtyOverlayDescendants,
  findOverlayIndex,
  pushOverlay,
  setOverlayActiveIndex,
} from "./graphOverlays";

const entry = (graphPath: string) => ({
  graphPath,
  nodeId: `node-${graphPath}`,
  nodeName: graphPath.replace(".excalidraw", ""),
});

describe("graph overlay stack helpers", () => {
  it("pushes entries and activates the new top level", () => {
    let state = pushOverlay(EMPTY_OVERLAY_STATE, entry("child.excalidraw"));
    expect(state.entries.map((item) => item.graphPath)).toEqual(["child.excalidraw"]);
    expect(state.activeIndex).toBe(0);
    state = pushOverlay(state, entry("grandchild.excalidraw"));
    expect(state.entries).toHaveLength(2);
    expect(state.activeIndex).toBe(1);
    expect(findOverlayIndex(state, "grandchild.excalidraw")).toBe(1);
  });

  it("clamps active index and supports focusing the root", () => {
    let state = pushOverlay(EMPTY_OVERLAY_STATE, entry("child.excalidraw"));
    state = setOverlayActiveIndex(state, -1);
    expect(state.activeIndex).toBe(-1);
    state = setOverlayActiveIndex(state, 99);
    expect(state.activeIndex).toBe(0);
    expect(setOverlayActiveIndex(state, 0)).toBe(state);
  });

  it("closes a level and all deeper levels", () => {
    let state = pushOverlay(EMPTY_OVERLAY_STATE, entry("a.excalidraw"));
    state = pushOverlay(state, entry("b.excalidraw"));
    state = pushOverlay(state, entry("c.excalidraw"));
    const closed = closeOverlayFrom(state, 1);
    expect(closed.entries.map((item) => item.graphPath)).toEqual(["a.excalidraw"]);
    expect(closed.activeIndex).toBe(0);
    expect(closeOverlayFrom(closed, 0)).toEqual(EMPTY_OVERLAY_STATE);
  });

  it("reports dirty descendants below the graph being run", () => {
    let state = pushOverlay(EMPTY_OVERLAY_STATE, entry("a.excalidraw"));
    state = pushOverlay(state, entry("b.excalidraw"));
    state = pushOverlay(state, entry("c.excalidraw"));
    const dirty = {
      "a.excalidraw": true,
      "b.excalidraw": true,
      "c.excalidraw": true,
    };
    expect(dirtyOverlayDescendants(state, "root.excalidraw", dirty)).toEqual([
      "a.excalidraw",
      "b.excalidraw",
      "c.excalidraw",
    ]);
    expect(dirtyOverlayDescendants(state, "a.excalidraw", dirty)).toEqual([
      "b.excalidraw",
      "c.excalidraw",
    ]);
    expect(dirtyOverlayDescendants(state, "b.excalidraw", dirty)).toEqual([
      "c.excalidraw",
    ]);
    expect(dirtyOverlayDescendants(state, "c.excalidraw", dirty)).toEqual([]);
  });
});
