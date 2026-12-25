import { describe, expect, it } from "vitest";
import {
  parseGraphSignals,
  parseGraphSignalsDetailed,
  serializeGraphSignals,
} from "./graphSignals";

describe("graph signals sidecar helpers", () => {
  it("treats a missing sidecar as no declared signals", () => {
    expect(parseGraphSignalsDetailed(null)).toEqual({
      signals: [],
      issues: [],
      loaded: false,
    });
  });

  it("parses typed, zero-output, legacy, and passthrough signals", () => {
    const raw = JSON.stringify({
      version: 1,
      signals: [
        {
          id: "s1",
          name: "order_ready",
          passthrough: true,
          outputs: [
            { name: "order", type: "int" },
            { name: "meta", type: "map<string, any>" },
          ],
        },
        { id: "s2", name: "ping", outputs: [] },
        { id: "s3", name: "legacy" },
      ],
    });
    const signals = parseGraphSignals(raw);
    expect(signals[0]).toMatchObject({ id: "s1", passthrough: true });
    expect(signals[0].outputs).toHaveLength(2);
    expect(signals[1].outputs).toEqual([]);
    expect(signals[2].outputs).toEqual([{ name: "payload", type: "any" }]);
    expect(parseGraphSignals(serializeGraphSignals(signals))).toEqual(signals);
  });

  it("reports malformed signals diagnostics", () => {
    expect(parseGraphSignalsDetailed("{bad").issues[0].code).toBe("signals-invalid");
    const parsed = parseGraphSignalsDetailed(
      JSON.stringify({
        version: 1,
        signals: [
          { id: "s1", name: "dup" },
          { id: "s2", name: "dup" },
          { id: "s3", name: "bad", outputs: [{ name: "x", type: "list<" }] },
        ],
      }),
    );
    const codes = parsed.issues.map((issue) => issue.code);
    expect(codes).toContain("signals-duplicate");
    expect(codes).toContain("signals-output");
  });
});
