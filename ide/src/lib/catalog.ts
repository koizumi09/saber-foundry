import { coerceCanonicalValue } from "./canonical";
import { TESTS_FILE, indexTestSuites } from "./testsFile";
import {
  isLanguageIdentifier,
  isLanguageKeyword,
  isNodeLanguage,
  pinTypeUsesResource,
  validatePinTypeForLanguage,
} from "./languages";
import type {
  CatalogIssue,
  ExecSpec,
  FileEntry,
  NodeDefinition,
  NodeIssue,
  NodeTestSuite,
  PinSpec,
  ProjectModel,
  ScriptCheckResult,
  Severity,
  WorkspaceFiles,
} from "./types";

export const SABER_FILE = ".saber";

export interface CatalogHelpers {
  readTextFile(relativePath: string): Promise<string>;
  checkNodeCompiles(catalogPath: string, nodeName: string): Promise<ScriptCheckResult>;
}

const SCRIPT_REQUIRED = ["language", "languageVersion", "script", "exec", "inputs", "outputs"];
const SCRIPT_ALLOWED = new Set([...SCRIPT_REQUIRED, "error", "kind", "files"]);
const GRAPH_REQUIRED = ["kind", "graph", "exec", "inputs", "outputs"];
const GRAPH_ALLOWED = new Set([...GRAPH_REQUIRED, "error"]);
const RESERVED_NAMES = new Set([
  "start",
  "branch",
  "return",
  "literal",
  "fork",
  "join",
  "sequence",
  "emit",
  "listen",
  "var",
  "var_set",
  "queue_add",
  "queue_pop",
  "queue_close",
  "queue_wait",
  "activation",
  "callable_runner",
  "await",
  "break_tuple",
]);

export const BUILTIN_NODES: NodeDefinition[] = [
  {
    name: "start",
    kind: "builtin",
    language: null,
    languageVersion: null,
    script: null,
    graph: null,
    exec: { in: 0, out: 1 },
    inputs: [],
    outputs: [],
    error: null,
    catalogPath: null,
    directory: "",
    issues: [],
  },
  {
    name: "branch",
    kind: "builtin",
    language: null,
    languageVersion: null,
    script: null,
    graph: null,
    exec: { in: 1, out: 2 },
    inputs: [{ name: "condition", type: "bool" }],
    outputs: [],
    error: null,
    catalogPath: null,
    directory: "",
    issues: [],
  },
  {
    name: "return",
    kind: "builtin",
    language: null,
    languageVersion: null,
    script: null,
    graph: null,
    exec: { in: 1, out: 0 },
    inputs: [],
    outputs: [],
    error: null,
    catalogPath: null,
    directory: "",
    issues: [],
  },
  {
    name: "literal",
    kind: "builtin",
    language: null,
    languageVersion: null,
    script: null,
    graph: null,
    exec: { in: 0, out: 0 },
    inputs: [],
    outputs: [{ name: "value", type: "string" }],
    error: null,
    catalogPath: null,
    directory: "",
    issues: [],
  },
  {
    name: "fork",
    kind: "builtin",
    language: null,
    languageVersion: null,
    script: null,
    graph: null,
    exec: { in: 1, out: 2 },
    inputs: [],
    outputs: [],
    error: null,
    catalogPath: null,
    directory: "",
    issues: [],
  },
  {
    name: "join",
    kind: "builtin",
    language: null,
    languageVersion: null,
    script: null,
    graph: null,
    exec: { in: 2, out: 1 },
    inputs: [],
    outputs: [],
    error: null,
    catalogPath: null,
    directory: "",
    issues: [],
  },
  {
    name: "sequence",
    kind: "builtin",
    language: null,
    languageVersion: null,
    script: null,
    graph: null,
    exec: { in: 1, out: 2 },
    inputs: [],
    outputs: [],
    error: null,
    catalogPath: null,
    directory: "",
    issues: [],
  },
  {
    name: "emit",
    kind: "builtin",
    language: null,
    languageVersion: null,
    script: null,
    graph: null,
    exec: { in: 1, out: 1 },
    inputs: [{ name: "payload", type: "any" }],
    outputs: [],
    error: null,
    catalogPath: null,
    directory: "",
    issues: [],
  },
  {
    name: "listen",
    kind: "builtin",
    language: null,
    languageVersion: null,
    script: null,
    graph: null,
    exec: { in: 0, out: 1 },
    inputs: [],
    outputs: [{ name: "payload", type: "any" }],
    error: null,
    catalogPath: null,
    directory: "",
    issues: [],
  },
  {
    name: "var",
    kind: "builtin",
    language: null,
    languageVersion: null,
    script: null,
    graph: null,
    exec: { in: 0, out: 0 },
    inputs: [],
    outputs: [{ name: "value", type: "queue" }],
    error: null,
    catalogPath: null,
    directory: "",
    issues: [],
  },
  {
    name: "var_set",
    kind: "builtin",
    language: null,
    languageVersion: null,
    script: null,
    graph: null,
    exec: { in: 1, out: 1 },
    inputs: [{ name: "value", type: "any" }],
    outputs: [{ name: "value", type: "any" }],
    error: null,
    catalogPath: null,
    directory: "",
    issues: [],
  },
  {
    name: "queue_add",
    kind: "builtin",
    language: null,
    languageVersion: null,
    script: null,
    graph: null,
    exec: { in: 1, out: 1 },
    inputs: [{ name: "queue", type: "queue" }, { name: "callable", type: "callable" }],
    outputs: [{ name: "job", type: "job" }],
    error: { name: "error", type: "string" },
    catalogPath: null,
    directory: "",
    issues: [],
  },
  {
    name: "queue_pop",
    kind: "builtin",
    language: null,
    languageVersion: null,
    script: null,
    graph: null,
    exec: { in: 1, out: 1 },
    inputs: [{ name: "queue", type: "queue" }],
    outputs: [{ name: "callable", type: "callable" }],
    error: { name: "error", type: "string" },
    catalogPath: null,
    directory: "",
    issues: [],
  },
  {
    name: "queue_close",
    kind: "builtin",
    language: null,
    languageVersion: null,
    script: null,
    graph: null,
    exec: { in: 1, out: 1 },
    inputs: [{ name: "queue", type: "queue" }],
    outputs: [],
    error: null,
    catalogPath: null,
    directory: "",
    issues: [],
  },
  {
    name: "queue_wait",
    kind: "builtin",
    language: null,
    languageVersion: null,
    script: null,
    graph: null,
    exec: { in: 1, out: 1 },
    inputs: [{ name: "queue", type: "queue" }],
    outputs: [
      { name: "state", type: "string" },
      { name: "length", type: "int" },
      { name: "revision", type: "int" },
    ],
    error: null,
    catalogPath: null,
    directory: "",
    issues: [],
  },
  {
    name: "activation",
    kind: "builtin",
    language: null,
    languageVersion: null,
    script: null,
    graph: null,
    exec: { in: 1, out: 3 },
    inputs: [{ name: "queue", type: "queue" }],
    outputs: [
      { name: "state", type: "string" },
      { name: "length", type: "int" },
      { name: "revision", type: "int" },
    ],
    error: null,
    catalogPath: null,
    directory: "",
    issues: [],
  },
  {
    name: "callable_runner",
    kind: "builtin",
    language: null,
    languageVersion: null,
    script: null,
    graph: null,
    exec: { in: 1, out: 1 },
    inputs: [{ name: "callable", type: "callable" }],
    outputs: [],
    error: null,
    catalogPath: null,
    directory: "",
    issues: [],
  },
  {
    name: "await",
    kind: "builtin",
    language: null,
    languageVersion: null,
    script: null,
    graph: null,
    exec: { in: 1, out: 2 },
    inputs: [{ name: "job", type: "job" }],
    outputs: [{ name: "result", type: "any" }, { name: "error", type: "string" }],
    error: null,
    catalogPath: null,
    directory: "",
    issues: [],
  },
  {
    name: "break_tuple",
    kind: "builtin",
    language: null,
    languageVersion: null,
    script: null,
    graph: null,
    exec: { in: 0, out: 0 },
    inputs: [{ name: "tuple", type: "any" }],
    outputs: [{ name: "item0", type: "any" }, { name: "item1", type: "any" }],
    error: null,
    catalogPath: null,
    directory: "",
    issues: [],
  },
];

export function normalizeRelativePath(input: string): string {
  const parts: string[] = [];
  for (const part of input.replace(/\\/g, "/").split("/")) {
    if (!part || part === ".") continue;
    if (part === "..") {
      if (parts.length > 0 && parts[parts.length - 1] !== "..") {
        parts.pop();
      } else {
        parts.push("..");
      }
    } else {
      parts.push(part);
    }
  }
  return parts.join("/");
}

export function isAbsolutePath(value: string): boolean {
  return value.startsWith("/") || /^[A-Za-z]:[\\/]/.test(value);
}

export function parentDirectory(relativePath: string): string {
  const normalized = normalizeRelativePath(relativePath);
  const index = normalized.lastIndexOf("/");
  return index === -1 ? "" : normalized.slice(0, index);
}

export function basename(relativePath: string): string {
  const normalized = normalizeRelativePath(relativePath);
  const index = normalized.lastIndexOf("/");
  return index === -1 ? normalized : normalized.slice(index + 1);
}

export function resolveRelative(directory: string, relative: string): string {
  return normalizeRelativePath(directory ? `${directory}/${relative}` : relative);
}

export function escapesRoot(relativePath: string): boolean {
  return relativePath === ".." || relativePath.startsWith("../");
}

export function getHighestSeverity(issues: NodeIssue[]): Severity | null {
  if (issues.some((issue) => issue.severity === "error")) return "error";
  if (issues.some((issue) => issue.severity === "warning")) return "warning";
  return null;
}

function addIssue(
  issues: NodeIssue[],
  severity: Severity,
  code: string,
  message: string,
): void {
  issues.push({ severity, code, message });
}

function asString(value: unknown): string | null {
  return typeof value === "string" && value.trim().length > 0 ? value : null;
}

function isNonNegativeInt(value: unknown): value is number {
  return typeof value === "number" && Number.isInteger(value) && value >= 0;
}

function checkKeys(
  raw: Record<string, unknown>,
  required: string[],
  allowed: Set<string>,
  issues: NodeIssue[],
): void {
  const keys = new Set(Object.keys(raw));
  const missing = required.filter((key) => !keys.has(key));
  if (missing.length > 0) {
    addIssue(
      issues,
      "error",
      "missing-fields",
      `missing required field(s): ${missing.join(", ")}`,
    );
  }
  const unknown = [...keys].filter((key) => !allowed.has(key));
  if (unknown.length > 0) {
    addIssue(
      issues,
      "error",
      "unknown-fields",
      `unknown field(s): ${unknown.sort().join(", ")}`,
    );
  }
}

function parseExec(raw: unknown, issues: NodeIssue[]): ExecSpec {
  if (!raw || typeof raw !== "object" || Array.isArray(raw)) {
    addIssue(issues, "error", "invalid-exec", "exec must be an object");
    return { in: 0, out: 0 };
  }
  const obj = raw as Record<string, unknown>;
  for (const key of Object.keys(obj)) {
    if (key !== "in" && key !== "out") {
      addIssue(issues, "error", "unknown-fields", `exec has unknown field '${key}'`);
    }
  }
  let execIn = 0;
  let execOut = 0;
  if (!isNonNegativeInt(obj.in)) {
    addIssue(issues, "error", "invalid-exec", "exec.in must be a non-negative integer");
  } else {
    execIn = obj.in;
  }
  if (!isNonNegativeInt(obj.out)) {
    addIssue(issues, "error", "invalid-exec", "exec.out must be a non-negative integer");
  } else {
    execOut = obj.out;
  }
  return { in: execIn, out: execOut };
}

function parsePins(
  raw: unknown,
  field: string,
  issues: NodeIssue[],
  allowDefaults: boolean,
): PinSpec[] {
  if (!Array.isArray(raw)) {
    addIssue(issues, "error", "invalid-pins", `${field} must be an array`);
    return [];
  }
  const pins: PinSpec[] = [];
  const seen = new Set<string>();
  raw.forEach((value, index) => {
    const context = `${field}[${index}]`;
    if (!value || typeof value !== "object" || Array.isArray(value)) {
      addIssue(issues, "error", "invalid-pin", `${context} must be an object`);
      return;
    }
    const obj = value as Record<string, unknown>;
    for (const key of Object.keys(obj)) {
      if (key !== "name" && key !== "type" && key !== "default") {
        addIssue(issues, "error", "unknown-fields", `${context} has unknown field '${key}'`);
      }
    }
    const name = asString(obj.name);
    const type = asString(obj.type);
    if (!name) {
      addIssue(issues, "error", "invalid-pin", `${context}.name must be a non-empty string`);
    }
    if (!type) {
      addIssue(issues, "error", "invalid-pin", `${context}.type must be a non-empty string`);
    }
    if (!name || !type) return;
    if (seen.has(name)) {
      addIssue(issues, "error", "duplicate-pin", `${field} has duplicate pin name '${name}'`);
    }
    seen.add(name);
    if (!("default" in obj)) {
      pins.push({ name, type });
      return;
    }
    if (!allowDefaults) {
      addIssue(
        issues,
        "error",
        "default-not-allowed",
        `${context}.default: defaults are only allowed on input pins`,
      );
      pins.push({ name, type });
      return;
    }
    try {
      const canonical = coerceCanonicalValue(obj.default, type, {
        source: "json",
        path: `${context}.default`,
      });
      pins.push({ name, type, hasDefault: true, default: canonical });
    } catch (error) {
      const message = error instanceof Error ? error.message : String(error);
      if (message.includes("resource type")) {
        addIssue(
          issues,
          "error",
          "default-not-allowed",
          `${context}.default: defaults are not allowed on resource-typed pins`,
        );
      } else {
        addIssue(
          issues,
          "error",
          "invalid-default",
          `${context}.default: ${message}`,
        );
      }
      pins.push({ name, type });
    }
  });
  return pins;
}

function parseErrorSpec(
  raw: unknown,
  issues: NodeIssue[],
  exec: ExecSpec,
  outputs: PinSpec[],
): PinSpec | null {
  if (raw === undefined || raw === null) return null;
  if (typeof raw !== "object" || Array.isArray(raw)) {
    addIssue(issues, "error", "invalid-error", "error must be an object or null");
    return null;
  }
  const obj = raw as Record<string, unknown>;
  for (const key of Object.keys(obj)) {
    if (key !== "name" && key !== "type") {
      addIssue(issues, "error", "unknown-fields", `error has unknown field '${key}'`);
    }
  }
  const name = asString(obj.name);
  const type = asString(obj.type);
  if (!name) addIssue(issues, "error", "invalid-error", "error.name must be a non-empty string");
  if (!type) addIssue(issues, "error", "invalid-error", "error.type must be a non-empty string");
  if (!name || !type) return null;
  if (outputs.some((pin) => pin.name === name)) {
    addIssue(
      issues,
      "error",
      "error-name-conflict",
      `error.name '${name}' conflicts with an output pin name`,
    );
  }
  if (exec.in === 0 && exec.out === 0) {
    addIssue(
      issues,
      "error",
      "error-pins-require-exec",
      "error pins require at least one normal exec pin",
    );
  }
  return { name, type };
}

function resolveProjectFile(
  rawValue: unknown,
  field: string,
  directory: string,
  fileSet: Set<string>,
  issues: NodeIssue[],
): string | null {
  const value = asString(rawValue);
  if (!value) {
    addIssue(issues, "error", "invalid-path", `${field} must be a non-empty string`);
    return null;
  }
  if (isAbsolutePath(value)) {
    addIssue(issues, "error", "absolute-path", `${field} must be a relative path`);
    return null;
  }
  const resolved = resolveRelative(directory, value);
  if (escapesRoot(resolved)) {
    addIssue(issues, "error", "path-escape", `${field} must stay inside the project root`);
    return null;
  }
  if (!fileSet.has(resolved)) {
    addIssue(issues, "error", "missing-file", `${field}: file not found: ${resolved}`);
    return resolved;
  }
  return resolved;
}

function parseNodeFiles(
  raw: unknown,
  directory: string,
  existingPaths: Set<string>,
  issues: NodeIssue[],
): string[] {
  if (raw === undefined) return [];
  if (!Array.isArray(raw)) {
    addIssue(issues, "error", "invalid-files", "files must be an array of relative paths");
    return [];
  }
  const files: string[] = [];
  raw.forEach((value, index) => {
    const context = `files[${index}]`;
    if (typeof value !== "string" || !value.trim()) {
      addIssue(issues, "error", "invalid-files", `${context} must be a non-empty string`);
      return;
    }
    if (isAbsolutePath(value)) {
      addIssue(issues, "error", "absolute-path", `${context} must be a relative path`);
      return;
    }
    const resolved = resolveRelative(directory, value);
    const staysInsideCatalog =
      directory === ""
        ? resolved !== ".." && !resolved.startsWith("../")
        : resolved === directory || resolved.startsWith(`${directory}/`);
    if (!staysInsideCatalog) {
      addIssue(
        issues,
        "error",
        "path-escape",
        `${context}: helper path must stay inside the catalog directory`,
      );
      return;
    }
    if (!existingPaths.has(resolved)) {
      addIssue(
        issues,
        "error",
        "missing-file",
        `${context}: path not found: ${resolved}`,
      );
      return;
    }
    files.push(resolved);
  });
  return files;
}

function parseNodeDefinition(
  name: string,
  rawEntry: unknown,
  catalogPath: string,
  fileSet: Set<string>,
  existingPaths: Set<string>,
): NodeDefinition {
  const issues: NodeIssue[] = [];
  const directory = parentDirectory(catalogPath);
  const base: NodeDefinition = {
    name,
    kind: "script",
    language: null,
    languageVersion: null,
    script: null,
    files: [],
    graph: null,
    exec: { in: 0, out: 0 },
    inputs: [],
    outputs: [],
    error: null,
    catalogPath,
    fragmentPath: null,
    directory,
    issues,
  };

  if (!name.trim()) {
    addIssue(issues, "error", "invalid-node-name", "node name must be non-empty");
  }
  if (RESERVED_NAMES.has(name)) {
    addIssue(issues, "error", "reserved-node-name", `node name '${name}' is reserved for a built-in node`);
  }
  if (!rawEntry || typeof rawEntry !== "object" || Array.isArray(rawEntry)) {
    addIssue(issues, "error", "invalid-node", "node metadata must be an object");
    return base;
  }
  const entry = rawEntry as Record<string, unknown>;

  const rawKind = entry.kind ?? "script";
  let kind: "script" | "graph" = "script";
  if (rawKind === "script") {
    kind = "script";
  } else if (rawKind === "graph") {
    kind = "graph";
  } else {
    addIssue(issues, "error", "invalid-kind", "kind must be 'script' or 'graph'");
  }
  base.kind = kind;

  if (kind === "graph") {
    checkKeys(entry, GRAPH_REQUIRED, GRAPH_ALLOWED, issues);
  } else {
    checkKeys(entry, SCRIPT_REQUIRED, SCRIPT_ALLOWED, issues);
  }

  base.exec = parseExec(entry.exec, issues);
  base.inputs = parsePins(entry.inputs, "inputs", issues, true);
  base.outputs = parsePins(entry.outputs, "outputs", issues, false);
  base.error = parseErrorSpec(entry.error, issues, base.exec, base.outputs);

  if (kind === "script") {
    base.language = asString(entry.language);
    base.languageVersion = asString(entry.languageVersion);
    if (!base.language) {
      addIssue(issues, "error", "invalid-language", "language must be a non-empty string");
    } else if (!isNodeLanguage(base.language)) {
      addIssue(
        issues,
        "error",
        "invalid-language",
        `language '${base.language}' is not supported (expected 'python' or 'rust')`,
      );
    } else {
      if (base.language === "rust") {
        if (!isLanguageIdentifier(name)) {
          addIssue(
            issues,
            "error",
            "invalid-node-name",
            `Rust node name '${name}' must be a valid Rust function identifier`,
          );
        } else if (isLanguageKeyword("rust", name)) {
          addIssue(
            issues,
            "error",
            "invalid-node-name",
            `Rust node name '${name}' is a Rust keyword`,
          );
        }
      }
      for (const [side, pins] of [
        ["input", base.inputs],
        ["output", base.outputs],
      ] as const) {
        for (const pin of pins) {
          if (base.language === "rust") {
            const typeError = validatePinTypeForLanguage("rust", pin.type);
            if (typeError) {
              addIssue(
                issues,
                "error",
                "invalid-pin-type",
                `${side} '${pin.name}': ${typeError}`,
              );
            }
          } else if (pinTypeUsesResource(pin.type)) {
            addIssue(
              issues,
              "error",
              "invalid-pin-type",
              `${side} '${pin.name}': resource type '${pin.type}' is not allowed on script nodes`,
            );
          }
        }
      }
    }
    if (!base.languageVersion) {
      addIssue(
        issues,
        "error",
        "invalid-language-version",
        "languageVersion must be a non-empty string",
      );
    }
    base.script = resolveProjectFile(entry.script, "script", directory, fileSet, issues);
    base.files = parseNodeFiles(entry.files, directory, existingPaths, issues);
    return base;
  }

  base.graph = resolveProjectFile(entry.graph, "graph", directory, fileSet, issues);
  if (base.graph && !base.graph.endsWith(".excalidraw")) {
    addIssue(issues, "error", "invalid-graph-path", "graph must point to an .excalidraw file");
  }
  if (!((base.exec.in === 0 && base.exec.out === 0) || (base.exec.in === 1 && base.exec.out === 1))) {
    addIssue(
      issues,
      "error",
      "invalid-graph-exec",
      "graph nodes must have exec in/out of 0/0 (pure) or 1/1 (control)",
    );
  }
  if (base.exec.in === 0 && base.exec.out === 0 && base.outputs.length === 0) {
    addIssue(
      issues,
      "error",
      "pure-graph-requires-output",
      "pure graph nodes require at least one output",
    );
  }
  return base;
}

export async function loadProjectModel(
  files: WorkspaceFiles,
  helpers: CatalogHelpers,
): Promise<ProjectModel> {
  const existingPaths = new Set(files.entries.map((entry) => entry.relativePath));
  const fileSet = new Set(
    files.entries.filter((entry) => entry.kind === "file").map((entry) => entry.relativePath),
  );
  const catalogPaths = files.entries
    .filter((entry) => entry.kind === "file" && entry.name === SABER_FILE)
    .map((entry) => entry.relativePath)
    .sort();
  const fragmentPaths = files.entries
    .filter(
      (entry) =>
        entry.kind === "file" &&
        entry.name !== SABER_FILE &&
        entry.name.endsWith(".saber") &&
        !entry.name.startsWith("."),
    )
    .map((entry) => entry.relativePath)
    .sort();
  const testsPaths = files.entries
    .filter((entry) => entry.kind === "file" && entry.name === TESTS_FILE)
    .map((entry) => entry.relativePath)
    .sort();
  const catalogIssues: CatalogIssue[] = [];
  const nodes: NodeDefinition[] = [];
  const testSuites: NodeTestSuite[] = [];
  const compileCache = new Map<string, Promise<ScriptCheckResult>>();

  const compileCheck = (catalogPath: string, nodeName: string) => {
    const key = `${catalogPath}\u0000${nodeName}`;
    let pending = compileCache.get(key);
    if (!pending) {
      pending = helpers.checkNodeCompiles(catalogPath, nodeName);
      compileCache.set(key, pending);
    }
    return pending;
  };

  const applyCompileCheck = async (definition: NodeDefinition): Promise<void> => {
    if (
      definition.kind !== "script" ||
      !definition.language ||
      !definition.script ||
      !fileSet.has(definition.script) ||
      definition.issues.some((issue) => issue.severity === "error")
    ) {
      return;
    }
    const sourcePath = definition.fragmentPath ?? definition.catalogPath;
    if (!sourcePath) return;
    try {
      const result = await compileCheck(sourcePath, definition.name);
      if (!result.available) {
        addIssue(
          definition.issues,
          "warning",
          "compile-check-unavailable",
          result.message ?? `no compile checker available for '${definition.language}'`,
        );
      } else if (!result.ok) {
        addIssue(
          definition.issues,
          "error",
          "script-compile-error",
          result.message ?? "script failed to compile",
        );
      }
    } catch (error) {
      addIssue(
        definition.issues,
        "error",
        "compile-check-failed",
        `compile check failed: ${String(error)}`,
      );
    }
  };

  const sources = [
    ...catalogPaths.map((path) => ({ path, directory: parentDirectory(path), fragment: false })),
    ...fragmentPaths.map((path) => ({ path, directory: parentDirectory(path), fragment: true })),
  ].sort((a, b) => a.path.localeCompare(b.path));

  for (const source of sources) {
    let text: string;
    try {
      text = await helpers.readTextFile(source.path);
    } catch (error) {
      catalogIssues.push({
        catalogPath: source.path,
        directory: source.directory,
        severity: "error",
        message: `cannot read ${source.fragment ? "fragment" : "catalog"}: ${String(error)}`,
      });
      continue;
    }
    let data: unknown;
    try {
      data = JSON.parse(text);
    } catch (error) {
      catalogIssues.push({
        catalogPath: source.path,
        directory: source.directory,
        severity: "error",
        message: `invalid JSON: ${error instanceof Error ? error.message : String(error)}`,
      });
      continue;
    }
    if (!data || typeof data !== "object" || Array.isArray(data)) {
      catalogIssues.push({
        catalogPath: source.path,
        directory: source.directory,
        severity: "error",
        message: "catalog must be a JSON object",
      });
      continue;
    }
    const top = data as Record<string, unknown>;
    for (const key of Object.keys(top)) {
      if (key !== "nodes") {
        catalogIssues.push({
          catalogPath: source.path,
          directory: source.directory,
          severity: "error",
          message: `catalog has unknown field '${key}'`,
        });
      }
    }
    if (!top.nodes || typeof top.nodes !== "object" || Array.isArray(top.nodes)) {
      catalogIssues.push({
        catalogPath: source.path,
        directory: source.directory,
        severity: "error",
        message: "catalog.nodes must be an object",
      });
      continue;
    }
    const entries = Object.entries(top.nodes as Record<string, unknown>);
    if (source.fragment) {
      const stem = basename(source.path).slice(0, -".saber".length);
      if (entries.length !== 1) {
        catalogIssues.push({
          catalogPath: source.path,
          directory: source.directory,
          severity: "error",
          message: `fragment must contain exactly one node, found ${entries.length}`,
        });
        continue;
      }
      const [nodeName, rawEntry] = entries[0];
      if (nodeName !== stem) {
        catalogIssues.push({
          catalogPath: source.path,
          directory: source.directory,
          severity: "error",
          message: `fragment node name '${nodeName}' must match file name '${stem}.saber'`,
        });
        continue;
      }
      const siblingCatalog = source.directory
        ? `${source.directory}/${SABER_FILE}`
        : SABER_FILE;
      const definition = parseNodeDefinition(
        nodeName,
        rawEntry,
        source.path,
        fileSet,
        existingPaths,
      );
      definition.catalogPath = siblingCatalog;
      definition.fragmentPath = source.path;
      await applyCompileCheck(definition);
      nodes.push(definition);
      continue;
    }
    for (const [nodeName, rawEntry] of entries) {
      const definition = parseNodeDefinition(
        nodeName,
        rawEntry,
        source.path,
        fileSet,
        existingPaths,
      );
      await applyCompileCheck(definition);
      nodes.push(definition);
    }
  }

  const byName = new Map<string, NodeDefinition[]>();
  for (const node of nodes) {
    const list = byName.get(node.name) ?? [];
    list.push(node);
    byName.set(node.name, list);
  }
  for (const [name, definitions] of byName) {
    if (definitions.length > 1) {
      const origins = definitions
        .map((definition) => definition.fragmentPath ?? definition.catalogPath)
        .join(", ");
      for (const definition of definitions) {
        addIssue(
          definition.issues,
          "error",
          "duplicate-node",
          `duplicate node '${name}' defined in: ${origins}`,
        );
      }
    }
  }

  nodes.sort((a, b) => {
    if (a.name !== b.name) return a.name.localeCompare(b.name);
    return (a.catalogPath ?? "").localeCompare(b.catalogPath ?? "");
  });

  for (const testsPath of testsPaths) {
    const directory = parentDirectory(testsPath);
    const catalogPath = testsPath === TESTS_FILE ? SABER_FILE : `${directory}/${SABER_FILE}`;
    const hasCatalog =
      catalogPaths.includes(catalogPath) ||
      nodes.some((node) => node.catalogPath === catalogPath);
    if (!hasCatalog) {
      catalogIssues.push({
        catalogPath: testsPath,
        directory,
        severity: "error",
        message: `no sibling ${SABER_FILE} catalog found for ${TESTS_FILE}`,
      });
      continue;
    }
    let text: string;
    try {
      text = await helpers.readTextFile(testsPath);
    } catch (error) {
      catalogIssues.push({
        catalogPath: testsPath,
        directory,
        severity: "error",
        message: `cannot read tests: ${String(error)}`,
      });
      continue;
    }
    const catalogNodes = nodes.filter((node) => node.catalogPath === catalogPath);
    testSuites.push(
      ...indexTestSuites(testsPath, directory, text, catalogNodes, catalogIssues),
    );
  }
  testSuites.sort((a, b) => {
    if (a.nodeName !== b.nodeName) return a.nodeName.localeCompare(b.nodeName);
    return a.testsPath.localeCompare(b.testsPath);
  });

  return {
    root: files.root,
    entries: files.entries,
    nodes,
    builtins: BUILTIN_NODES,
    catalogIssues,
    graphFiles: files.entries
      .filter((entry) => entry.kind === "file" && entry.name.endsWith(".excalidraw"))
      .sort((a, b) => a.relativePath.localeCompare(b.relativePath)),
    testSuites,
  };
}

export type { FileEntry };
