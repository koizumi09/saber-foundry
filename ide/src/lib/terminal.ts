export interface TerminalOpenResult {
  sessionId: string;
  shell: string;
  cwd: string;
}

export interface TerminalOutputPayload {
  sessionId: string;
  data: string;
}

export interface TerminalExitPayload {
  sessionId: string;
  exitCode: number | null;
  success: boolean;
}

/** Quote a single shell argument for display and execution in project terminals. */
export function shellArgument(value: string): string {
  if (value.length > 0 && /^[A-Za-z0-9_./:@%+=,-]+$/.test(value)) return value;
  return `"${value.replace(/(["\\$`])/g, "\\$1")}"`;
}

/** Build the command shown and executed in the terminal for Run. */
export function graphRunCommand(graphPath: string): string {
  return `saber run ${shellArgument(graphPath)}`;
}

export function terminalTitleForGraph(graphPath: string): string {
  const name = graphPath.split("/").pop() ?? graphPath;
  return `Run ${name.replace(/\.excalidraw$/i, "")}`;
}

export function nextActiveTabAfterClose<T extends { id: string }>(
  tabs: T[],
  closingId: string,
  activeId: string | null,
): string | null {
  if (activeId !== closingId) return activeId;
  const index = tabs.findIndex((tab) => tab.id === closingId);
  if (index < 0) return activeId;
  const remaining = tabs.filter((tab) => tab.id !== closingId);
  if (remaining.length === 0) return null;
  return remaining[Math.min(index, remaining.length - 1)].id;
}
