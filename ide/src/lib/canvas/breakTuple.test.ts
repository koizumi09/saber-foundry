import { describe, expect, it } from "vitest";
import { nextBreakTupleLabel, removeBreakTupleOutputPin } from "./breakTuple";
import type { CanvasPin } from "./types";

function outputPin(id: string, label: string, ordinal: number): CanvasPin {
  return {
    id,
    kind: "data",
    side: "output",
    label,
    type: "any",
    isError: false,
    ordinal,
  };
}

describe("break_tuple output helpers", () => {
  it("picks the first unused item label after removals or renames", () => {
    expect(nextBreakTupleLabel([])).toBe("item0");
    expect(
      nextBreakTupleLabel([
        outputPin("p0", "item0", 0),
        outputPin("p2", "item2", 1),
      ]),
    ).toBe("item1");
    expect(
      nextBreakTupleLabel([
        outputPin("p0", "first", 0),
        outputPin("p1", "item0", 1),
      ]),
    ).toBe("item1");
  });

  it("removes an output and reindexes remaining ordinals without renaming labels", () => {
    const pins: CanvasPin[] = [
      {
        id: "in",
        kind: "data",
        side: "input",
        label: "tuple",
        type: "any",
        isError: false,
        ordinal: 0,
      },
      outputPin("p0", "first", 0),
      outputPin("p1", "second", 1),
      outputPin("p2", "third", 2),
    ];
    const next = removeBreakTupleOutputPin(pins, "p1");
    expect(next.filter((pin) => pin.kind === "data" && pin.side === "output")).toEqual([
      expect.objectContaining({ id: "p0", label: "first", ordinal: 0 }),
      expect.objectContaining({ id: "p2", label: "third", ordinal: 1 }),
    ]);
    expect(next.find((pin) => pin.id === "in")).toEqual(pins[0]);
  });

  it("refuses to remove the last output pin", () => {
    const pins = [outputPin("p0", "only", 0)];
    expect(removeBreakTupleOutputPin(pins, "p0")).toBe(pins);
  });
});
