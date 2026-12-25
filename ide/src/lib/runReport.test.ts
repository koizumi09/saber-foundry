import { describe, expect, it } from "vitest";
import {
  deriveRunNodeStates,
  formatRunTuple,
  formatRunValue,
  truncateText,
} from "./runReport";
import type { RunGraphReport } from "./types";

describe("run report formatting", () => {
  it("formats values and tuples with bounded length", () => {
    expect(formatRunValue("hello")).toBe('"hello"');
    expect(formatRunValue({ a: [1, 2] })).toBe('{"a":[1,2]}');
    expect(formatRunValue(undefined)).toBe("undefined");
    expect(formatRunTuple([])).toBe("()");
    expect(formatRunTuple([41, "x"])).toBe('(41, "x")');
    expect(truncateText("abcdef", 4)).toBe("abc…");
  });

  it("aggregates execution records and failure attribution per canvas node", () => {
    const report: RunGraphReport = {
      ok: false,
      exitCode: 2,
      records: [
        {
          sequence: 1,
          nodeId: "node-a",
          nodeName: "a",
          context: "root",
          durationMs: 2.5,
          inputs: [1],
          outputs: [2],
          error: null,
        },
        {
          sequence: 2,
          nodeId: "node-a",
          nodeName: "a",
          context: "root",
          durationMs: 3.5,
          inputs: [2],
          outputs: [],
          error: "ValueError: bad",
        },
        {
          sequence: 3,
          nodeId: "inner-node",
          nodeName: "inner",
          context: "root/outer:1",
          durationMs: 9,
          inputs: [],
          outputs: [],
          error: "ignored",
        },
      ],
      error: {
        phase: "runtime",
        message: "node 'a' failed",
        nodeId: "node-a",
        nodeName: "a",
        type: "ValueError",
        traceback: null,
      },
    };
    const states = deriveRunNodeStates(report, new Set(["node-a", "node-b"]));
    expect(states.has("inner-node")).toBe(false);
    const a = states.get("node-a")!;
    expect(a.status).toBe("failed");
    expect(a.count).toBe(2);
    expect(a.durationMs).toBe(6);
    expect(a.message).toContain("2 runs · 6.0 ms");
    expect(a.message).toContain("ValueError: node 'a' failed");
  });

  it("marks a failure-attributed node with no record", () => {
    const report: RunGraphReport = {
      ok: false,
      exitCode: 1,
      phase: "compile",
      records: [],
      error: {
        phase: "compile",
        message: "compile failed",
        nodeId: "node-b",
        nodeName: "b",
        type: "NodeCompileError",
        traceback: null,
      },
    };
    const states = deriveRunNodeStates(report, new Set(["node-b"]));
    const b = states.get("node-b")!;
    expect(b.status).toBe("failed");
    expect(b.count).toBe(1);
    expect(b.message).toContain("NodeCompileError: compile failed");
  });
});
