import { describe, expect, it } from "vitest";
import {
  defaultOpenCodeConnection,
  isConnectionConfigured,
  normalizeOpenCodeConnection,
  parseStoredOpenCodeConnection,
} from "./opencodeSettings";

describe("OpenCode connection settings", () => {
  it("normalizes blank or malformed input to defaults", () => {
    expect(normalizeOpenCodeConnection(null)).toEqual(defaultOpenCodeConnection());
    expect(normalizeOpenCodeConnection({ executable: "  ", serverUrl: "  ", password: 5 })).toEqual({
      executable: "opencode",
      serverUrl: "",
      password: "",
    });
  });

  it("parses stored JSON and trims values", () => {
    const parsed = parseStoredOpenCodeConnection(
      JSON.stringify({
        executable: " /opt/opencode ",
        serverUrl: " http://127.0.0.1:4096 ",
        password: "secret",
      }),
    );
    expect(parsed).toEqual({
      executable: "/opt/opencode",
      serverUrl: "http://127.0.0.1:4096",
      password: "secret",
    });
    expect(parseStoredOpenCodeConnection("not json")).toBeNull();
    expect(parseStoredOpenCodeConnection("[]")).toBeNull();
  });

  it("requires an executable to count as configured", () => {
    expect(isConnectionConfigured(null)).toBe(false);
    expect(isConnectionConfigured({ executable: "opencode", serverUrl: "", password: "" })).toBe(true);
  });
});
