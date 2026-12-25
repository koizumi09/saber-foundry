import { parsePinType, type ParsedPinType } from "./languages";

export type QueueOnFull = "error" | "wait";
export type VariableLanguage = "python" | "rust";
export type VariableScope = "agnostic" | "language";
export type VariableKind = "queue" | "value";

export interface GraphVariableDef {
  id: string;
  name: string;
  /** Canonical Saber type used for pins and wiring (queue, int, list<int>, ...). */
  type: string;
  scope: VariableScope;
  language: VariableLanguage | null;
  /** Explicit language type for Rust variables; null for Python/agnostic. */
  declaredType: string | null;
  kind: VariableKind;
  capacity: number;
  onFull: QueueOnFull;
  initialValue: unknown;
}

export interface GraphVariableIssue {
  code: string;
  severity: "error" | "warning";
  message: string;
}

export interface GraphVarsParseResult {
  variables: GraphVariableDef[];
  issues: GraphVariableIssue[];
  loaded: boolean;
}

export interface NewGraphVariableInput {
  name: string;
  scope: VariableScope;
  language?: VariableLanguage | null;
  type?: string;
  initialValue?: unknown;
  capacity?: number;
  onFull?: QueueOnFull;
}

export interface GraphVariablePatch {
  capacity?: number;
  onFull?: QueueOnFull;
  initialValue?: unknown;
  type?: string;
  declaredType?: string;
}

export const DEFAULT_QUEUE_CAPACITY = 64;
export const DEFAULT_QUEUE_ON_FULL: QueueOnFull = "error";
export const SUPPORTED_VARIABLE_TYPES = new Set([
  "queue",
  "bool",
  "int",
  "float",
  "string",
  "bytes",
  "any",
  "list",
  "map",
]);
export const SUPPORTED_ON_FULL = new Set<QueueOnFull>(["error", "wait"]);
export const SUPPORTED_VARIABLE_LANGUAGES: VariableLanguage[] = ["python", "rust"];

const RUST_INT_TYPES = new Set([
  "i8",
  "i16",
  "i32",
  "i64",
  "i128",
  "isize",
  "u8",
  "u16",
  "u32",
  "u64",
  "u128",
  "usize",
]);
const RUST_FLOAT_TYPES = new Set(["f32", "f64"]);

function formatParsedType(type: ParsedPinType): string {
  if (type.kind === "list") return `list<${formatParsedType(type.args[0])}>`;
  if (type.kind === "map") return `map<string, ${formatParsedType(type.args[0])}>`;
  return type.kind;
}

export function parseCanonicalValueType(text: string): string {
  const parsed = parsePinType(text.trim());
  if (!parsed.ok) throw new Error(parsed.error);
  if (parsed.type.kind === "queue" || parsed.type.kind === "callable" || parsed.type.kind === "job") {
    throw new Error(
      `type '${text.trim()}' is a resource type; use 'queue' only for queue variables`,
    );
  }
  return formatParsedType(parsed.type);
}

export function inferPythonValueType(value: unknown): string {
  if (value === null || value === undefined) return "any";
  if (typeof value === "boolean") return "bool";
  if (typeof value === "number") {
    return Number.isInteger(value) ? "int" : "float";
  }
  if (typeof value === "string") return "string";
  if (Array.isArray(value)) {
    if (value.length === 0) return "list<any>";
    const itemTypes = new Set(value.map((item) => inferPythonValueType(item)));
    if (itemTypes.size === 1) {
      const itemType = [...itemTypes][0];
      if (itemType !== "any") return `list<${itemType}>`;
    }
    return "list<any>";
  }
  if (typeof value === "object") {
    const entries = Object.entries(value as Record<string, unknown>);
    if (entries.length === 0) return "map<string, any>";
    const valueTypes = new Set(entries.map(([, item]) => inferPythonValueType(item)));
    if (valueTypes.size === 1) {
      const valueType = [...valueTypes][0];
      if (valueType !== "any") return `map<string, ${valueType}>`;
    }
    return "map<string, any>";
  }
  return "any";
}

class RustTypeParser {
  private pos = 0;

  constructor(private readonly text: string) {}

  parse(): string {
    const result = this.parseType();
    this.skipWs();
    if (this.pos !== this.text.length) {
      throw new Error(`unexpected trailing input at position ${this.pos + 1}`);
    }
    return result;
  }

  private skipWs(): void {
    while (this.pos < this.text.length && /\s/.test(this.text[this.pos])) {
      this.pos += 1;
    }
  }

  private peek(): string | null {
    this.skipWs();
    return this.pos < this.text.length ? this.text[this.pos] : null;
  }

  private expect(char: string): void {
    this.skipWs();
    if (this.pos >= this.text.length || this.text[this.pos] !== char) {
      throw new Error(`expected '${char}' at position ${this.pos + 1}`);
    }
    this.pos += 1;
  }

  private identifier(): string {
    this.skipWs();
    const start = this.pos;
    while (this.pos < this.text.length && /[A-Za-z0-9_]/.test(this.text[this.pos])) {
      this.pos += 1;
    }
    if (start === this.pos) {
      throw new Error(`expected a type name at position ${this.pos + 1}`);
    }
    return this.text.slice(start, this.pos);
  }

  private peekIdentifier(): string {
    this.skipWs();
    let pos = this.pos;
    while (pos < this.text.length && /[A-Za-z0-9_]/.test(this.text[pos])) pos += 1;
    return this.text.slice(this.pos, pos);
  }

  private parseType(): string {
    this.skipWs();
    if (this.peek() === "&") {
      this.pos += 1;
      this.skipWs();
      if (this.peek() === "'") {
        this.pos += 1;
        while (this.pos < this.text.length && /[A-Za-z0-9_]/.test(this.text[this.pos])) {
          this.pos += 1;
        }
      }
      return this.parseType();
    }
    const name = this.identifier();
    if (name === "bool") return "bool";
    if (RUST_INT_TYPES.has(name) || name === "int") return "int";
    if (RUST_FLOAT_TYPES.has(name) || name === "float") return "float";
    if (name === "String" || name === "str" || name === "string") return "string";
    if (name === "bytes" || name === "Bytes") return "bytes";
    if (name === "any" || name === "SaberValue") return "any";
    if (name === "Vec" || name === "list") {
      this.expect("<");
      const innerName = this.peekIdentifier();
      const inner = this.parseType();
      this.expect(">");
      if (name === "Vec" && innerName === "u8") return "bytes";
      return `list<${inner}>`;
    }
    if (name === "HashMap" || name === "BTreeMap" || name === "map") {
      this.expect("<");
      const key = this.parseType();
      if (key !== "string") throw new Error("map keys must be String");
      this.expect(",");
      const value = this.parseType();
      this.expect(">");
      return `map<string, ${value}>`;
    }
    throw new Error(
      `unsupported Rust type '${name}'; supported types include bool, integer types, float types, String/&str, Vec<T>, HashMap<String, T>, and BTreeMap<String, T>`,
    );
  }
}

export function parseRustVariableType(text: string): string {
  if (!text.trim()) throw new Error("Rust variables require an explicit type");
  return new RustTypeParser(text.trim()).parse();
}

export function defaultValueForType(typeName: string): unknown {
  const canonical = parseCanonicalValueType(typeName);
  if (canonical === "bool") return false;
  if (canonical === "int") return 0;
  if (canonical === "float") return 0;
  if (canonical === "string") return "";
  if (canonical === "bytes") return "";
  if (canonical === "any") return null;
  if (canonical.startsWith("list<")) return [];
  if (canonical.startsWith("map<")) return {};
  throw new Error(`unsupported variable type '${typeName}'`);
}

function coerceValue(value: unknown, type: ParsedPinType, path: string): unknown {
  if (type.kind === "any") return value;
  if (type.kind === "bool") {
    if (typeof value !== "boolean") throw new Error(`${path} must be bool`);
    return value;
  }
  if (type.kind === "int") {
    if (typeof value !== "number" || !Number.isInteger(value)) {
      throw new Error(`${path} must be int`);
    }
    return value;
  }
  if (type.kind === "float") {
    if (typeof value !== "number" || Number.isNaN(value)) {
      throw new Error(`${path} must be float`);
    }
    return value;
  }
  if (type.kind === "string") {
    if (typeof value !== "string") throw new Error(`${path} must be string`);
    return value;
  }
  if (type.kind === "bytes") {
    if (typeof value === "string") return value;
    if (
      Array.isArray(value) &&
      value.every(
        (item) => typeof item === "number" && Number.isInteger(item) && item >= 0 && item <= 255,
      )
    ) {
      return value;
    }
    throw new Error(`${path} must be bytes (JSON string or byte array)`);
  }
  if (type.kind === "list") {
    if (!Array.isArray(value)) throw new Error(`${path} must be a list`);
    return value.map((item, index) =>
      coerceValue(item, type.args[0], `${path}[${index}]`),
    );
  }
  if (type.kind === "map") {
    if (!value || typeof value !== "object" || Array.isArray(value)) {
      throw new Error(`${path} must be a map`);
    }
    const result: Record<string, unknown> = {};
    for (const [key, item] of Object.entries(value as Record<string, unknown>)) {
      result[key] = coerceValue(item, type.args[0], `${path}[${JSON.stringify(key)}]`);
    }
    return result;
  }
  throw new Error(`unsupported variable type '${type.kind}'`);
}

export function coerceValueForType(value: unknown, typeName: string): unknown {
  const parsed = parsePinType(typeName.trim());
  if (!parsed.ok) throw new Error(parsed.error);
  if (parsed.type.kind === "queue" || parsed.type.kind === "callable" || parsed.type.kind === "job") {
    throw new Error(`type '${typeName.trim()}' is a resource type`);
  }
  return coerceValue(value, parsed.type, "value");
}

function pushIssue(issues: GraphVariableIssue[], code: string, message: string): void {
  issues.push({ code, severity: "error", message: `flow.vars: ${message}` });
}

export function parseGraphVarsDetailed(raw: string | null): GraphVarsParseResult {
  if (raw === null) {
    return { variables: [], issues: [], loaded: false };
  }
  const issues: GraphVariableIssue[] = [];
  let parsed: unknown;
  try {
    parsed = JSON.parse(raw);
  } catch (error) {
    pushIssue(
      issues,
      "vars-invalid",
      `invalid graph variables JSON: ${error instanceof Error ? error.message : String(error)}`,
    );
    return { variables: [], issues, loaded: true };
  }
  if (!parsed || typeof parsed !== "object" || Array.isArray(parsed)) {
    pushIssue(issues, "vars-invalid", "root must be a JSON object");
    return { variables: [], issues, loaded: true };
  }
  const root = parsed as Record<string, unknown>;
  if ((root.version ?? 1) !== 1) {
    pushIssue(issues, "vars-version", `unsupported vars version ${JSON.stringify(root.version)}`);
  }
  const vars = root.variables ?? [];
  if (!Array.isArray(vars)) {
    pushIssue(issues, "vars-invalid", "'variables' must be an array");
    return { variables: [], issues, loaded: true };
  }
  const result: GraphVariableDef[] = [];
  const seenIds = new Set<string>();
  const seenNames = new Set<string>();
  vars.forEach((item, index) => {
    if (!item || typeof item !== "object" || Array.isArray(item)) {
      pushIssue(issues, "vars-invalid", `variables[${index}] must be an object`);
      return;
    }
    const obj = item as Record<string, unknown>;
    const id = typeof obj.id === "string" ? obj.id.trim() : "";
    const name = typeof obj.name === "string" ? obj.name.trim() : "";
    if (!id) {
      pushIssue(issues, "vars-invalid", `variables[${index}].id must be a non-empty string`);
      return;
    }
    if (!name) {
      pushIssue(issues, "vars-invalid", `variable '${id}' needs a non-empty name`);
      return;
    }
    if (seenIds.has(id) || seenNames.has(name)) {
      pushIssue(issues, "vars-duplicate", `duplicate variable id '${id}' or name '${name}'`);
      return;
    }
    const rawLanguage = obj.language;
    let language: VariableLanguage | null = null;
    if (rawLanguage !== undefined && rawLanguage !== null) {
      if (rawLanguage === "python" || rawLanguage === "rust") {
        language = rawLanguage;
      } else {
        pushIssue(
          issues,
          "vars-language",
          `variable '${name}' has unsupported language ${JSON.stringify(rawLanguage)}; supported languages are: python, rust`,
        );
        return;
      }
    }
    const init =
      obj.initializer && typeof obj.initializer === "object" && !Array.isArray(obj.initializer)
        ? (obj.initializer as Record<string, unknown>)
        : {};
    if (
      obj.initializer !== undefined &&
      (!obj.initializer || typeof obj.initializer !== "object" || Array.isArray(obj.initializer))
    ) {
      pushIssue(issues, "vars-initializer", `variable '${name}' initializer must be an object`);
      return;
    }
    const rawType = obj.type;
    if (language === null && rawType === "queue") {
      const rawCapacity = init.capacity;
      let capacity = DEFAULT_QUEUE_CAPACITY;
      if (rawCapacity !== undefined) {
        if (typeof rawCapacity === "number" && Number.isInteger(rawCapacity) && rawCapacity > 0) {
          capacity = rawCapacity;
        } else {
          pushIssue(issues, "vars-capacity", `variable '${name}' capacity must be a positive integer`);
        }
      }
      const rawOnFull = init.onFull;
      let onFull: QueueOnFull = DEFAULT_QUEUE_ON_FULL;
      if (rawOnFull !== undefined) {
        if (rawOnFull === "error" || rawOnFull === "wait") {
          onFull = rawOnFull;
        } else {
          pushIssue(issues, "vars-on-full", `variable '${name}' onFull must be one of: error, wait`);
        }
      }
      seenIds.add(id);
      seenNames.add(name);
      result.push({
        id,
        name,
        type: "queue",
        scope: "agnostic",
        language: null,
        declaredType: null,
        kind: "queue",
        capacity,
        onFull,
        initialValue: null,
      });
      return;
    }

    const rawValue = init.value;
    if (language === "python") {
      if (rawType !== undefined && typeof rawType !== "string") {
        pushIssue(issues, "vars-type", `variable '${name}' type must be a string`);
        return;
      }
      const value = rawValue === undefined ? null : rawValue;
      const inferred = inferPythonValueType(value);
      if (
        typeof rawType === "string" &&
        rawType.trim() &&
        rawType.trim() !== "any" &&
        rawType.trim() !== inferred
      ) {
        pushIssue(
          issues,
          "vars-type",
          `Python variable '${name}' type is inferred from its initializer value as '${inferred}', not '${rawType.trim()}'`,
        );
        return;
      }
      let initialValue: unknown;
      try {
        initialValue = coerceValueForType(value, inferred);
      } catch (error) {
        pushIssue(
          issues,
          "vars-value",
          `variable '${name}' initializer value is invalid: ${error instanceof Error ? error.message : String(error)}`,
        );
        return;
      }
      seenIds.add(id);
      seenNames.add(name);
      result.push({
        id,
        name,
        type: inferred,
        scope: "language",
        language: "python",
        declaredType: null,
        kind: "value",
        capacity: DEFAULT_QUEUE_CAPACITY,
        onFull: DEFAULT_QUEUE_ON_FULL,
        initialValue,
      });
      return;
    }

    if (language === "rust") {
      if (typeof rawType !== "string" || !rawType.trim()) {
        pushIssue(issues, "vars-type", `Rust variable '${name}' needs an explicit type`);
        return;
      }
      let canonical: string;
      try {
        canonical = parseRustVariableType(rawType);
      } catch (error) {
        pushIssue(
          issues,
          "vars-type",
          `Rust variable '${name}' has invalid type '${rawType}': ${error instanceof Error ? error.message : String(error)}`,
        );
        return;
      }
      const value = rawValue === undefined ? defaultValueForType(canonical) : rawValue;
      let initialValue: unknown;
      try {
        initialValue = coerceValueForType(value, canonical);
      } catch (error) {
        pushIssue(
          issues,
          "vars-value",
          `Rust variable '${name}' initializer value is invalid: ${error instanceof Error ? error.message : String(error)}`,
        );
        return;
      }
      seenIds.add(id);
      seenNames.add(name);
      result.push({
        id,
        name,
        type: canonical,
        scope: "language",
        language: "rust",
        declaredType: rawType.trim(),
        kind: "value",
        capacity: DEFAULT_QUEUE_CAPACITY,
        onFull: DEFAULT_QUEUE_ON_FULL,
        initialValue,
      });
      return;
    }

    // Language-agnostic value variable.
    if (typeof rawType !== "string" || !rawType.trim()) {
      pushIssue(issues, "vars-type", `variable '${name}' needs a type`);
      return;
    }
    let canonical: string;
    try {
      canonical = parseCanonicalValueType(rawType);
    } catch (error) {
      pushIssue(
        issues,
        "vars-type",
        `variable '${name}' has unsupported type '${rawType}': ${error instanceof Error ? error.message : String(error)}`,
      );
      return;
    }
    const value = rawValue === undefined ? defaultValueForType(canonical) : rawValue;
    let initialValue: unknown;
    try {
      initialValue = coerceValueForType(value, canonical);
    } catch (error) {
      pushIssue(
        issues,
        "vars-value",
        `variable '${name}' initializer value is invalid: ${error instanceof Error ? error.message : String(error)}`,
      );
      return;
    }
    seenIds.add(id);
    seenNames.add(name);
    result.push({
      id,
      name,
      type: canonical,
      scope: "agnostic",
      language: null,
      declaredType: null,
      kind: "value",
      capacity: DEFAULT_QUEUE_CAPACITY,
      onFull: DEFAULT_QUEUE_ON_FULL,
      initialValue,
    });
  });
  return { variables: result, issues, loaded: true };
}

export function parseGraphVars(raw: string | null): GraphVariableDef[] {
  return parseGraphVarsDetailed(raw).variables;
}

function serializeVariable(variable: GraphVariableDef): Record<string, unknown> {
  if (variable.kind === "queue") {
    return {
      id: variable.id,
      name: variable.name,
      type: "queue",
      initializer: {
        kind: "queue",
        capacity: variable.capacity,
        onFull: variable.onFull ?? DEFAULT_QUEUE_ON_FULL,
      },
    };
  }
  if (variable.language === "python") {
    return {
      id: variable.id,
      name: variable.name,
      language: "python",
      initializer: { kind: "value", value: variable.initialValue ?? null },
    };
  }
  if (variable.language === "rust") {
    return {
      id: variable.id,
      name: variable.name,
      language: "rust",
      type: variable.declaredType ?? variable.type,
      initializer: { kind: "value", value: variable.initialValue ?? null },
    };
  }
  return {
    id: variable.id,
    name: variable.name,
    type: variable.type,
    initializer: { kind: "value", value: variable.initialValue ?? null },
  };
}

export function serializeGraphVars(variables: GraphVariableDef[]): string {
  return `${JSON.stringify(
    {
      version: 1,
      variables: variables.map(serializeVariable),
    },
    null,
    2,
  )}\n`;
}

export function validateGraphVariableName(
  variables: GraphVariableDef[],
  name: string,
  excludeId?: string,
): string | null {
  const trimmed = name.trim();
  if (!trimmed) return "Variable name is required.";
  if (variables.some((variable) => variable.id !== excludeId && variable.name === trimmed)) {
    return `A graph variable named '${trimmed}' already exists.`;
  }
  return null;
}

export function validateGraphVariableCapacity(capacity: number): string | null {
  if (!Number.isInteger(capacity) || capacity < 1) {
    return "Queue capacity must be a positive integer.";
  }
  return null;
}

export function buildGraphVariable(
  input: NewGraphVariableInput,
  id: string,
): GraphVariableDef {
  const name = input.name.trim();
  if (!name) throw new Error("Variable name is required.");
  if (input.scope === "agnostic") {
    const typeText = (input.type ?? "").trim();
    if (!typeText) throw new Error("Variable type is required.");
    if (typeText === "queue") {
      const capacity = input.capacity ?? DEFAULT_QUEUE_CAPACITY;
      const capacityError = validateGraphVariableCapacity(capacity);
      if (capacityError) throw new Error(capacityError);
      const onFull = input.onFull ?? DEFAULT_QUEUE_ON_FULL;
      if (!SUPPORTED_ON_FULL.has(onFull)) throw new Error("onFull must be 'error' or 'wait'.");
      return {
        id,
        name,
        type: "queue",
        scope: "agnostic",
        language: null,
        declaredType: null,
        kind: "queue",
        capacity,
        onFull,
        initialValue: null,
      };
    }
    const canonical = parseCanonicalValueType(typeText);
    const value = input.initialValue === undefined ? defaultValueForType(canonical) : input.initialValue;
    const initialValue = coerceValueForType(value, canonical);
    return {
      id,
      name,
      type: canonical,
      scope: "agnostic",
      language: null,
      declaredType: null,
      kind: "value",
      capacity: DEFAULT_QUEUE_CAPACITY,
      onFull: DEFAULT_QUEUE_ON_FULL,
      initialValue,
    };
  }
  const language = input.language;
  if (language !== "python" && language !== "rust") {
    throw new Error("Language-specific variables need a language.");
  }
  if (language === "python") {
    const value = input.initialValue === undefined ? null : input.initialValue;
    const inferred = inferPythonValueType(value);
    const initialValue = coerceValueForType(value, inferred);
    return {
      id,
      name,
      type: inferred,
      scope: "language",
      language: "python",
      declaredType: null,
      kind: "value",
      capacity: DEFAULT_QUEUE_CAPACITY,
      onFull: DEFAULT_QUEUE_ON_FULL,
      initialValue,
    };
  }
  const declaredType = (input.type ?? "").trim();
  if (!declaredType) throw new Error("Rust variables require an explicit type.");
  const canonical = parseRustVariableType(declaredType);
  const value = input.initialValue === undefined ? defaultValueForType(canonical) : input.initialValue;
  const initialValue = coerceValueForType(value, canonical);
  return {
    id,
    name,
    type: canonical,
    scope: "language",
    language: "rust",
    declaredType,
    kind: "value",
    capacity: DEFAULT_QUEUE_CAPACITY,
    onFull: DEFAULT_QUEUE_ON_FULL,
    initialValue,
  };
}

export function renameGraphVariable(
  variables: GraphVariableDef[],
  id: string,
  name: string,
): GraphVariableDef[] {
  const trimmed = name.trim();
  const error = validateGraphVariableName(variables, trimmed, id);
  if (error) throw new Error(error);
  return variables.map((variable) =>
    variable.id === id ? { ...variable, name: trimmed } : variable,
  );
}

export function updateGraphVariable(
  variables: GraphVariableDef[],
  id: string,
  patch: GraphVariablePatch,
): GraphVariableDef[] {
  const current = variables.find((variable) => variable.id === id);
  if (!current) throw new Error("Graph variable no longer exists.");
  if (current.kind === "queue") {
    if (patch.capacity !== undefined) {
      const capacityError = validateGraphVariableCapacity(patch.capacity);
      if (capacityError) throw new Error(capacityError);
    }
    if (patch.onFull !== undefined && !SUPPORTED_ON_FULL.has(patch.onFull)) {
      throw new Error("onFull must be 'error' or 'wait'.");
    }
    return variables.map((variable) =>
      variable.id === id
        ? {
            ...variable,
            ...(patch.capacity !== undefined ? { capacity: patch.capacity } : {}),
            ...(patch.onFull !== undefined ? { onFull: patch.onFull } : {}),
          }
        : variable,
    );
  }
  let next: GraphVariableDef;
  if (current.language === "python") {
    const value = patch.initialValue !== undefined ? patch.initialValue : current.initialValue;
    const inferred = inferPythonValueType(value);
    const initialValue = coerceValueForType(value, inferred);
    next = { ...current, type: inferred, initialValue };
  } else if (current.language === "rust") {
    const declaredType = (patch.declaredType ?? patch.type ?? current.declaredType ?? current.type).trim();
    if (!declaredType) throw new Error("Rust variables require an explicit type.");
    const canonical = parseRustVariableType(declaredType);
    const typeChanged = canonical !== current.type || declaredType !== (current.declaredType ?? current.type);
    const value = patch.initialValue !== undefined ? patch.initialValue : current.initialValue;
    let initialValue: unknown;
    try {
      initialValue = coerceValueForType(value, canonical);
    } catch (error) {
      if (patch.initialValue === undefined && typeChanged) {
        initialValue = defaultValueForType(canonical);
      } else {
        throw error;
      }
    }
    next = { ...current, type: canonical, declaredType, initialValue };
  } else {
    const typeText = (patch.type ?? current.type).trim();
    const canonical = parseCanonicalValueType(typeText);
    const typeChanged = canonical !== current.type;
    const value = patch.initialValue !== undefined ? patch.initialValue : current.initialValue;
    let initialValue: unknown;
    try {
      initialValue = coerceValueForType(value, canonical);
    } catch (error) {
      if (patch.initialValue === undefined && typeChanged) {
        initialValue = defaultValueForType(canonical);
      } else {
        throw error;
      }
    }
    next = { ...current, type: canonical, initialValue };
  }
  return variables.map((variable) => (variable.id === id ? next : variable));
}

export function removeGraphVariable(
  variables: GraphVariableDef[],
  id: string,
): GraphVariableDef[] {
  return variables.filter((variable) => variable.id !== id);
}

export function variableCategoryLabel(variable: GraphVariableDef): string {
  if (variable.language === "python") return "Python";
  if (variable.language === "rust") return "Rust";
  return "Language agnostic";
}

export function variableTypeLabel(variable: GraphVariableDef): string {
  if (variable.language === "rust" && variable.declaredType) {
    return `${variable.declaredType} (${variable.type})`;
  }
  return variable.type;
}
