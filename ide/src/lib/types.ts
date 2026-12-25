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

export interface RunExecutionRecord {
  sequence: number;
  nodeId: string;
  nodeName: string;
  context: string;
  durationMs: number;
  inputs: unknown[];
  outputs: unknown[];
  error: string | null;
}

export interface RunGraphErrorInfo {
  phase: string;
  message: string;
  nodeId: string | null;
  nodeName: string | null;
  type: string | null;
  traceback: string | null;
}

export interface RunGraphReport {
  ok: boolean;
  exitCode: number;
  phase?: string;
  message?: string;
  outputs?: Record<string, unknown> | null;
  stdout?: string;
  stderr?: string;
  diagnostics?: GraphCheckDiagnostic[];
  error?: RunGraphErrorInfo | null;
  records?: RunExecutionRecord[];
}

export interface RunGraphResult {
  ok: boolean;
  exitCode: number | null;
  stdout: string;
  stderr: string;
  report: RunGraphReport | null;
  timedOut: boolean;
  durationMs: number;
  interpreter: string | null;
  message: string | null;
}

export interface RunTraceEvent {
  sequence: number;
  kind: string;
  elapsedMs: number;
  nodeId?: string | null;
  nodeName?: string | null;
  context?: string | null;
  durationMs?: number | null;
  inputs?: unknown[];
  outputs?: unknown[];
  error?: string | null;
  details?: Record<string, unknown>;
}

export interface GraphCheckNodeReport {
  nodeId: string;
  nodeName: string;
  language: string | null;
  status: "ok" | "error";
  artifactKind: string | null;
  cacheKey: string | null;
  message: string | null;
  errorType: string | null;
}

export interface GraphCheckDiagnostic {
  severity: Severity;
  code: string;
  message: string;
  elementId: string | null;
}

export interface GraphCheckError {
  phase: string;
  message: string;
  nodeId: string | null;
  nodeName: string | null;
  type: string | null;
  traceback: string | null;
}

export interface GraphCheckReport {
  ok: boolean;
  exitCode: number;
  graph: string;
  compiled: number;
  failed: number;
  nodes: GraphCheckNodeReport[];
  diagnostics: GraphCheckDiagnostic[];
  error: GraphCheckError | null;
}

export interface CheckGraphResult {
  ok: boolean;
  exitCode: number | null;
  stdout: string;
  stderr: string;
  report: GraphCheckReport | null;
  timedOut: boolean;
  durationMs: number;
  interpreter: string | null;
  message: string | null;
}

export interface BackendStatus {
  ok: boolean;
  pythonVersion: string | null;
  interpreter: string | null;
  backendPath: string | null;
  message: string | null;
}

export interface TestCaseResult {
  name: string;
  status: "passed" | "failed";
  expected: unknown;
  actual: unknown;
  message: string | null;
  setupError?: boolean;
  durationMs: number;
}

export interface TestSuiteReport {
  node: string;
  catalog: string;
  testsFile: string;
  status: "passed" | "failed";
  cases: TestCaseResult[];
  message: string | null;
  durationMs: number;
  stdout?: string;
  stderr?: string;
}

export interface TestReport {
  ok: boolean;
  root: string;
  nodes: TestSuiteReport[];
  errors: string[];
}

export interface TestRunResult {
  ok: boolean;
  exitCode: number | null;
  stdout: string;
  stderr: string;
  report: TestReport | null;
  timedOut: boolean;
  durationMs: number;
  interpreter: string | null;
  message: string | null;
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
  hasDefault?: boolean;
  default?: unknown;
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
  files?: string[];
  graph: string | null;
  exec: ExecSpec;
  inputs: PinSpec[];
  outputs: PinSpec[];
  error: PinSpec | null;
  catalogPath: string | null;
  fragmentPath?: string | null;
  directory: string;
  issues: NodeIssue[];
}

export interface CatalogIssue {
  catalogPath: string;
  directory: string;
  message: string;
  severity: Severity;
}

export interface RaiseExpectation {
  type?: string | null;
  messageContains?: string | null;
}

export interface ErrorExpectation {
  messageContains?: string | null;
}

export interface TestCase {
  name: string;
  inputs: Record<string, unknown>;
  outputs?: Record<string, unknown> | null;
  raises?: RaiseExpectation | null;
  error?: ErrorExpectation | null;
}

export interface NodeTestSuite {
  catalogPath: string;
  testsPath: string;
  directory: string;
  nodeName: string;
  cases: TestCase[];
  issues: NodeIssue[];
}

export interface ProjectModel {
  root: string;
  entries: FileEntry[];
  nodes: NodeDefinition[];
  builtins: NodeDefinition[];
  catalogIssues: CatalogIssue[];
  graphFiles: FileEntry[];
  testSuites: NodeTestSuite[];
}

export interface OpenCodeConnection {
  executable: string;
  serverUrl: string;
  password: string;
}

export interface OpenCodeConnectionStatus {
  ok: boolean;
  version: string | null;
  serverUrl: string | null;
  message: string | null;
}

export interface OpenCodeSessionResult {
  sessionId: string;
  title: string;
  serverUrl: string | null;
  frontendUrl: string | null;
  promptSubmitted: boolean;
}

export interface OpenCodeSessionWaitResult {
  ok: boolean;
  outcome: string | null;
  message: string | null;
}
