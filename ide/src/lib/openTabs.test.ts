import { describe, expect, it } from "vitest";
import {
  addOpenTab,
  neighborOpenTabAfterClose,
  openTabKind,
  removeOpenTab,
} from "./openTabs";

describe("openTabs", () => {
  it("classifies graph and text tabs", () => {
    expect(openTabKind("graphs/flow.excalidraw")).toBe("graph");
    expect(openTabKind("nodes/add.py")).toBe("text");
  });

  it("adds tabs once and preserves order", () => {
    let tabs = addOpenTab([], "a.excalidraw");
    tabs = addOpenTab(tabs, "b.py");
    tabs = addOpenTab(tabs, "a.excalidraw");
    expect(tabs).toEqual([
      { path: "a.excalidraw", kind: "graph" },
      { path: "b.py", kind: "text" },
    ]);
    expect(removeOpenTab(tabs, "b.py")).toEqual([
      { path: "a.excalidraw", kind: "graph" },
    ]);
  });

  it("chooses the neighboring tab when the active tab closes", () => {
    const tabs = addOpenTab(
      addOpenTab(addOpenTab([], "a.excalidraw"), "b.py"),
      "c.excalidraw",
    );
    expect(neighborOpenTabAfterClose(tabs, "b.py", "b.py")).toBe("c.excalidraw");
    expect(neighborOpenTabAfterClose(tabs, "c.excalidraw", "c.excalidraw")).toBe("b.py");
    expect(neighborOpenTabAfterClose(tabs, "a.excalidraw", "b.py")).toBe("b.py");
    expect(neighborOpenTabAfterClose([tabs[0]], "a.excalidraw", "a.excalidraw")).toBeNull();
  });
});
