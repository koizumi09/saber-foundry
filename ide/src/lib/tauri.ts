import { invoke } from "@tauri-apps/api/core";
import { listen, type UnlistenFn } from "@tauri-apps/api/event";
import type {
  TerminalExitPayload,
  TerminalOpenResult,
  TerminalOutputPayload,
} from "./terminal";
import type {
  BackendStatus,
  CheckGraphResult,
  FileEntry,
  OpenCodeConnection,
  OpenCodeConnectionStatus,
  OpenCodeSessionResult,
  OpenCodeSessionWaitResult,
  RunGraphResult,
  RunTraceEvent,
  ScriptCheckResult,
  TestRunResult,
  WorkspaceFiles,
} from "./types";

export async function createProjectDirectory(
  parent: string,
  name: string,
): Promise<string> {
  return invoke<string>("create_project_directory", { parent, name });
}

export async function canonicalizeWorkspace(root: string): Promise<string> {
  return invoke<string>("canonicalize_workspace", { root });
}

export async function scanWorkspace(root: string): Promise<WorkspaceFiles> {
  return invoke<WorkspaceFiles>("scan_workspace", { root });
}

export async function readTextFile(root: string, relativePath: string): Promise<string> {
  return invoke<string>("read_text_file", { root, relativePath });
}

export async function writeTextFile(
  root: string,
  relativePath: string,
  content: string,
): Promise<void> {
  return invoke<void>("write_text_file", { root, relativePath, content });
}

export async function createNewTextFile(
  root: string,
  relativePath: string,
  content: string,
): Promise<void> {
  return invoke<void>("create_new_text_file", { root, relativePath, content });
}

export async function deleteTextFile(root: string, relativePath: string): Promise<void> {
  return invoke<void>("delete_file", { root, relativePath });
}

export async function openInDefaultEditor(root: string, relativePath: string): Promise<void> {
  return invoke<void>("open_in_default_editor", { root, relativePath });
}

export async function detectPythonVersion(): Promise<string> {
  return invoke<string>("detect_python_version");
}

export async function detectRustVersion(): Promise<string> {
  return invoke<string>("detect_rust_version");
}

export async function checkNodeCompiles(
  root: string,
  catalogPath: string,
  nodeName: string,
): Promise<ScriptCheckResult> {
  return invoke<ScriptCheckResult>("check_node_compiles", {
    root,
    catalogPath,
    nodeName,
  });
}

export async function pythonNodeDocstring(
  root: string,
  relativePath: string,
  functionName: string,
): Promise<string | null> {
  return invoke<string | null>("python_node_docstring", {
    root,
    relativePath,
    functionName,
  });
}

export async function rustNodeDocstring(
  root: string,
  relativePath: string,
  functionName: string,
): Promise<string | null> {
  return invoke<string | null>("rust_node_docstring", {
    root,
    relativePath,
    functionName,
  });
}

export async function runGraph(
  root: string,
  relativePath: string,
  runId?: string,
): Promise<RunGraphResult> {
  return invoke<RunGraphResult>("run_graph", {
    root,
    relativePath,
    runId: runId ?? null,
  });
}

export async function listenGraphTrace(
  runId: string,
  handler: (event: RunTraceEvent) => void,
): Promise<UnlistenFn> {
  return listen<{ runId: string; event: RunTraceEvent }>(
    "saber-graph-trace",
    (payload) => {
      if (payload.payload.runId === runId) {
        handler(payload.payload.event);
      }
    },
  );
}

export async function checkGraph(root: string, relativePath: string): Promise<CheckGraphResult> {
  return invoke<CheckGraphResult>("check_graph", { root, relativePath });
}

export async function runNodeTests(
  root: string,
  nodes: string[] = [],
  timeoutSecs?: number,
): Promise<TestRunResult> {
  return invoke<TestRunResult>("run_node_tests", {
    root,
    nodes,
    timeoutSecs: timeoutSecs ?? null,
  });
}

export async function terminalOpen(
  root: string,
  cols: number,
  rows: number,
): Promise<TerminalOpenResult> {
  return invoke<TerminalOpenResult>("terminal_open", { root, cols, rows });
}

export async function terminalWrite(sessionId: string, data: string): Promise<void> {
  return invoke<void>("terminal_write", { sessionId, data });
}

export async function terminalResize(
  sessionId: string,
  cols: number,
  rows: number,
): Promise<void> {
  return invoke<void>("terminal_resize", { sessionId, cols, rows });
}

export async function terminalClose(sessionId: string): Promise<void> {
  return invoke<void>("terminal_close", { sessionId });
}

export async function listenTerminalOutput(
  handler: (payload: TerminalOutputPayload) => void,
): Promise<UnlistenFn> {
  return listen<TerminalOutputPayload>("terminal-output", (event) => {
    handler(event.payload);
  });
}

export async function listenTerminalExit(
  handler: (payload: TerminalExitPayload) => void,
): Promise<UnlistenFn> {
  return listen<TerminalExitPayload>("terminal-exit", (event) => {
    handler(event.payload);
  });
}

export async function backendStatus(): Promise<BackendStatus> {
  return invoke<BackendStatus>("backend_status");
}

export type { FileEntry };

export async function testOpenCodeConnection(
  connection: OpenCodeConnection,
): Promise<OpenCodeConnectionStatus> {
  return invoke<OpenCodeConnectionStatus>("test_opencode_connection", { connection });
}

export async function createOpenCodeSession(
  root: string,
  connection: OpenCodeConnection,
  title: string,
  prompt: string,
  autonomous: boolean,
  editablePaths: string[],
  protectedPaths: string[],
): Promise<OpenCodeSessionResult> {
  return invoke<OpenCodeSessionResult>("create_opencode_session", {
    root,
    connection,
    title,
    prompt,
    autonomous,
    editablePaths,
    protectedPaths,
  });
}

export async function waitOpenCodeSession(
  connection: OpenCodeConnection,
  sessionId: string,
): Promise<OpenCodeSessionWaitResult> {
  return invoke<OpenCodeSessionWaitResult>("wait_opencode_session", {
    connection,
    sessionId,
  });
}

export async function openExternalUrl(url: string): Promise<void> {
  return invoke<void>("open_external_url", { url });
}
