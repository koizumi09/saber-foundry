import { describe, expect, it } from "vitest";
import {
  ensureTestsNodeEntry,
  indexTestSuites,
  parseTestsDocument,
  siblingCatalogPath,
  testsPathForCatalog,
  updateTestsJson,
} from "./testsFile";
import { parseTestValue, formatTestValue, parseTestValueWithError } from "./testValues";
import type { CatalogIssue, NodeDefinition } from "./types";

function scriptDef(overrides: Partial<NodeDefinition> = {}): NodeDefinition {
  return {
    name: "add",
    kind: "script",
    language: "python",
    languageVersion: "3.14",
    script: "scripts/math.py",
    graph: null,
    exec: { in: 0, out: 0 },
    inputs: [
      { name: "x", type: "int" },
      { name: "y", type: "int" },
    ],
    outputs: [{ name: "sum", type: "int" }],
    error: null,
    catalogPath: "scripts/.saber",
    directory: "scripts",
    issues: [],
    ...overrides,
  };
}

describe("tests file paths", () => {
  it("computes sibling paths", () => {
    expect(testsPathForCatalog(".saber")).toBe(".tests");
    expect(testsPathForCatalog("scripts/.saber")).toBe("scripts/.tests");
    expect(siblingCatalogPath(".tests")).toBe(".saber");
    expect(siblingCatalogPath("scripts/.tests")).toBe("scripts/.saber");
  });
});

describe(".tests parsing", () => {
  it("parses success, raises, and error cases", () => {
    const text = JSON.stringify({
      nodes: {
        add: [
          { name: "adds", inputs: { x: 2, y: 3 }, outputs: { sum: 5 } },
          { inputs: { x: 1, y: 2 }, raises: "TypeError" },
          {
            name: "message",
            inputs: { x: 1, y: 2 },
            raises: { type: "ValueError", messageContains: "bad" },
          },
        ],
        fail: [
          { name: "errors", inputs: {}, error: { messageContains: "boom" } },
        ],
      },
    });
    const parsed = parseTestsDocument(text);
    expect(parsed.issues).toEqual([]);
    expect(parsed.casesByNode.add).toHaveLength(3);
    expect(parsed.casesByNode.add[1].name).toBe("Case 2");
    expect(parsed.casesByNode.add[1].raises).toEqual({ type: "TypeError", messageContains: null });
    expect(parsed.casesByNode.fail[0].error).toEqual({ messageContains: "boom" });
  });

  it("reports malformed cases with issues", () => {
    const parsed = parseTestsDocument(
      JSON.stringify({
        nodes: {
          add: [
            { inputs: { x: 1 }, outputs: {}, raises: "Oops" },
            { inputs: [], outputs: {} },
          ],
        },
      }),
    );
    const codes = parsed.issues.map((issue) => issue.code);
    expect(codes).toContain("invalid-test-expectation");
    expect(codes).toContain("invalid-test-input");
  });

  it("validates test pins against node definitions", () => {
    const issues: CatalogIssue[] = [];
    const suites = indexTestSuites(
      "scripts/.tests",
      "scripts",
      JSON.stringify({
        nodes: {
          add: [
            { name: "bad inputs", inputs: { x: 1, z: 2 }, outputs: { sum: 3 } },
            { name: "bad outputs", inputs: { x: 1, y: 2 }, outputs: { nope: 3 } },
            { name: "bad error", inputs: { x: 1, y: 2 }, error: "boom" },
          ],
          unknown: [{ inputs: {}, outputs: {} }],
        },
      }),
      [scriptDef()],
      issues,
    );
    const add = suites.find((suite) => suite.nodeName === "add")!;
    const codes = add.issues.map((issue) => issue.code);
    expect(codes).toContain("unknown-test-input");
    expect(codes).toContain("unknown-test-output");
    expect(codes).toContain("missing-test-output");
    expect(codes).toContain("test-error-without-error-pin");
    expect(issues.some((issue) => issue.message.includes("unknown node 'unknown'"))).toBe(true);
  });

  it("updates only the targeted node and removes empty suites", () => {
    const initial = updateTestsJson(
      null,
      "add",
      [{ name: "adds", inputs: { x: 1, y: 2 }, outputs: { sum: 3 } }],
    );
    expect(JSON.parse(initial)).toEqual({
      nodes: { add: [{ name: "adds", inputs: { x: 1, y: 2 }, outputs: { sum: 3 } }] },
    });
    const updated = updateTestsJson(initial, "other", [
      { name: "raises", inputs: {}, raises: { type: "ValueError", messageContains: "bad" } },
    ]);
    const parsed = JSON.parse(updated);
    expect(parsed.nodes.add).toHaveLength(1);
    expect(parsed.nodes.other[0].raises).toEqual({ type: "ValueError", messageContains: "bad" });
    const removed = updateTestsJson(updated, "add", []);
    expect(JSON.parse(removed).nodes.add).toBeUndefined();
    expect(JSON.parse(removed).nodes.other).toHaveLength(1);
  });
});

describe("test literal values", () => {
  it("roundtrips common values", () => {
    const values = [0, 2.5, true, false, null, "", "hello", [1, "a"], { a: [1, true] }];
    for (const value of values) {
      expect(parseTestValue(formatTestValue(value))).toEqual(value);
    }
    expect(parseTestValue("hello world")).toBe("hello world");
    expect(parseTestValue("(1, 2)")).toEqual([1, 2]);
    expect(parseTestValue("{'a': 1}")).toEqual({ a: 1 });
  });

  it("reports malformed containers", () => {
    expect(parseTestValueWithError("[1, 2").ok).toBe(false);
    expect(parseTestValueWithError("{'a': 1").ok).toBe(false);
  });

  it("initializes a .tests entry without disturbing existing nodes", () => {
    const created = ensureTestsNodeEntry(null, "add");
    expect(JSON.parse(created)).toEqual({ nodes: { add: [] } });
    const merged = ensureTestsNodeEntry(
      JSON.stringify({ nodes: { other: [{ name: "ok", inputs: {}, outputs: {} }] } }),
      "add",
    );
    expect(JSON.parse(merged).nodes.other).toHaveLength(1);
    expect(JSON.parse(merged).nodes.add).toEqual([]);
    const preserved = ensureTestsNodeEntry(merged, "add");
    expect(JSON.parse(preserved).nodes.add).toEqual([]);
  });
});
