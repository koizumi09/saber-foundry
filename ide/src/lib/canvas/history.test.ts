import { describe, expect, it } from "vitest";
import { SnapshotHistory } from "./history";

interface Doc {
  value: number;
}

const keyOf = (doc: Doc) => String(doc.value);

describe("SnapshotHistory", () => {
  it("supports undo and redo across snapshots", () => {
    let now = 0;
    const history = new SnapshotHistory<Doc>({ value: 0 }, { keyOf, now: () => now });
    expect(history.isDirty).toBe(false);
    expect(history.checkpoint({ value: 1 })).toBe(true);
    expect(history.checkpoint({ value: 2 })).toBe(true);
    expect(history.isDirty).toBe(true);
    expect(history.canUndo).toBe(true);
    expect(history.canRedo).toBe(false);
    expect(history.undo()).toEqual({ value: 1 });
    expect(history.canRedo).toBe(true);
    expect(history.undo()).toEqual({ value: 0 });
    expect(history.isDirty).toBe(false);
    expect(history.undo()).toBeNull();
    expect(history.redo()).toEqual({ value: 1 });
    expect(history.undo()).toEqual({ value: 0 });
    history.checkpoint({ value: 5 });
    expect(history.canRedo).toBe(false);
  });

  it("ignores checkpoints that do not change state", () => {
    const history = new SnapshotHistory<Doc>({ value: 0 }, { keyOf });
    expect(history.checkpoint({ value: 0 })).toBe(false);
    expect(history.canUndo).toBe(false);
  });

  it("coalesces edits sharing a coalesce key inside the window", () => {
    let now = 0;
    const history = new SnapshotHistory<Doc>({ value: 0 }, { keyOf, now: () => now, mergeWindowMs: 500 });
    history.checkpoint({ value: 1 }, { coalesceKey: "text:a" });
    now = 100;
    history.checkpoint({ value: 2 }, { coalesceKey: "text:a" });
    now = 200;
    history.checkpoint({ value: 3 }, { coalesceKey: "text:b" });
    now = 300;
    history.checkpoint({ value: 4 }, { coalesceKey: "text:b" });
    expect(history.undo()).toEqual({ value: 2 });
    expect(history.undo()).toEqual({ value: 0 });
  });

  it("stops coalescing after the window or a different key", () => {
    let now = 0;
    const history = new SnapshotHistory<Doc>({ value: 0 }, { keyOf, now: () => now, mergeWindowMs: 100 });
    history.checkpoint({ value: 1 }, { coalesceKey: "a" });
    now = 500;
    history.checkpoint({ value: 2 }, { coalesceKey: "a" });
    expect(history.undo()).toEqual({ value: 1 });
    expect(history.undo()).toEqual({ value: 0 });
  });

  it("updates saved baseline with markSaved and reset", () => {
    const history = new SnapshotHistory<Doc>({ value: 0 }, { keyOf });
    history.checkpoint({ value: 1 });
    expect(history.isDirty).toBe(true);
    history.markSaved();
    expect(history.isDirty).toBe(false);
    history.checkpoint({ value: 2 });
    expect(history.isDirty).toBe(true);
    history.reset({ value: 9 }, { saved: true });
    expect(history.canUndo).toBe(false);
    expect(history.isDirty).toBe(false);
    expect(history.current).toEqual({ value: 9 });
  });

  it("caps the undo stack at limit", () => {
    const history = new SnapshotHistory<Doc>({ value: 0 }, { keyOf, limit: 2 });
    history.checkpoint({ value: 1 });
    history.checkpoint({ value: 2 });
    history.checkpoint({ value: 3 });
    expect(history.undo()).toEqual({ value: 2 });
    expect(history.undo()).toEqual({ value: 1 });
    expect(history.undo()).toBeNull();
  });
});
