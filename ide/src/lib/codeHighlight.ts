export type CodeLanguage = "python" | "rust" | "json" | "markdown" | "text";

export function languageForPath(path: string): CodeLanguage {
  const lower = path.toLowerCase();
  if (lower.endsWith(".py")) return "python";
  if (lower.endsWith(".rs")) return "rust";
  if (lower.endsWith(".json") || lower.endsWith(".excalidraw") || lower.endsWith(".saber") || lower.endsWith(".tests") || lower.endsWith(".vars") || lower.endsWith(".signals")) {
    return "json";
  }
  if (lower.endsWith(".md")) return "markdown";
  return "text";
}

export function languageLabel(language: CodeLanguage): string {
  switch (language) {
    case "python":
      return "Python";
    case "rust":
      return "Rust";
    case "json":
      return "JSON";
    case "markdown":
      return "Markdown";
    default:
      return "Text";
  }
}

function escapeHtml(value: string): string {
  return value
    .replaceAll("&", "&amp;")
    .replaceAll("<", "&lt;")
    .replaceAll(">", "&gt;")
    .replaceAll('"', "&quot;")
    .replaceAll("'", "&#39;");
}

const PYTHON_KEYWORDS = new Set([
  "and", "as", "assert", "async", "await", "break", "class", "continue",
  "def", "del", "elif", "else", "except", "finally", "for", "from", "global",
  "if", "import", "in", "is", "lambda", "nonlocal", "not", "or", "pass",
  "raise", "return", "try", "while", "with", "yield", "match", "case",
]);
const PYTHON_BUILTINS = new Set([
  "True", "False", "None", "int", "float", "str", "bool", "bytes", "list",
  "tuple", "dict", "set", "len", "range", "print", "isinstance", "type",
  "ValueError", "TypeError", "Exception", "object", "any", "all", "sum",
  "min", "max", "sorted", "enumerate", "zip", "open", "super",
]);
const RUST_KEYWORDS = new Set([
  "as", "async", "await", "break", "const", "continue", "crate", "dyn",
  "else", "enum", "extern", "fn", "for", "if", "impl", "in", "let", "loop",
  "match", "mod", "move", "mut", "pub", "ref", "return", "self", "Self",
  "static", "struct", "super", "trait", "type", "unsafe", "use", "where",
  "while", "true", "false",
]);
const RUST_TYPES = new Set([
  "bool", "char", "str", "String", "i8", "i16", "i32", "i64", "i128",
  "isize", "u8", "u16", "u32", "u64", "u128", "usize", "f32", "f64",
  "Vec", "Option", "Result", "HashMap", "SaberValue",
]);

function highlightPython(source: string): string {
  const pattern = /#[^\n]*|(?:[rRbBuUfF]{0,2})(?:"""[\s\S]*?"""|'''[\s\S]*?'''|"(?:\\.|[^"\\\n])*"|'(?:\\.|[^'\\\n])*')|\b\d+(?:\.\d+)?(?:[eE][+-]?\d+)?\b|\b[A-Za-z_][A-Za-z0-9_]*\b|[^\sA-Za-z0-9_]/g;
  let result = "";
  let last = 0;
  for (const match of source.matchAll(pattern)) {
    const index = match.index ?? 0;
    result += escapeHtml(source.slice(last, index));
    const token = match[0];
    if (token.startsWith("#")) {
      result += `<span class="tok-comment">${escapeHtml(token)}</span>`;
    } else if (/^(?:[rRbBuUfF]{0,2})(?:"""|'''|"|')/.test(token)) {
      result += `<span class="tok-string">${escapeHtml(token)}</span>`;
    } else if (/^\d/.test(token)) {
      result += `<span class="tok-number">${escapeHtml(token)}</span>`;
    } else if (/^[A-Za-z_]/.test(token)) {
      const rest = source.slice(index + token.length);
      if (PYTHON_KEYWORDS.has(token)) {
        result += `<span class="tok-keyword">${escapeHtml(token)}</span>`;
      } else if (PYTHON_BUILTINS.has(token)) {
        result += `<span class="tok-builtin">${escapeHtml(token)}</span>`;
      } else if (/^\s*\(/.test(rest)) {
        result += `<span class="tok-function">${escapeHtml(token)}</span>`;
      } else {
        result += escapeHtml(token);
      }
    } else {
      result += `<span class="tok-punct">${escapeHtml(token)}</span>`;
    }
    last = index + token.length;
  }
  result += escapeHtml(source.slice(last));
  return result;
}

function highlightRust(source: string): string {
  const pattern = /\/\/[^\n]*|\/\*[\s\S]*?\*\/|r#*"[\s\S]*?"#*|b?"(?:\\.|[^"\\])*"|'(?:\\.|[^'\\])'|\b\d+(?:\.\d+)?(?:[eE][+-]?\d+)?(?:[iu](?:8|16|32|64|128|size)|f(?:32|64))?\b|\b[A-Za-z_][A-Za-z0-9_]*\b|[^\sA-Za-z0-9_]/g;
  let result = "";
  let last = 0;
  for (const match of source.matchAll(pattern)) {
    const index = match.index ?? 0;
    result += escapeHtml(source.slice(last, index));
    const token = match[0];
    if (token.startsWith("//") || token.startsWith("/*")) {
      result += `<span class="tok-comment">${escapeHtml(token)}</span>`;
    } else if (token.includes('"') || token.startsWith("'")) {
      result += `<span class="tok-string">${escapeHtml(token)}</span>`;
    } else if (/^\d/.test(token)) {
      result += `<span class="tok-number">${escapeHtml(token)}</span>`;
    } else if (/^[A-Za-z_]/.test(token)) {
      const rest = source.slice(index + token.length);
      if (RUST_KEYWORDS.has(token)) {
        result += `<span class="tok-keyword">${escapeHtml(token)}</span>`;
      } else if (RUST_TYPES.has(token)) {
        result += `<span class="tok-builtin">${escapeHtml(token)}</span>`;
      } else if (/^\s*(?:\(|!|\{)/.test(rest) || /^[A-Z][A-Za-z0-9_]*$/.test(token)) {
        result += `<span class="tok-function">${escapeHtml(token)}</span>`;
      } else {
        result += escapeHtml(token);
      }
    } else {
      result += `<span class="tok-punct">${escapeHtml(token)}</span>`;
    }
    last = index + token.length;
  }
  result += escapeHtml(source.slice(last));
  return result;
}

function highlightJson(source: string): string {
  const pattern = /"(?:\\.|[^"\\])*"|-?\b\d+(?:\.\d+)?(?:[eE][+-]?\d+)?\b|\b(?:true|false|null)\b|[{}[\],:]/g;
  let result = "";
  let last = 0;
  for (const match of source.matchAll(pattern)) {
    const index = match.index ?? 0;
    result += escapeHtml(source.slice(last, index));
    const token = match[0];
    if (token.startsWith('"')) {
      const rest = source.slice(index + token.length);
      const isKey = /^\s*:/.test(rest);
      result += `<span class="${isKey ? "tok-key" : "tok-string"}">${escapeHtml(token)}</span>`;
    } else if (/^(?:true|false|null)$/.test(token)) {
      result += `<span class="tok-keyword">${escapeHtml(token)}</span>`;
    } else if (/^-?\d/.test(token)) {
      result += `<span class="tok-number">${escapeHtml(token)}</span>`;
    } else {
      result += `<span class="tok-punct">${escapeHtml(token)}</span>`;
    }
    last = index + token.length;
  }
  result += escapeHtml(source.slice(last));
  return result;
}

function highlightMarkdown(source: string): string {
  const lines = source.split("\n");
  const rendered = lines.map((line) => {
    if (/^#{1,6}\s/.test(line)) {
      return `<span class="tok-keyword">${escapeHtml(line)}</span>`;
    }
    if (/^\s*(?:[-*+]|\d+\.)\s/.test(line)) {
      const marker = line.match(/^\s*(?:[-*+]|\d+\.)\s/)![0];
      return `<span class="tok-punct">${escapeHtml(marker)}</span>${escapeHtml(line.slice(marker.length))}`;
    }
    if (/^```/.test(line)) {
      return `<span class="tok-comment">${escapeHtml(line)}</span>`;
    }
    return line
      .split(/(`[^`]*`)/g)
      .map((part) =>
        part.startsWith("`") && part.endsWith("`")
          ? `<span class="tok-string">${escapeHtml(part)}</span>`
          : escapeHtml(part),
      )
      .join("");
  });
  return rendered.join("\n");
}

export function highlightCode(source: string, language: CodeLanguage): string {
  switch (language) {
    case "python":
      return highlightPython(source);
    case "rust":
      return highlightRust(source);
    case "json":
      return highlightJson(source);
    case "markdown":
      return highlightMarkdown(source);
    default:
      return escapeHtml(source);
  }
}

export function lineCount(source: string): number {
  if (source.length === 0) return 1;
  let count = 1;
  for (const char of source) {
    if (char === "\n") count += 1;
  }
  return count;
}
