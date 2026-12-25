import { describe, expect, it } from "vitest";
import { joinProjectPath, validateNewProjectInput } from "./newProject";

describe("new project helpers", () => {
  it("validates location and plain folder names", () => {
    expect(validateNewProjectInput({ parent: "/home/me/work", name: "demo" })).toEqual({
      valid: true,
      errors: [],
    });
    expect(validateNewProjectInput({ parent: "", name: "" }).errors).toEqual([
      "Project location is required.",
      "Project folder name is required.",
    ]);
    const badNames = [".", "..", "a/b", "a\\b"];
    for (const name of badNames) {
      const result = validateNewProjectInput({ parent: "/tmp", name });
      expect(result.valid).toBe(false);
    }
    expect(validateNewProjectInput({ parent: "/tmp", name: "a/b" }).errors[0]).toContain(
      "without path separators",
    );
  });

  it("joins paths with the best matching separator", () => {
    expect(joinProjectPath("/home/me/work", "demo")).toBe("/home/me/work/demo");
    expect(joinProjectPath("/home/me/work/", "demo")).toBe("/home/me/work/demo");
    expect(joinProjectPath("/", "demo")).toBe("/demo");
    expect(joinProjectPath("C:\\work", "demo")).toBe("C:\\work\\demo");
    expect(joinProjectPath("C:\\", "demo")).toBe("C:\\demo");
    expect(joinProjectPath("", "demo")).toBe("demo");
  });
});
