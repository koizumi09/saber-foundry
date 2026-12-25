import { describe, expect, it } from "vitest";
import {
  graphRunCommand,
  nextActiveTabAfterClose,
  shellArgument,
  terminalTitleForGraph,
} from "./terminal";

describe("terminal command helpers", () => {
  it("builds the visible saber run command", () => {
    expect(graphRunCommand("graphs/hello.excalidraw")).toBe(
      "saber run graphs/hello.excalidraw",
    );
    expect(graphRunCommand("graphs/my flow.excalidraw")).toBe(
      'saber run "graphs/my flow.excalidraw"',
    );
  });

  it("quotes shell arguments with special characters", () => {
    expect(shellArgument("plain/path.excalidraw")).toBe("plain/path.excalidraw");
    expect(shellArgument("a b")).toBe('"a b"');
    expect(shellArgument('a"b')).toBe('"a\\"b"');
  });

  it("derives compact terminal titles from graph paths", () => {
    expect(terminalTitleForGraph("graphs/hello.excalidraw")).toBe("Run hello");
    expect(terminalTitleForGraph("hello.EXCALIDRAW")).toBe("Run hello");
  });

  it("selects a neighboring tab when the active terminal closes", () => {
    const tabs = [{ id: "a" }, { id: "b" }, { id: "c" }];
    expect(nextActiveTabAfterClose(tabs, "b", "b")).toBe("c");
    expect(nextActiveTabAfterClose(tabs, "c", "c")).toBe("b");
    expect(nextActiveTabAfterClose(tabs, "b", "a")).toBe("a");
    expect(nextActiveTabAfterClose([{ id: "a" }], "a", "a")).toBeNull();
  });
});
