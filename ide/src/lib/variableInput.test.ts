import { describe, expect, it } from "vitest";
import { formatPythonLiteral, parsePythonLiteral } from "./variableInput";

describe("Python literal values", () => {
  it("parses Python declaration-style literals", () => {
    expect(parsePythonLiteral("True")).toEqual({ ok: true, value: true });
    expect(parsePythonLiteral("False")).toEqual({ ok: true, value: false });
    expect(parsePythonLiteral("None")).toEqual({ ok: true, value: null });
    expect(parsePythonLiteral("42")).toEqual({ ok: true, value: 42 });
    expect(parsePythonLiteral("-0x10")).toEqual({ ok: true, value: -16 });
    expect(parsePythonLiteral("1_000")).toEqual({ ok: true, value: 1000 });
    expect(parsePythonLiteral("'hello\\nworld'")).toEqual({
      ok: true,
      value: "hello\nworld",
    });
    expect(parsePythonLiteral("r'raw\\n'")).toEqual({
      ok: true,
      value: "raw\\n",
    });
    expect(parsePythonLiteral("[1, 'two', None, True]")).toEqual({
      ok: true,
      value: [1, "two", null, true],
    });
    expect(parsePythonLiteral("(1,)")).toEqual({ ok: true, value: [1] });
    expect(parsePythonLiteral('{"a": 1, "b": [2, 3],}')).toEqual({
      ok: true,
      value: { a: 1, b: [2, 3] },
    });
  });

  it("rejects invalid Python literals", () => {
    expect(parsePythonLiteral("bare_name").ok).toBe(false);
    expect(parsePythonLiteral("{1, 2}").ok).toBe(false);
    expect(parsePythonLiteral("{1: 2}").ok).toBe(false);
    expect(parsePythonLiteral("[1, 2").ok).toBe(false);
    expect(parsePythonLiteral("1abc").ok).toBe(false);
  });

  it("formats values as Python literals for editing", () => {
    expect(formatPythonLiteral(null)).toBe("None");
    expect(formatPythonLiteral(true)).toBe("True");
    expect(formatPythonLiteral("hi")).toBe('"hi"');
    expect(formatPythonLiteral({ a: [1, false, null] })).toBe(
      '{"a": [1, False, None]}',
    );
  });
});
