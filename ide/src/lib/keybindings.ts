export type KeybindingScope = "global" | "graph";

export interface KeybindingActionDefinition {
  id: string;
  label: string;
  group: string;
  scope: KeybindingScope;
  defaultBinding: string;
}

export const KEYBINDING_STORAGE_KEY = "saber.keybindings.v1";

export const KEYBINDING_ACTIONS: KeybindingActionDefinition[] = [
  { id: "newCatalogNode", label: "New catalog node", group: "Project", scope: "global", defaultBinding: "n" },
  { id: "newGraph", label: "New graph", group: "Project", scope: "global", defaultBinding: "g" },
  { id: "insertNode", label: "Insert node at cursor", group: "Canvas", scope: "graph", defaultBinding: "a" },
  { id: "wireSelected", label: "Wire selected nodes in order", group: "Canvas", scope: "graph", defaultBinding: "w" },
  { id: "selectNodes", label: "Search and select nodes", group: "Selection", scope: "graph", defaultBinding: "s" },
  { id: "navigateLeft", label: "Focus node to the left", group: "Navigation", scope: "graph", defaultBinding: "h" },
  { id: "navigateDown", label: "Focus node below", group: "Navigation", scope: "graph", defaultBinding: "j" },
  { id: "navigateUp", label: "Focus node above", group: "Navigation", scope: "graph", defaultBinding: "k" },
  { id: "navigateRight", label: "Focus node to the right", group: "Navigation", scope: "graph", defaultBinding: "l" },
  { id: "moveLeft", label: "Move selection left", group: "Movement", scope: "graph", defaultBinding: "Ctrl+h" },
  { id: "moveDown", label: "Move selection down", group: "Movement", scope: "graph", defaultBinding: "Ctrl+j" },
  { id: "moveUp", label: "Move selection up", group: "Movement", scope: "graph", defaultBinding: "Ctrl+k" },
  { id: "moveRight", label: "Move selection right", group: "Movement", scope: "graph", defaultBinding: "Ctrl+l" },
  { id: "firstSelected", label: "Select first selected node", group: "Selection", scope: "graph", defaultBinding: "[" },
  { id: "lastSelected", label: "Select last selected node", group: "Selection", scope: "graph", defaultBinding: "]" },
  { id: "addLabelComment", label: "Add free comment at cursor", group: "Comments", scope: "graph", defaultBinding: "c" },
  { id: "addAreaComment", label: "Add area comment around selection", group: "Comments", scope: "graph", defaultBinding: "Shift+C" },
];

export type Keybindings = Record<string, string>;

export const RESERVED_BINDINGS = [
  "Escape",
  "Tab",
  "Delete",
  "Backspace",
  "Ctrl+s",
  "Ctrl+Shift+z",
  "Ctrl+y",
  "Ctrl+Enter",
  "F5",
  "Ctrl+a",
];

const MODIFIER_ORDER = ["Ctrl", "Alt", "Shift", "Meta"] as const;
type ModifierName = (typeof MODIFIER_ORDER)[number];

function normalizeModifier(token: string): ModifierName | null {
  switch (token.trim().toLowerCase()) {
    case "ctrl":
    case "control":
      return "Ctrl";
    case "alt":
    case "option":
      return "Alt";
    case "shift":
      return "Shift";
    case "meta":
    case "cmd":
    case "command":
      return "Meta";
    default:
      return null;
  }
}

function normalizeKeyToken(token: string): string {
  if (token.length === 1) return token.toLowerCase();
  switch (token.toLowerCase()) {
    case "esc":
      return "Escape";
    case "space":
    case "spacebar":
      return "Space";
    case "del":
      return "Delete";
    case "return":
      return "Enter";
    case "up":
      return "ArrowUp";
    case "down":
      return "ArrowDown";
    case "left":
      return "ArrowLeft";
    case "right":
      return "ArrowRight";
    default:
      return token;
  }
}

export function normalizeBinding(raw: string): string {
  const tokens = raw.split("+").map((token) => token.trim()).filter(Boolean);
  if (tokens.length === 0) return "";
  const modifiers = new Set<ModifierName>();
  let key = "";
  for (const token of tokens) {
    const modifier = normalizeModifier(token);
    if (modifier) {
      modifiers.add(modifier);
      continue;
    }
    key = normalizeKeyToken(token);
  }
  if (!key) return "";
  return [
    ...MODIFIER_ORDER.filter((modifier) => modifiers.has(modifier)),
    key,
  ].join("+");
}

export function defaultKeybindings(): Keybindings {
  return Object.fromEntries(
    KEYBINDING_ACTIONS.map((action) => [action.id, normalizeBinding(action.defaultBinding)]),
  );
}

function isReserved(binding: string): boolean {
  const normalized = normalizeBinding(binding);
  return RESERVED_BINDINGS.some((reserved) => normalizeBinding(reserved) === normalized);
}

export function validateBinding(
  bindings: Keybindings,
  actionId: string,
  binding: string,
): string | null {
  const normalized = normalizeBinding(binding);
  if (!normalized) return "Binding needs a key.";
  if (isReserved(normalized)) return `${normalized} is reserved by the IDE.`;
  const conflict = KEYBINDING_ACTIONS.find(
    (action) =>
      action.id !== actionId && normalizeBinding(bindings[action.id] ?? "") === normalized,
  );
  if (conflict) return `${normalized} is already used by “${conflict.label}”.`;
  return null;
}

export function normalizeKeybindings(raw: unknown): Keybindings {
  const defaults = defaultKeybindings();
  const result: Keybindings = { ...defaults };
  if (!raw || typeof raw !== "object" || Array.isArray(raw)) return result;
  const stored = raw as Record<string, unknown>;
  const used = new Set<string>();
  for (const action of KEYBINDING_ACTIONS) {
    const rawValue = stored[action.id];
    const candidate = typeof rawValue === "string" ? normalizeBinding(rawValue) : "";
    const defaultBinding = defaults[action.id] ?? "";
    if (
      candidate &&
      !used.has(candidate) &&
      !isReserved(candidate)
    ) {
      result[action.id] = candidate;
      used.add(candidate);
    } else if (!used.has(defaultBinding) && !isReserved(defaultBinding)) {
      result[action.id] = defaultBinding;
      used.add(defaultBinding);
    } else {
      result[action.id] = "";
    }
  }
  return result;
}

export function readKeybindings(): Keybindings {
  try {
    const raw = localStorage.getItem(KEYBINDING_STORAGE_KEY);
    if (!raw) return defaultKeybindings();
    return normalizeKeybindings(JSON.parse(raw));
  } catch {
    return defaultKeybindings();
  }
}

export function writeKeybindings(bindings: Keybindings): void {
  const normalized = normalizeKeybindings(bindings);
  localStorage.setItem(KEYBINDING_STORAGE_KEY, JSON.stringify(normalized));
}

export function bindingFromEvent(event: KeyboardEvent): string | null {
  if (
    event.key === "Control" ||
    event.key === "Shift" ||
    event.key === "Alt" ||
    event.key === "Meta"
  ) {
    return null;
  }
  const modifiers: ModifierName[] = [];
  if (event.ctrlKey) modifiers.push("Ctrl");
  if (event.altKey) modifiers.push("Alt");
  if (event.shiftKey) modifiers.push("Shift");
  if (event.metaKey) modifiers.push("Meta");
  let key = event.key;
  if (key === " ") key = "Space";
  else if (key.length === 1) key = key.toLowerCase();
  return [...modifiers, key].join("+");
}

export interface MatchBindingOptions {
  /** Treat an extra Shift modifier as acceptable (used for fine movement). */
  allowExtraShift?: boolean;
}

export function eventMatchesBinding(
  event: KeyboardEvent,
  binding: string,
  options: MatchBindingOptions = {},
): boolean {
  const normalized = normalizeBinding(binding);
  if (!normalized) return false;
  const tokens = normalized.split("+");
  const keyToken = tokens[tokens.length - 1];
  const expected = new Set(tokens.slice(0, -1));
  if (event.ctrlKey !== expected.has("Ctrl")) return false;
  if (event.altKey !== expected.has("Alt")) return false;
  if (event.metaKey !== expected.has("Meta")) return false;
  if (expected.has("Shift")) {
    if (!event.shiftKey) return false;
  } else if (event.shiftKey && !options.allowExtraShift) {
    return false;
  }
  const eventKey = normalizeKeyToken(event.key === " " ? "Space" : event.key);
  return eventKey === keyToken;
}
