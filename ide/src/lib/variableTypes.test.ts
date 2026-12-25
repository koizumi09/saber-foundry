import { describe, expect, it } from "vitest";
import {
  containerSyntax,
  filterTypeOptions,
  formatCanonicalTypeTree,
  formatRustTypeTree,
  formatTypeTree,
  nodeAtPath,
  parseCanonicalTypeTree,
  parseRustTypeTree,
  replaceNodeAtPath,
  typeOptionsFor,
} from "./variableTypes";

describe("variable type trees", () => {
  it("round-trips canonical types including nested containers", () => {
    const tree = parseCanonicalTypeTree("list<map<string, int>>");
    expect(tree).not.toBeNull();
    expect(formatCanonicalTypeTree(tree!)).toBe("list<map<string, int>>");
    expect(parseCanonicalTypeTree("queue")?.name).toBe("queue");
    expect(parseCanonicalTypeTree("callable")).toBeNull();
    expect(parseCanonicalTypeTree("not-a-type")).toBeNull();
  });

  it("round-trips Rust types including nested containers", () => {
    const tree = parseRustTypeTree("Vec<HashMap<String, i64>>");
    expect(tree).not.toBeNull();
    expect(formatRustTypeTree(tree!)).toBe("Vec<HashMap<String, i64>>");
    expect(formatRustTypeTree(parseRustTypeTree("&str")!)).toBe("&str");
    expect(parseRustTypeTree("Option<i32>")).toBeNull();
  });

  it("updates nested nodes and reports container syntax", () => {
    const tree = parseRustTypeTree("Vec<i32>")!;
    const inner = nodeAtPath(tree, "root.0")!;
    expect(inner.name).toBe("i32");
    const updated = replaceNodeAtPath(tree, "root.0", { name: "String", args: [] });
    expect(formatTypeTree("rust", updated)).toBe("Vec<String>");
    expect(containerSyntax("canonical", "map")).toEqual({
      prefix: "<string, ",
      suffix: ">",
    });
    expect(containerSyntax("rust", "HashMap")).toEqual({
      prefix: "<String, ",
      suffix: ">",
    });
    expect(containerSyntax("canonical", "int")).toBeNull();
  });
});

describe("variable type options", () => {
  it("filters searchable options and hides resources in nested positions", () => {
    expect(typeOptionsFor("canonical", true).some((option) => option.value === "queue")).toBe(true);
    expect(typeOptionsFor("canonical", false).some((option) => option.value === "queue")).toBe(false);
    const rust = typeOptionsFor("rust", true);
    expect(rust.some((option) => option.value === "String")).toBe(true);
    expect(rust.some((option) => option.value === "Vec")).toBe(true);
    expect(
      filterTypeOptions(rust, "unsigned").some((option) => option.value === "u64"),
    ).toBe(true);
    expect(
      filterTypeOptions(typeOptionsFor("canonical", true), "dict").some(
        (option) => option.value === "map",
      ),
    ).toBe(true);
  });
});
