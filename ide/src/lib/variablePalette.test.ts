import { describe, expect, it } from "vitest";
import type { GraphVariableDef } from "./graphVars";
import { buildVariablePaletteItems, variableTypeLabel } from "./variablePalette";

function variable(overrides: Partial<GraphVariableDef>): GraphVariableDef {
  return {
    id: "v1",
    name: "count",
    type: "int",
    scope: "agnostic",
    language: null,
    declaredType: null,
    kind: "value",
    capacity: 64,
    onFull: "error",
    initialValue: 0,
    ...overrides,
  };
}

describe("variable insert palette", () => {
  it("offers get and set entries for value variables", () => {
    const count = variable({});
    const items = buildVariablePaletteItems([count], "");
    expect(items.map((item) => `${item.access} ${item.variable.name}`)).toEqual([
      "get count",
      "set count",
    ]);
  });

  it("offers only get for queues and filters by search terms", () => {
    const jobs = variable({
      id: "v2",
      name: "jobs",
      type: "queue",
      kind: "queue",
    });
    const rust = variable({
      id: "v3",
      name: "rs_count",
      type: "int",
      scope: "language",
      language: "rust",
      declaredType: "i64",
    });
    expect(
      buildVariablePaletteItems([jobs], "").map((item) => item.access),
    ).toEqual(["get"]);
    expect(
      buildVariablePaletteItems([jobs, rust], "set rs").map(
        (item) => `${item.access} ${item.variable.name}`,
      ),
    ).toEqual(["set rs_count"]);
    expect(
      buildVariablePaletteItems([jobs, rust], "i64").map(
        (item) => `${item.access} ${item.variable.name}`,
      ),
    ).toEqual(["get rs_count", "set rs_count"]);
    expect(variableTypeLabel(rust)).toBe("i64");
    expect(variableTypeLabel(jobs)).toBe("queue");
  });
});
