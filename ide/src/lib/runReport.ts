import type { CanvasRunState } from "./canvas/context";
import type { RunGraphReport } from "./types";

export interface RunNodeState {
  status: CanvasRunState;
  count: number;
  durationMs: number;
  message: string;
}

export function truncateText(text: string, maxLength = 160): string {
  if (maxLength <= 0) return "";
  if (text.length <= maxLength) return text;
  if (maxLength === 1) return "…";
  return `${text.slice(0, maxLength - 1)}…`;
}

export function formatRunValue(value: unknown, maxLength = 120): string {
  let text: string;
  if (value === undefined) {
    text = "undefined";
  } else {
    try {
      const encoded = JSON.stringify(value);
      text = encoded === undefined ? String(value) : encoded;
    } catch {
      text = String(value);
    }
  }
  return truncateText(text, maxLength);
}

export function formatRunTuple(values: unknown[], maxLength = 160): string {
  const text = `(${values.map((value) => formatRunValue(value, maxLength)).join(", ")})`;
  return truncateText(text, maxLength);
}

export function deriveRunNodeStates(
  report: RunGraphReport | null,
  validNodeIds: ReadonlySet<string>,
): Map<string, RunNodeState> {
  const states = new Map<string, RunNodeState>();
  if (!report) return states;

  const accumulated = new Map<
    string,
    { count: number; durationMs: number; failed: boolean; lastError: string | null }
  >();

  const entryFor = (nodeId: string) => {
    let entry = accumulated.get(nodeId);
    if (!entry) {
      entry = { count: 0, durationMs: 0, failed: false, lastError: null };
      accumulated.set(nodeId, entry);
    }
    return entry;
  };

  for (const record of report.records ?? []) {
    if (!validNodeIds.has(record.nodeId)) continue;
    const entry = entryFor(record.nodeId);
    entry.count += 1;
    entry.durationMs += Math.max(0, record.durationMs);
    if (record.error) {
      entry.failed = true;
      entry.lastError = record.error;
    }
  }

  const failure = report.error;
  if (failure?.nodeId && validNodeIds.has(failure.nodeId)) {
    const existing = accumulated.get(failure.nodeId);
    const entry = existing ?? entryFor(failure.nodeId);
    if (!existing) entry.count = 1;
    entry.failed = true;
    entry.lastError = failure.type
      ? `${failure.type}: ${failure.message}`
      : failure.message;
  }

  for (const [nodeId, entry] of accumulated) {
    const base = `${entry.count} run${entry.count === 1 ? "" : "s"} · ${entry.durationMs.toFixed(1)} ms`;
    states.set(nodeId, {
      status: entry.failed ? "failed" : "executed",
      count: entry.count,
      durationMs: entry.durationMs,
      message: entry.lastError ? `${base}\n${entry.lastError}` : base,
    });
  }
  return states;
}
