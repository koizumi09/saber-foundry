export type NodeLanguage = "python" | "rust";

export const SUPPORTED_LANGUAGES: NodeLanguage[] = ["python", "rust"];

const PYTHON_KEYWORDS = new Set([
  "False",
  "None",
  "True",
  "and",
  "as",
  "assert",
  "async",
  "await",
  "break",
  "class",
  "continue",
  "def",
  "del",
  "elif",
  "else",
  "except",
  "finally",
  "for",
  "from",
  "global",
  "if",
  "import",
  "in",
  "is",
  "lambda",
  "nonlocal",
  "not",
  "or",
  "pass",
  "raise",
  "return",
  "try",
  "while",
  "with",
  "yield",
]);

const RUST_KEYWORDS = new Set([
  "as",
  "break",
  "const",
  "continue",
  "crate",
  "else",
  "enum",
  "extern",
  "false",
  "fn",
  "for",
  "if",
  "impl",
  "in",
  "let",
  "loop",
  "match",
  "mod",
  "move",
  "mut",
  "pub",
  "ref",
  "return",
  "self",
  "Self",
  "static",
  "struct",
  "super",
  "trait",
  "true",
  "type",
  "unsafe",
  "use",
  "where",
  "while",
  "async",
  "await",
  "dyn",
  "abstract",
  "become",
  "box",
  "do",
  "final",
  "macro",
  "override",
  "priv",
  "typeof",
  "unsized",
  "virtual",
  "yield",
  "try",
  "union",
  "gen",
]);

export function isNodeLanguage(value: string): value is NodeLanguage {
  return value === "python" || value === "rust";
}

export function languageOrDefault(language: string | undefined): NodeLanguage {
  return language === "rust" ? "rust" : "python";
}

export function languageLabel(language: NodeLanguage): string {
  return language === "rust" ? "Rust" : "Python";
}

export function defaultLanguageVersion(language: NodeLanguage): string {
  return language === "rust" ? "1.85" : "3.14";
}

export function scriptExtension(language: NodeLanguage): ".py" | ".rs" {
  return language === "rust" ? ".rs" : ".py";
}

export function defaultScriptFileName(
  nodeName: string,
  language: NodeLanguage = "python",
): string {
  const trimmed = nodeName.trim();
  return trimmed ? `${trimmed}${scriptExtension(language)}` : "";
}

export function isLanguageKeyword(language: NodeLanguage, value: string): boolean {
  return language === "rust" ? RUST_KEYWORDS.has(value) : PYTHON_KEYWORDS.has(value);
}

const COMMON_IDENTIFIER = /^[A-Za-z_][A-Za-z0-9_]*$/;

export function isLanguageIdentifier(value: string): boolean {
  return COMMON_IDENTIFIER.test(value);
}

export function isPythonIdentifier(value: string): boolean {
  return isLanguageIdentifier(value);
}

export interface ParsedPinType {
  kind: string;
  args: ParsedPinType[];
}

export type PinTypeParseResult =
  | { ok: true; type: ParsedPinType }
  | { ok: false; error: string };

const PRIMITIVE_TYPES = new Set(["bool", "int", "float", "string", "bytes", "any"]);
export const RESOURCE_TYPES = new Set(["queue", "callable", "job"]);

class TypeParser {
  private pos = 0;

  constructor(private readonly text: string) {}

  parse(): PinTypeParseResult {
    this.skipWs();
    const parsed = this.parseType();
    if (!parsed.ok) return parsed;
    this.skipWs();
    if (this.pos !== this.text.length) {
      return this.error(`unexpected trailing input at position ${this.pos + 1}`);
    }
    return { ok: true, type: parsed.type };
  }

  private error(message: string): PinTypeParseResult {
    return { ok: false, error: `Invalid type '${this.text}': ${message}` };
  }

  private skipWs(): void {
    while (this.pos < this.text.length && /\s/.test(this.text[this.pos])) {
      this.pos += 1;
    }
  }

  private expect(char: string): PinTypeParseResult | null {
    this.skipWs();
    if (this.text[this.pos] !== char) {
      return this.error(`expected '${char}' at position ${this.pos + 1}`);
    }
    this.pos += 1;
    return null;
  }

  private identifier(): string {
    this.skipWs();
    const start = this.pos;
    while (this.pos < this.text.length && /[A-Za-z0-9_]/.test(this.text[this.pos])) {
      this.pos += 1;
    }
    return this.text.slice(start, this.pos);
  }

  private parseType(): PinTypeParseResult {
    const name = this.identifier();
    if (!name) {
      return this.error(`expected a type name at position ${this.pos + 1}`);
    }
    if (PRIMITIVE_TYPES.has(name) || RESOURCE_TYPES.has(name)) {
      return { ok: true, type: { kind: name, args: [] } };
    }
    if (name === "list") {
      const open = this.expect("<");
      if (open) return open;
      const item = this.parseType();
      if (!item.ok) return item;
      const close = this.expect(">");
      if (close) return close;
      if (typeContainsResource(item.type)) {
        return this.error("resource types cannot be nested in list or map");
      }
      return { ok: true, type: { kind: "list", args: [item.type] } };
    }
    if (name === "map") {
      const open = this.expect("<");
      if (open) return open;
      const key = this.parseType();
      if (!key.ok) return key;
      if (key.type.kind !== "string") {
        return this.error("map keys must be 'string'");
      }
      const comma = this.expect(",");
      if (comma) return comma;
      const value = this.parseType();
      if (!value.ok) return value;
      const close = this.expect(">");
      if (close) return close;
      if (typeContainsResource(value.type)) {
        return this.error("resource types cannot be nested in list or map");
      }
      return { ok: true, type: { kind: "map", args: [value.type] } };
    }
    return this.error(
      `unsupported type '${name}'; supported types are bool, int, float, string, bytes, any, list<T>, map<string, T>, queue, callable, and job`,
    );
  }
}

export function parsePinType(text: string): PinTypeParseResult {
  return new TypeParser(text).parse();
}

export function typeContainsResource(type: ParsedPinType): boolean {
  return RESOURCE_TYPES.has(type.kind) || type.args.some(typeContainsResource);
}

export function pinTypeUsesResource(typeName: string): boolean {
  const trimmed = typeName.trim();
  if (RESOURCE_TYPES.has(trimmed)) return true;
  const parsed = parsePinType(trimmed);
  return parsed.ok && typeContainsResource(parsed.type);
}

export function validatePinTypeForLanguage(
  language: NodeLanguage,
  typeName: string,
): string | null {
  if (language !== "rust") return null;
  const parsed = parsePinType(typeName);
  if (!parsed.ok) return parsed.error;
  if (typeContainsResource(parsed.type)) {
    return `resource type '${typeName.trim()}' is not allowed on script nodes`;
  }
  return null;
}

function rustTypeOf(parsed: ParsedPinType): string {
  switch (parsed.kind) {
    case "bool":
      return "bool";
    case "int":
      return "i64";
    case "float":
      return "f64";
    case "string":
      return "String";
    case "bytes":
      return "Vec<u8>";
    case "any":
      return "SaberValue";
    case "list":
      return `Vec<${rustTypeOf(parsed.args[0])}>`;
    case "map":
      return `HashMap<String, ${rustTypeOf(parsed.args[0])}>`;
    default:
      return "()";
  }
}

export function rustTypeForPinType(typeName: string): string | null {
  const parsed = parsePinType(typeName.trim());
  if (!parsed.ok) return null;
  return rustTypeOf(parsed.type);
}

export function pinTypeContainsMap(typeName: string): boolean {
  const parsed = parsePinType(typeName.trim());
  if (!parsed.ok) return false;

  const visit = (type: ParsedPinType): boolean =>
    type.kind === "map" || type.args.some(visit);

  return visit(parsed.type);
}
