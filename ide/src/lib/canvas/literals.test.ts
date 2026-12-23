import { describe, expect, it } from "vitest";
import { inferLiteralType } from "./literals";

describe("literal type inference", () => {
  it("matches Python literal types with raw-text fallback", () => {
    expect(inferLiteralType("15")).toBe("int");
    expect(inferLiteralType("-2")).toBe("int");
    expect(inferLiteralType("0.0")).toBe("float");
    expect(inferLiteralType("1e3")).toBe("float");
    expect(inferLiteralType("True")).toBe("bool");
    expect(inferLiteralType("False")).toBe("bool");
    expect(inferLiteralType("None")).toBe("NoneType");
    expect(inferLiteralType('"Hello"')).toBe("string");
    expect(inferLiteralType("'Hello'")).toBe("string");
    expect(inferLiteralType("Hello world")).toBe("string");
    expect(inferLiteralType("[1, 2]")).toBe("list");
    expect(inferLiteralType('{"a": 1}')).toBe("dict");
    expect(inferLiteralType("{1, 2}")).toBe("set");
    expect(inferLiteralType("(1, 2)")).toBe("tuple");
    expect(inferLiteralType("()")).toBe("tuple");
    expect(inferLiteralType("(15)")).toBe("int");
  });
});
