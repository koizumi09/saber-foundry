function stripUnderscores(text: string): string {
  return text.replace(/_/g, "");
}

class ParseError extends Error {}

function parseQuoted(text: string): string {
  const trimmed = text.trim();
  let quote = "";
  let prefix = "";
  if (trimmed.startsWith("r") || trimmed.startsWith("R")) {
    prefix = "r";
    quote = trimmed[1] ?? "";
  } else {
    quote = trimmed[0] ?? "";
  }
  if (quote !== "'" && quote !== '"') throw new ParseError("not a quoted string");
  const body = trimmed.slice(prefix.length + 1, -1);
  if (quote === '"') {
    try {
      return JSON.parse(trimmed.slice(prefix.length)) as string;
    } catch {
      // fall through to basic unescape
    }
  }
  if (prefix === "r") return body;
  return body
    .replace(/\\n/g, "\n")
    .replace(/\\t/g, "\t")
    .replace(/\\r/g, "\r")
    .replace(/\\\\/g, "\\")
    .replace(/\\'/g, "'")
    .replace(/\\"/g, '"');
}

function splitTopLevel(text: string, separator = ","): string[] {
  const parts: string[] = [];
  let depth = 0;
  let quote: string | null = null;
  let escaped = false;
  let start = 0;
  for (let index = 0; index < text.length; index += 1) {
    const ch = text[index];
    if (quote) {
      if (escaped) escaped = false;
      else if (ch === "\\") escaped = true;
      else if (ch === quote) quote = null;
      continue;
    }
    if (ch === "'" || ch === '"') quote = ch;
    else if (ch === "(" || ch === "[" || ch === "{") depth += 1;
    else if (ch === ")" || ch === "]" || ch === "}") depth -= 1;
    else if (ch === separator && depth === 0) {
      parts.push(text.slice(start, index));
      start = index + 1;
    }
  }
  parts.push(text.slice(start));
  return parts;
}

function findTopLevelColon(text: string): number {
  let depth = 0;
  let quote: string | null = null;
  let escaped = false;
  for (let index = 0; index < text.length; index += 1) {
    const ch = text[index];
    if (quote) {
      if (escaped) escaped = false;
      else if (ch === "\\") escaped = true;
      else if (ch === quote) quote = null;
      continue;
    }
    if (ch === "'" || ch === '"') quote = ch;
    else if (ch === "(" || ch === "[" || ch === "{") depth += 1;
    else if (ch === ")" || ch === "]" || ch === "}") depth -= 1;
    else if (ch === ":" && depth === 0) return index;
  }
  return -1;
}

/**
 * Parse a human-entered Python-ish literal into a JSON-compatible test value.
 * Bare text falls back to a raw string, matching the literal node behavior.
 */
export function parseTestValue(text: string): unknown {
  const trimmed = text.trim();
  if (!trimmed) return "";
  if (trimmed === "True") return true;
  if (trimmed === "False") return false;
  if (trimmed === "None") return null;
  if (/^[+-]?0[xX][0-9a-fA-F_]+$/.test(trimmed)) {
    const sign = trimmed.startsWith("-") ? -1 : 1;
    const digits = stripUnderscores(trimmed.replace(/^[+-]/, ""));
    return sign * Number.parseInt(digits, 16);
  }
  if (/^[+-]?(?:\d[\d_]*\.?[\d_]*|\.\d[\d_]*)(?:[eE][+-]?\d[\d_]*)?$/.test(trimmed)) {
    const value = Number(stripUnderscores(trimmed));
    if (!Number.isNaN(value)) return value;
  }
  if (
    (trimmed.startsWith('"') && trimmed.endsWith('"') && trimmed.length >= 2) ||
    (trimmed.startsWith("'") && trimmed.endsWith("'") && trimmed.length >= 2) ||
    (/^[rR]/.test(trimmed) &&
      trimmed.length >= 3 &&
      (trimmed[1] === "'" || trimmed[1] === '"') &&
      trimmed.endsWith(trimmed[1]))
  ) {
    return parseQuoted(trimmed);
  }
  if (trimmed.startsWith("[") || trimmed.startsWith("(")) {
    const close = trimmed.startsWith("[") ? "]" : ")";
    if (!trimmed.endsWith(close)) throw new ParseError("unbalanced brackets");
    const inner = trimmed.slice(1, -1).trim();
    if (!inner) return [];
    return splitTopLevel(inner).map((part) => parseTestValue(part));
  }
  if (trimmed.startsWith("{")) {
    if (!trimmed.endsWith("}")) throw new ParseError("unbalanced braces");
    const inner = trimmed.slice(1, -1).trim();
    if (!inner) return {};
    const entries = splitTopLevel(inner);
    const hasColon = entries.some((entry) => findTopLevelColon(entry) >= 0);
    if (!hasColon) {
      return entries.map((entry) => parseTestValue(entry));
    }
    const result: Record<string, unknown> = {};
    for (const entry of entries) {
      const colon = findTopLevelColon(entry);
      if (colon < 0) throw new ParseError("dictionary entry is missing ':'");
      const keyRaw = parseTestValue(entry.slice(0, colon));
      const value = parseTestValue(entry.slice(colon + 1));
      result[String(keyRaw)] = value;
    }
    return result;
  }
  return text;
}

export function formatTestValue(value: unknown): string {
  if (value === null || value === undefined) return "None";
  if (typeof value === "boolean") return value ? "True" : "False";
  if (typeof value === "number") return String(value);
  if (typeof value === "string") {
    return JSON.stringify(value);
  }
  if (Array.isArray(value)) {
    return `[${value.map(formatTestValue).join(", ")}]`;
  }
  if (typeof value === "object") {
    const entries = Object.entries(value as Record<string, unknown>).map(
      ([key, item]) => `${JSON.stringify(key)}: ${formatTestValue(item)}`,
    );
    return `{${entries.join(", ")}}`;
  }
  return String(value);
}

export function defaultValueForType(type: string | null | undefined): string {
  switch ((type ?? "").trim()) {
    case "int":
    case "float":
      return "0";
    case "bool":
      return "False";
    case "string":
      return '""';
    case "list":
      return "[]";
    case "dict":
      return "{}";
    case "NoneType":
      return "None";
    default:
      return "0";
  }
}

export function parseTestValueWithError(
  text: string,
): { ok: true; value: unknown } | { ok: false; error: string } {
  try {
    return { ok: true, value: parseTestValue(text) };
  } catch (error) {
    return { ok: false, error: error instanceof Error ? error.message : String(error) };
  }
}
