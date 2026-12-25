import { describe, expect, it } from "vitest";
import {
  DEFAULT_QUEUE_CAPACITY,
  type GraphVariableDef,
  parseGraphVars,
  parseGraphVarsDetailed,
  removeGraphVariable,
  renameGraphVariable,
  serializeGraphVars,
  updateGraphVariable,
  validateGraphVariableName,
} from "./graphVars";

describe("graph variables sidecar helpers", () => {
  it("treats a missing file as no variables and no issues", () => {
    expect(parseGraphVarsDetailed(null)).toEqual({
      variables: [],
      issues: [],
      loaded: false,
    });
  });

  it("parses queue capacity and onFull with defaults", () => {
    const variables = parseGraphVars(
      JSON.stringify({
        version: 1,
        variables: [
          { id: "v1", name: "jobs", type: "queue", initializer: { kind: "queue", capacity: 8, onFull: "wait" } },
          { id: "v2", name: "other", type: "queue" },
        ],
      }),
    );
    expect(variables).toEqual([
      { id: "v1", name: "jobs", type: "queue", capacity: 8, onFull: "wait" },
      { id: "v2", name: "other", type: "queue", capacity: DEFAULT_QUEUE_CAPACITY, onFull: "error" },
    ]);
  });

  it("reports malformed vars files as diagnostics", () => {
    const invalid = parseGraphVarsDetailed("{bad");
    expect(invalid.loaded).toBe(true);
    expect(invalid.issues.map((issue) => issue.code)).toContain("vars-invalid");
    const badFields = parseGraphVarsDetailed(
      JSON.stringify({
        version: 1,
        variables: [
          { id: "v1", name: "jobs", type: "queue", initializer: { capacity: 0, onFull: "drop" } },
          { id: "v2", name: "scalar", type: "int" },
        ],
      }),
    );
    const codes = badFields.issues.map((issue) => issue.code);
    expect(codes).toContain("vars-capacity");
    expect(codes).toContain("vars-on-full");
    expect(codes).toContain("vars-type");
    expect(badFields.variables).toHaveLength(1);
  });

  it("roundtrips variables and supports rename/update/delete helpers", () => {
    let variables: GraphVariableDef[] = [
      { id: "v1", name: "jobs", type: "queue", capacity: 8, onFull: "error" },
    ];
    variables = renameGraphVariable(variables, "v1", "work");
    expect(variables[0].name).toBe("work");
    expect(validateGraphVariableName(variables, "work", "v1")).toBeNull();
    expect(validateGraphVariableName(variables, "work", "v2")).toContain("already exists");
    variables = updateGraphVariable(variables, "v1", { capacity: 4, onFull: "wait" });
    expect(variables[0]).toMatchObject({ capacity: 4, onFull: "wait" });
    expect(() => updateGraphVariable(variables, "v1", { capacity: 0 })).toThrow("positive integer");
    const serialized = serializeGraphVars(variables);
    expect(parseGraphVars(serialized)).toEqual(variables);
    expect(removeGraphVariable(variables, "v1")).toEqual([]);
  });
});
