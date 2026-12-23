const INT_RE =
  /^[+-]?(?:0[xX](?:_?[0-9a-fA-F])+|0[bB](?:_?[01])+|0[oO](?:_?[0-7])+|0(?:_?0)*|[1-9](?:_?[0-9])*)$/;

const FLOAT_RE =
  /^[+-]?(?:(?:\d(?:_?\d)*)?\.\d(?:_?\d)*(?:[eE][+-]?\d(?:_?\d)*)?|\d(?:_?\d)*\.(?:\d(?:_?\d)*)?(?:[eE][+-]?\d(?:_?\d)*)?|\d(?:_?\d)*[eE][+-]?\d(?:_?\d)*)$/;

const STRING_RE =
  /^([rRuUbB]{0,2})(?:'''([\s\S]*)'''|"""([\s\S]*)"""|'((?:\\.|[^'\\])*)'|"((?:\\.|[^"\\])*)")$/;

function hasTopLevelChar(text: string, target: string): boolean {
  let depth = 0;
  let quote: string | null = null;
  let escaped = false;
  for (const ch of text) {
    if (quote) {
      if (escaped) {
        escaped = false;
      } else if (ch === "\\") {
        escaped = true;
      } else if (ch === quote) {
        quote = null;
      }
      continue;
    }
    if (ch === "'" || ch === '"') {
      quote = ch;
    } else if (ch === "(" || ch === "[" || ch === "{") {
      depth += 1;
    } else if (ch === ")" || ch === "]" || ch === "}") {
      depth -= 1;
    } else if (ch === target && depth === 0) {
      return true;
    }
  }
  return false;
}

/**
 * Mirror the Python-literal inference used by the compiler's literal node.
 * Invalid or non-literal text falls back to the raw string type.
 */
export function inferLiteralType(value: string): string {
  const text = value.trim();
  if (!text) return "string";
  if (text === "True" || text === "False") return "bool";
  if (text === "None") return "NoneType";

  const stringMatch = STRING_RE.exec(text);
  if (stringMatch) {
    const prefix = stringMatch[1].toLowerCase();
    if (prefix.includes("f")) return "string";
    return prefix.includes("b") ? "bytes" : "string";
  }

  if (INT_RE.test(text)) return "int";
  if (FLOAT_RE.test(text)) return "float";

  if (text.startsWith("[") && text.endsWith("]")) return "list";
  if (text.startsWith("{") && text.endsWith("}")) {
    const inner = text.slice(1, -1).trim();
    if (!inner || hasTopLevelChar(inner, ":")) return "dict";
    return "set";
  }
  if (text.startsWith("(") && text.endsWith(")")) {
    const inner = text.slice(1, -1).trim();
    if (!inner || hasTopLevelChar(inner, ",")) return "tuple";
    return inferLiteralType(inner);
  }
  return "string";
}
