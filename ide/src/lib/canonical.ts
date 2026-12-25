import { parsePinType, typeContainsResource, type ParsedPinType } from "./languages";

export interface CanonicalOptions {
  /** "json" accepts the JSON bytes forms (UTF-8 string or 0..255 array). */
  source?: "json" | "python";
  path?: string;
}

function formatParsedType(type: ParsedPinType): string {
  if (type.kind === "list") return `list<${formatParsedType(type.args[0])}>`;
  if (type.kind === "map") return `map<string, ${formatParsedType(type.args[0])}>`;
  return type.kind;
}

function isPlainObject(value: unknown): value is Record<string, unknown> {
  return value !== null && typeof value === "object" && !Array.isArray(value);
}

function coerceAny(value: unknown, path: string): unknown {
  if (value === null || typeof value === "boolean" || typeof value === "string") {
    return value;
  }
  if (typeof value === "number") {
    if (!Number.isFinite(value)) {
      throw new Error(`${path}: non-finite float ${String(value)} is not JSON-compatible`);
    }
    if (Number.isInteger(value) && !Number.isSafeInteger(value)) {
      throw new Error(`${path}: integer ${String(value)} is outside the canonical 64-bit range`);
    }
    return value;
  }
  if (Array.isArray(value)) {
    return value.map((item) => coerceAny(item, path));
  }
  if (isPlainObject(value)) {
    const result: Record<string, unknown> = {};
    for (const [key, item] of Object.entries(value)) {
      result[key] = coerceAny(item, path);
    }
    return result;
  }
  throw new Error(`${path}: value of type ${typeof value} is not JSON-compatible for type 'any'`);
}

function coerceValue(
  value: unknown,
  type: ParsedPinType,
  source: "json" | "python",
  path: string,
): unknown {
  if (type.kind === "queue" || type.kind === "callable" || type.kind === "job") {
    throw new Error(`${path}: resource type '${type.kind}' is not a canonical data value`);
  }
  if (type.kind === "bool") {
    if (typeof value !== "boolean") throw new Error(`${path} expects bool, got ${typeof value}`);
    return value;
  }
  if (type.kind === "int") {
    if (typeof value !== "number" || !Number.isInteger(value)) {
      throw new Error(`${path} expects int, got ${typeof value}`);
    }
    if (!Number.isSafeInteger(value)) {
      throw new Error(`${path}: integer ${String(value)} is outside the canonical 64-bit range`);
    }
    return value;
  }
  if (type.kind === "float") {
    if (typeof value !== "number" || !Number.isFinite(value)) {
      throw new Error(`${path} expects float, got ${typeof value}`);
    }
    return value;
  }
  if (type.kind === "string") {
    if (typeof value !== "string") throw new Error(`${path} expects string, got ${typeof value}`);
    return value;
  }
  if (type.kind === "bytes") {
    if (typeof value === "string") return value;
    if (
      source === "json" &&
      Array.isArray(value) &&
      value.every(
        (item) => typeof item === "number" && Number.isInteger(item) && item >= 0 && item <= 255,
      )
    ) {
      return value;
    }
    throw new Error(`${path} expects bytes (JSON string or byte array)`);
  }
  if (type.kind === "list") {
    if (!Array.isArray(value)) {
      throw new Error(`${path} expects ${formatParsedType(type)}, got ${typeof value}`);
    }
    return value.map((item, index) =>
      coerceValue(item, type.args[0], source, `${path}[${index}]`),
    );
  }
  if (type.kind === "map") {
    if (!isPlainObject(value)) {
      throw new Error(`${path} expects ${formatParsedType(type)}, got ${typeof value}`);
    }
    const result: Record<string, unknown> = {};
    for (const [key, item] of Object.entries(value)) {
      result[key] = coerceValue(item, type.args[0], source, `${path}[${JSON.stringify(key)}]`);
    }
    return result;
  }
  if (type.kind === "any") return coerceAny(value, path);
  throw new Error(`${path}: unsupported canonical type '${type.kind}'`);
}

export function coerceCanonicalValue(
  value: unknown,
  typeText: string,
  options: CanonicalOptions = {},
): unknown {
  const parsed = parsePinType(typeText.trim());
  if (!parsed.ok) throw new Error(parsed.error);
  if (typeContainsResource(parsed.type)) {
    throw new Error(
      `resource type '${typeText.trim()}' is not a canonical data value`,
    );
  }
  return coerceValue(
    value,
    parsed.type,
    options.source ?? "python",
    options.path ?? "value",
  );
}
