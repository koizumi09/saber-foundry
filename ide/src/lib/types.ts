export interface FileEntry {
  relativePath: string;
  name: string;
  kind: "file" | "dir";
}

export interface WorkspaceFiles {
  root: string;
  entries: FileEntry[];
}

export interface ScriptCheckResult {
  ok: boolean;
  available: boolean;
  message: string | null;
  interpreter: string | null;
}

export interface RunGraphResult {
  ok: boolean;
  exitCode: number | null;
  stdout: string;
  stderr: string;
  timedOut: boolean;
  durationMs: number;
  interpreter: string | null;
}

export type Severity = "error" | "warning";

export interface NodeIssue {
  code: string;
  message: string;
  severity: Severity;
}

export interface PinSpec {
  name: string;
  type: string;
}

export interface ExecSpec {
  in: number;
  out: number;
}

export type NodeKind = "script" | "graph" | "builtin";

export interface NodeDefinition {
  name: string;
  kind: NodeKind;
  language: string | null;
  languageVersion: string | null;
  script: string | null;
  graph: string | null;
  exec: ExecSpec;
  inputs: PinSpec[];
  outputs: PinSpec[];
  error: PinSpec | null;
  catalogPath: string | null;
  directory: string;
  issues: NodeIssue[];
}

export interface CatalogIssue {
  catalogPath: string;
  directory: string;
  message: string;
  severity: Severity;
}

export interface ProjectModel {
  root: string;
  entries: FileEntry[];
  nodes: NodeDefinition[];
  builtins: NodeDefinition[];
  catalogIssues: CatalogIssue[];
  graphFiles: FileEntry[];
}
