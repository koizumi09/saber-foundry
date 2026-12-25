import { describe, expect, it } from "vitest";
import {
  DEFAULT_QUEUE_CAPACITY,
  buildGraphVariable,
  inferPythonValueType,
  parseGraphVars,
  parseGraphVarsDetailed,
  parseRustVariableType,
  removeGraphVariable,
  renameGraphVariable,
  serializeGraphVars,
  updateGraphVariable,
  validateGraphVariableName,
  type GraphVariableDef,
} from "./graphVars";

const queue = (overrides: Partial<GraphVariableDef> = {}): GraphVariableDef => ({
  id: "v1",
  name: "jobs",
  type: "queue",
  scope: "agnostic",
  language: null,
  declaredType: null,
  kind: "queue",
  capacity: 8,
  onFull: "error",
  initialValue: null,
  ...overrides,
});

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
      queue({ id: "v1", name: "jobs", capacity: 8, onFull: "wait" }),
      queue({ id: "v2", name: "other", capacity: DEFAULT_QUEUE_CAPACITY, onFull: "error" }),
    ]);
  });

  it("parses language-agnostic value variables", () => {
    const variables = parseGraphVars(
      JSON.stringify({
        version: 1,
        variables: [
          { id: "v1", name: "count", type: "int", initializer: { kind: "value", value: 3 } },
          { id: "v2", name: "names", type: "list<string>", initializer: { kind: "value", value: ["a", "b"] } },
          { id: "v3", name: "empty", type: "map<string, float>" },
        ],
      }),
    );
    expect(variables).toEqual([
      queue({ id: "v1", name: "count", type: "int", kind: "value", capacity: 64, onFull: "error", initialValue: 3 }),
      queue({ id: "v2", name: "names", type: "list<string>", kind: "value", capacity: 64, onFull: "error", initialValue: ["a", "b"] }),
      queue({ id: "v3", name: "empty", type: "map<string, float>", kind: "value", capacity: 64, onFull: "error", initialValue: {} }),
    ]);
  });

  it("infers Python variable types from initializer values", () => {
    expect(inferPythonValueType(null)).toBe("any");
    expect(inferPythonValueType(true)).toBe("bool");
    expect(inferPythonValueType(4)).toBe("int");
    expect(inferPythonValueType(1.5)).toBe("float");
    expect(inferPythonValueType("hi")).toBe("string");
    expect(inferPythonValueType([1, 2])).toBe("list<int>");
    expect(inferPythonValueType([])).toBe("list<any>");
    expect(inferPythonValueType({ a: 1, b: 2 })).toBe("map<string, int>");
    expect(inferPythonValueType({ a: 1, b: "x" })).toBe("map<string, any>");

    const variables = parseGraphVars(
      JSON.stringify({
        version: 1,
        variables: [
          { id: "v1", name: "py", language: "python", initializer: { kind: "value", value: { a: 1 } } },
        ],
      }),
    );
    expect(variables[0]).toMatchObject({
      name: "py",
      scope: "language",
      language: "python",
      type: "map<string, int>",
      declaredType: null,
      kind: "value",
      initialValue: { a: 1 },
    });
  });

  it("maps explicit Rust variable types to canonical types", () => {
    expect(parseRustVariableType("bool")).toBe("bool");
    expect(parseRustVariableType("i32")).toBe("int");
    expect(parseRustVariableType("usize")).toBe("int");
    expect(parseRustVariableType("f64")).toBe("float");
    expect(parseRustVariableType("String")).toBe("string");
    expect(parseRustVariableType("&str")).toBe("string");
    expect(parseRustVariableType("Vec<u8>")).toBe("bytes");
    expect(parseRustVariableType("Vec<i32>")).toBe("list<int>");
    expect(parseRustVariableType("HashMap<String, f64>")).toBe("map<string, float>");
    expect(() => parseRustVariableType("Option<i32>")).toThrow("unsupported Rust type");

    const variables = parseGraphVars(
      JSON.stringify({
        version: 1,
        variables: [
          { id: "v1", name: "rs", language: "rust", type: "i32", initializer: { kind: "value", value: 7 } },
          { id: "v2", name: "rs_default", language: "rust", type: "Vec<String>" },
        ],
      }),
    );
    expect(variables[0]).toMatchObject({
      name: "rs",
      scope: "language",
      language: "rust",
      type: "int",
      declaredType: "i32",
      initialValue: 7,
    });
    expect(variables[1]).toMatchObject({
      name: "rs_default",
      type: "list<string>",
      declaredType: "Vec<String>",
      initialValue: [],
    });
  });

  it("reports malformed vars files and invalid declarations as diagnostics", () => {
    const invalid = parseGraphVarsDetailed("{bad");
    expect(invalid.loaded).toBe(true);
    expect(invalid.issues.map((issue) => issue.code)).toContain("vars-invalid");
    const badFields = parseGraphVarsDetailed(
      JSON.stringify({
        version: 1,
        variables: [
          { id: "v1", name: "jobs", type: "queue", initializer: { capacity: 0, onFull: "drop" } },
          { id: "v2", name: "scalar", type: "custom" },
          { id: "v3", name: "rs", language: "rust", initializer: { kind: "value", value: 1 } },
          { id: "v4", name: "py", language: "python", initializer: { kind: "value", value: 1 }, type: "string" },
          { id: "v5", name: "bad", type: "int", initializer: { kind: "value", value: "nope" } },
          { id: "v6", name: "lang", language: "ruby", initializer: { kind: "value", value: 1 } },
        ],
      }),
    );
    const codes = badFields.issues.map((issue) => issue.code);
    expect(codes).toContain("vars-capacity");
    expect(codes).toContain("vars-on-full");
    expect(codes).toContain("vars-type");
    expect(codes).toContain("vars-value");
    expect(codes).toContain("vars-language");
    expect(badFields.variables).toHaveLength(1);
  });

  it("roundtrips variables and supports rename/update/delete helpers", () => {
    let variables: GraphVariableDef[] = [queue()];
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

  it("builds and updates language-specific and agnostic value variables", () => {
    const agnostic = buildGraphVariable(
      { name: "count", scope: "agnostic", type: "int", initialValue: 1 },
      "v1",
    );
    expect(agnostic).toMatchObject({ type: "int", kind: "value", initialValue: 1 });
    const python = buildGraphVariable(
      { name: "py", scope: "language", language: "python", initialValue: [1, 2] },
      "v2",
    );
    expect(python).toMatchObject({ type: "list<int>", language: "python", initialValue: [1, 2] });
    const rust = buildGraphVariable(
      { name: "rs", scope: "language", language: "rust", type: "f64", initialValue: 2 },
      "v3",
    );
    expect(rust).toMatchObject({ type: "float", declaredType: "f64", initialValue: 2 });
    expect(() =>
      buildGraphVariable({ name: "rs", scope: "language", language: "rust", type: "" }, "v4"),
    ).toThrow("explicit type");

    let variables = [agnostic, python, rust];
    variables = updateGraphVariable(variables, "v1", { initialValue: 9 });
    expect(variables[0].initialValue).toBe(9);
    variables = updateGraphVariable(variables, "v2", { initialValue: "now" });
    expect(variables[1]).toMatchObject({ type: "string", initialValue: "now" });
    variables = updateGraphVariable(variables, "v3", { declaredType: "i64", initialValue: 5 });
    expect(variables[2]).toMatchObject({ type: "int", declaredType: "i64", initialValue: 5 });
    expect(() => updateGraphVariable(variables, "v3", { declaredType: "Option<i32>" })).toThrow(
      "unsupported Rust type",
    );
    const retyped = updateGraphVariable(variables, "v1", { type: "string" });
    expect(retyped[0]).toMatchObject({ type: "string", initialValue: "" });
    expect(parseGraphVars(serializeGraphVars(variables))).toEqual(variables);
  });
});
