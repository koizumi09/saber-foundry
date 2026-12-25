import { parsePinType } from "./languages";

export type VariableTypePickerMode = "canonical" | "rust";

export interface TypeNode {
  name: string;
  args: TypeNode[];
}

export interface TypeOption {
  value: string;
  label: string;
  description: string;
  keywords: string[];
}

const CANONICAL_OPTIONS: TypeOption[] = [
  { value: "bool", label: "bool", description: "Boolean value", keywords: ["boolean", "true", "false"] },
  { value: "int", label: "int", description: "Signed 64-bit integer", keywords: ["integer", "number"] },
  { value: "float", label: "float", description: "Finite floating-point number", keywords: ["number", "double"] },
  { value: "string", label: "string", description: "UTF-8 text", keywords: ["str", "text"] },
  { value: "bytes", label: "bytes", description: "Byte string", keywords: ["byte", "binary"] },
  { value: "any", label: "any", description: "Any canonical JSON-compatible value", keywords: ["json", "dynamic", "mixed"] },
  { value: "list", label: "list<T>", description: "Ordered list of one element type", keywords: ["array", "vector", "sequence"] },
  { value: "map", label: "map<string, T>", description: "String-keyed map with one value type", keywords: ["dict", "dictionary", "object", "hash"] },
  { value: "queue", label: "queue", description: "Queue resource variable", keywords: ["resource", "channel", "jobs"] },
];

const RUST_OPTIONS: TypeOption[] = [
  { value: "bool", label: "bool", description: "Rust boolean", keywords: ["boolean"] },
  { value: "i8", label: "i8", description: "Signed 8-bit integer → int", keywords: ["integer"] },
  { value: "i16", label: "i16", description: "Signed 16-bit integer → int", keywords: ["integer"] },
  { value: "i32", label: "i32", description: "Signed 32-bit integer → int", keywords: ["integer"] },
  { value: "i64", label: "i64", description: "Signed 64-bit integer → int", keywords: ["integer"] },
  { value: "i128", label: "i128", description: "Signed 128-bit integer → int", keywords: ["integer"] },
  { value: "isize", label: "isize", description: "Pointer-sized signed integer → int", keywords: ["integer"] },
  { value: "u8", label: "u8", description: "Unsigned 8-bit integer → int", keywords: ["integer"] },
  { value: "u16", label: "u16", description: "Unsigned 16-bit integer → int", keywords: ["integer"] },
  { value: "u32", label: "u32", description: "Unsigned 32-bit integer → int", keywords: ["integer"] },
  { value: "u64", label: "u64", description: "Unsigned 64-bit integer → int", keywords: ["integer"] },
  { value: "u128", label: "u128", description: "Unsigned 128-bit integer → int", keywords: ["integer"] },
  { value: "usize", label: "usize", description: "Pointer-sized unsigned integer → int", keywords: ["integer"] },
  { value: "f32", label: "f32", description: "32-bit float → float", keywords: ["float", "number"] },
  { value: "f64", label: "f64", description: "64-bit float → float", keywords: ["float", "number"] },
  { value: "String", label: "String", description: "Owned UTF-8 string → string", keywords: ["str", "text"] },
  { value: "&str", label: "&str", description: "Borrowed UTF-8 string → string", keywords: ["str", "string", "text"] },
  { value: "SaberValue", label: "SaberValue", description: "Dynamic canonical value → any", keywords: ["any", "json", "dynamic"] },
  { value: "Vec", label: "Vec<T>", description: "Growable vector → list<T>", keywords: ["array", "list", "vector"] },
  { value: "HashMap", label: "HashMap<String, T>", description: "Hash map → map<string, T>", keywords: ["map", "dict", "dictionary", "object"] },
  { value: "BTreeMap", label: "BTreeMap<String, T>", description: "Ordered map → map<string, T>", keywords: ["map", "dict", "dictionary", "object", "btree"] },
];

const RUST_CONTAINERS = new Set(["Vec", "HashMap", "BTreeMap"]);
const CANONICAL_CONTAINERS = new Set(["list", "map"]);

export function isContainerTypeNode(
  node: TypeNode,
  mode: VariableTypePickerMode,
): boolean {
  return (mode === "canonical" ? CANONICAL_CONTAINERS : RUST_CONTAINERS).has(node.name);
}

export function defaultChildTypeNode(mode: VariableTypePickerMode): TypeNode {
  return { name: mode === "rust" ? "i32" : "int", args: [] };
}

export function defaultRootTypeNode(mode: VariableTypePickerMode): TypeNode {
  return { name: mode === "rust" ? "i32" : "int", args: [] };
}

export function typeOptionsFor(
  mode: VariableTypePickerMode,
  allowResource: boolean,
): TypeOption[] {
  const options = mode === "rust" ? RUST_OPTIONS : CANONICAL_OPTIONS;
  return allowResource ? options : options.filter((option) => option.value !== "queue");
}

export function filterTypeOptions(
  options: TypeOption[],
  query: string,
): TypeOption[] {
  const trimmed = query.trim().toLowerCase();
  if (!trimmed) return options;
  return options.filter((option) => {
    const haystack = [
      option.value,
      option.label,
      option.description,
      ...option.keywords,
    ]
      .join(" ")
      .toLowerCase();
    return haystack.includes(trimmed);
  });
}

export function parseCanonicalTypeTree(text: string): TypeNode | null {
  const trimmed = text.trim();
  if (!trimmed) return null;
  const parsed = parsePinType(trimmed);
  if (!parsed.ok) return null;
  if (parsed.type.kind === "callable" || parsed.type.kind === "job") {
    return null;
  }
  const convert = (node: { kind: string; args: { kind: string; args: unknown[] }[] }): TypeNode => ({
    name: node.kind,
    args: node.args.map((arg) => convert(arg as { kind: string; args: { kind: string; args: unknown[] }[] })),
  });
  return convert(parsed.type);
}

export function formatCanonicalTypeTree(node: TypeNode): string {
  if (node.name === "list") {
    const child = node.args[0] ?? defaultChildTypeNode("canonical");
    return `list<${formatCanonicalTypeTree(child)}>`;
  }
  if (node.name === "map") {
    const child = node.args[0] ?? defaultChildTypeNode("canonical");
    return `map<string, ${formatCanonicalTypeTree(child)}>`;
  }
  return node.name;
}

class RustTypeTreeParser {
  private pos = 0;

  constructor(private readonly text: string) {}

  parse(): TypeNode | null {
    try {
      const node = this.parseType();
      this.skipWs();
      return this.pos === this.text.length ? node : null;
    } catch {
      return null;
    }
  }

  private skipWs(): void {
    while (this.pos < this.text.length && /\s/.test(this.text[this.pos])) {
      this.pos += 1;
    }
  }

  private identifier(): string {
    this.skipWs();
    const start = this.pos;
    while (this.pos < this.text.length && /[A-Za-z0-9_]/.test(this.text[this.pos])) {
      this.pos += 1;
    }
    if (start === this.pos) throw new Error("expected identifier");
    return this.text.slice(start, this.pos);
  }

  private expect(char: string): void {
    this.skipWs();
    if (this.text[this.pos] !== char) throw new Error(`expected ${char}`);
    this.pos += 1;
  }

  private parseType(): TypeNode {
    this.skipWs();
    if (this.text[this.pos] === "&") {
      this.pos += 1;
      this.skipWs();
      if (this.text[this.pos] === "'") {
        this.pos += 1;
        while (this.pos < this.text.length && /[A-Za-z0-9_]/.test(this.text[this.pos])) {
          this.pos += 1;
        }
      }
      const inner = this.parseType();
      return inner.name === "str" || inner.name === "&str"
        ? { name: "&str", args: [] }
        : inner;
    }
    const name = this.identifier();
    if (name === "Vec" || name === "list") {
      this.expect("<");
      const inner = this.parseType();
      this.expect(">");
      return { name: "Vec", args: [inner] };
    }
    if (name === "HashMap" || name === "BTreeMap" || name === "map") {
      this.expect("<");
      const key = this.parseType();
      if (!["String", "&str", "str", "string"].includes(key.name)) {
        throw new Error("map keys must be String");
      }
      this.expect(",");
      const inner = this.parseType();
      this.expect(">");
      return { name: name === "BTreeMap" ? "BTreeMap" : "HashMap", args: [inner] };
    }
    return { name, args: [] };
  }
}

export function parseRustTypeTree(text: string): TypeNode | null {
  return new RustTypeTreeParser(text).parse();
}

export function formatRustTypeTree(node: TypeNode): string {
  if (node.name === "Vec") {
    const child = node.args[0] ?? defaultChildTypeNode("rust");
    return `Vec<${formatRustTypeTree(child)}>`;
  }
  if (node.name === "HashMap" || node.name === "BTreeMap") {
    const child = node.args[0] ?? defaultChildTypeNode("rust");
    return `${node.name}<String, ${formatRustTypeTree(child)}>`;
  }
  return node.name;
}

export function parseTypeTree(
  mode: VariableTypePickerMode,
  text: string,
): TypeNode | null {
  return mode === "rust"
    ? parseRustTypeTree(text)
    : parseCanonicalTypeTree(text);
}

export function formatTypeTree(
  mode: VariableTypePickerMode,
  node: TypeNode,
): string {
  return mode === "rust"
    ? formatRustTypeTree(node)
    : formatCanonicalTypeTree(node);
}

export function replaceNodeAtPath(
  root: TypeNode,
  path: string,
  replacement: TypeNode,
): TypeNode {
  const segments = path.split(".").slice(1);
  if (segments.length === 0) return replacement;
  const update = (node: TypeNode, index: number): TypeNode => {
    const segment = segments[index];
    const childIndex = Number(segment);
    const child = node.args[childIndex] ?? defaultChildTypeNode("canonical");
    const nextChild = index === segments.length - 1
      ? replacement
      : update(child, index + 1);
    const args = [...node.args];
    args[childIndex] = nextChild;
    return { ...node, args };
  };
  return update(root, 0);
}

export function nodeAtPath(root: TypeNode, path: string): TypeNode | null {
  let current: TypeNode | undefined = root;
  for (const segment of path.split(".").slice(1)) {
    current = current?.args[Number(segment)];
    if (!current) return null;
  }
  return current ?? null;
}

export function containerSyntax(
  mode: VariableTypePickerMode,
  name: string,
): { prefix: string; suffix: string } | null {
  if (mode === "canonical") {
    if (name === "list") return { prefix: "<", suffix: ">" };
    if (name === "map") return { prefix: "<string, ", suffix: ">" };
    return null;
  }
  if (name === "Vec") return { prefix: "<", suffix: ">" };
  if (name === "HashMap" || name === "BTreeMap") {
    return { prefix: "<String, ", suffix: ">" };
  }
  return null;
}
