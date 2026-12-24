import { describe, expect, it } from "vitest";
import {
  bindingFromEvent,
  defaultKeybindings,
  eventMatchesBinding,
  normalizeBinding,
  normalizeKeybindings,
  validateBinding,
} from "./keybindings";

function keyEvent(key: string, modifiers: Partial<KeyboardEvent> = {}): KeyboardEvent {
  return {
    key,
    ctrlKey: false,
    shiftKey: false,
    altKey: false,
    metaKey: false,
    ...modifiers,
  } as KeyboardEvent;
}

describe("keybindings", () => {
  it("normalizes bindings and defaults", () => {
    expect(normalizeBinding("shift+ctrl+h")).toBe("Ctrl+Shift+h");
    expect(normalizeBinding("CTRL + j")).toBe("Ctrl+j");
    expect(defaultKeybindings().moveLeft).toBe("Ctrl+h");
    expect(defaultKeybindings().navigateLeft).toBe("h");
    expect(defaultKeybindings().addAreaComment).toBe("Shift+c");
  });

  it("captures and matches keyboard events exactly", () => {
    expect(bindingFromEvent(keyEvent("H", { ctrlKey: true, shiftKey: true }))).toBe(
      "Ctrl+Shift+h",
    );
    expect(bindingFromEvent(keyEvent("Control", { ctrlKey: true }))).toBeNull();
    expect(eventMatchesBinding(keyEvent("h", { ctrlKey: true }), "Ctrl+h")).toBe(true);
    expect(eventMatchesBinding(keyEvent("h"), "Ctrl+h")).toBe(false);
    expect(eventMatchesBinding(keyEvent("[", { shiftKey: false }), "[")).toBe(true);
    expect(
      eventMatchesBinding(keyEvent("H", { ctrlKey: true, shiftKey: true }), "Ctrl+h", {
        allowExtraShift: true,
      }),
    ).toBe(true);
    expect(
      eventMatchesBinding(keyEvent("H", { ctrlKey: true, shiftKey: true }), "Ctrl+h"),
    ).toBe(false);
  });

  it("validates conflicts and reserved bindings", () => {
    const bindings = defaultKeybindings();
    expect(validateBinding(bindings, "moveLeft", "Ctrl+s")).toContain("reserved");
    expect(validateBinding(bindings, "moveLeft", "h")).toContain("already used");
    expect(validateBinding(bindings, "moveLeft", "Ctrl+Alt+h")).toBeNull();
  });

  it("sanitizes stored bindings", () => {
    const normalized = normalizeKeybindings({
      moveLeft: "Tab",
      moveRight: "Ctrl+Alt+l",
      navigateLeft: "Ctrl+Alt+l",
    });
    const defaults = defaultKeybindings();
    expect(normalized.moveLeft).toBe(defaults.moveLeft);
    expect(normalized.navigateLeft).toBe("Ctrl+Alt+l");
    expect(normalized.moveRight).toBe(defaults.moveRight);
  });
});
