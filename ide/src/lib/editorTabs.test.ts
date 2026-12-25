import { describe, expect, it } from "vitest";
import {
  createEditorTab,
  eraseTab,
  isTabDirty,
  neighborAfterClose,
  updateTab,
} from "./editorTabs";

describe("editorTabs", () => {
  it("tracks dirty state against saved content", () => {
    const tab = createEditorTab("nodes/add.py");
    expect(isTabDirty(tab)).toBe(false);
    const edited = { ...tab, content: "x = 1", savedContent: "" };
    expect(isTabDirty(edited)).toBe(true);
    expect(isTabDirty({ ...edited, savedContent: "x = 1" })).toBe(false);
    expect(isTabDirty({ ...tab, loading: true, content: "x", savedContent: "" })).toBe(false);
  });

  it("updates and erases tabs by path", () => {
    const tabs = [createEditorTab("a.py"), createEditorTab("b.rs")];
    const updated = updateTab(tabs, "b.rs", { content: "fn main() {}" });
    expect(updated[1].content).toBe("fn main() {}");
    expect(updated[0]).toBe(tabs[0]);
    expect(eraseTab(updated, "a.py").map((tab) => tab.path)).toEqual(["b.rs"]);
  });

  it("chooses the neighboring tab when the active tab closes", () => {
    const tabs = [
      createEditorTab("a.py"),
      createEditorTab("b.py"),
      createEditorTab("c.py"),
    ];
    expect(neighborAfterClose(tabs, "b.py", "b.py")).toBe("c.py");
    expect(neighborAfterClose(tabs, "c.py", "c.py")).toBe("b.py");
    expect(neighborAfterClose(tabs, "a.py", "b.py")).toBe("b.py");
    expect(neighborAfterClose([tabs[0]], "a.py", "a.py")).toBeNull();
  });
});
