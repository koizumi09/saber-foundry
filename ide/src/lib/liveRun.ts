import { formatRunValue } from "./runReport";
import type { RunTraceEvent } from "./types";

export interface LiveQueueState {
  name: string;
  state: string;
  length: number;
  capacity: number;
  revision: number;
  onFull: string;
  closed: boolean;
  action: string;
}

export interface LiveTraceState {
  activeNodeIds: Set<string>;
  suspendedNodeIds: Set<string>;
  completedNodeIds: Set<string>;
  failedNodeIds: Set<string>;
  loopCounts: Map<string, number>;
  activeWireIds: Set<string>;
  activeForkNodeIds: Set<string>;
  queueStates: Map<string, LiveQueueState>;
  eventCount: number;
}

export function createLiveTraceState(): LiveTraceState {
  return {
    activeNodeIds: new Set(),
    suspendedNodeIds: new Set(),
    completedNodeIds: new Set(),
    failedNodeIds: new Set(),
    loopCounts: new Map(),
    activeWireIds: new Set(),
    activeForkNodeIds: new Set(),
    queueStates: new Map(),
    eventCount: 0,
  };
}

function asString(value: unknown): string | null {
  return typeof value === "string" && value.length > 0 ? value : null;
}

function asNumber(value: unknown): number | null {
  return typeof value === "number" && Number.isFinite(value) ? value : null;
}

function cloneSetWith(set: Set<string>, id: string, add: boolean): Set<string> {
  if (add ? set.has(id) : !set.has(id)) return set;
  const next = new Set(set);
  if (add) next.add(id);
  else next.delete(id);
  return next;
}

function wireIdFromEvent(event: RunTraceEvent): string | null {
  const wireId = asString(event.details?.wireId);
  if (!wireId) return null;
  return event.kind === "edge_fired" || event.kind === "data_delivered"
    ? wireId
    : null;
}

function applyQueueDetails(
  details: Record<string, unknown> | undefined,
  previous: Map<string, LiveQueueState>,
): Map<string, LiveQueueState> | null {
  const name = asString(details?.queueName);
  if (!name || !details) return null;
  const state = asString(details.state);
  if (!state) return null;
  const next = new Map(previous);
  const existing = next.get(name);
  next.set(name, {
    name,
    state,
    length: asNumber(details.length) ?? 0,
    capacity: asNumber(details.capacity) ?? existing?.capacity ?? 0,
    revision: asNumber(details.revision) ?? 0,
    onFull: asString(details.onFull) ?? existing?.onFull ?? "error",
    closed: details.closed === true,
    action: asString(details.action) ?? existing?.action ?? "",
  });
  return next;
}

export function applyLiveTraceEvent(
  state: LiveTraceState,
  event: RunTraceEvent,
): LiveTraceState {
  const next: LiveTraceState = { ...state, eventCount: state.eventCount + 1 };
  const details = event.details;
  const nodeId = event.nodeId ?? null;

  const queueStates = applyQueueDetails(details, state.queueStates);
  if (queueStates) next.queueStates = queueStates;

  switch (event.kind) {
    case "node_started": {
      if (nodeId) {
        next.activeNodeIds = cloneSetWith(state.activeNodeIds, nodeId, true);
        next.suspendedNodeIds = cloneSetWith(state.suspendedNodeIds, nodeId, false);
        next.failedNodeIds = cloneSetWith(state.failedNodeIds, nodeId, false);
        next.completedNodeIds = cloneSetWith(state.completedNodeIds, nodeId, false);
      }
      break;
    }
    case "node_finished": {
      if (nodeId) {
        if (!state.activeForkNodeIds.has(nodeId)) {
          next.activeNodeIds = cloneSetWith(state.activeNodeIds, nodeId, false);
        }
        next.suspendedNodeIds = cloneSetWith(state.suspendedNodeIds, nodeId, false);
        next.completedNodeIds = cloneSetWith(state.completedNodeIds, nodeId, true);
      }
      break;
    }
    case "node_failed": {
      if (nodeId) {
        next.activeNodeIds = cloneSetWith(state.activeNodeIds, nodeId, false);
        next.suspendedNodeIds = cloneSetWith(state.suspendedNodeIds, nodeId, false);
        next.failedNodeIds = cloneSetWith(state.failedNodeIds, nodeId, true);
      }
      break;
    }
    case "loop_iteration": {
      if (nodeId) {
        const loopCounts = new Map(state.loopCounts);
        const invocation = asNumber(details?.invocation);
        loopCounts.set(nodeId, invocation ?? (loopCounts.get(nodeId) ?? 1) + 1);
        next.loopCounts = loopCounts;
      }
      break;
    }
    case "activation_suspended": {
      if (nodeId) {
        next.activeNodeIds = cloneSetWith(state.activeNodeIds, nodeId, false);
        next.suspendedNodeIds = cloneSetWith(state.suspendedNodeIds, nodeId, true);
      }
      break;
    }
    case "activation_resumed": {
      if (nodeId) {
        next.suspendedNodeIds = cloneSetWith(state.suspendedNodeIds, nodeId, false);
        next.activeNodeIds = cloneSetWith(state.activeNodeIds, nodeId, true);
      }
      break;
    }
    case "fork_started": {
      if (nodeId) {
        const forks = new Set(state.activeForkNodeIds);
        forks.add(nodeId);
        next.activeForkNodeIds = forks;
        next.activeNodeIds = cloneSetWith(state.activeNodeIds, nodeId, true);
      }
      break;
    }
    case "fork_finished": {
      if (nodeId) {
        next.activeForkNodeIds = cloneSetWith(state.activeForkNodeIds, nodeId, false);
        next.activeNodeIds = cloneSetWith(state.activeNodeIds, nodeId, false);
        next.completedNodeIds = cloneSetWith(state.completedNodeIds, nodeId, true);
      }
      break;
    }
    case "edge_fired":
    case "data_delivered": {
      const wireId = wireIdFromEvent(event);
      if (wireId) {
        next.activeWireIds = cloneSetWith(state.activeWireIds, wireId, true);
      }
      break;
    }
    default:
      break;
  }
  return next;
}

export function expireActiveWire(
  state: LiveTraceState,
  wireId: string,
): LiveTraceState {
  if (!state.activeWireIds.has(wireId)) return state;
  const activeWireIds = new Set(state.activeWireIds);
  activeWireIds.delete(wireId);
  return { ...state, activeWireIds };
}

export function describeTraceEvent(event: RunTraceEvent): string {
  const details = event.details ?? {};
  const node = event.nodeName ?? event.nodeId ?? "?";
  const duration =
    event.durationMs != null ? ` ${event.durationMs.toFixed(1)} ms` : "";
  switch (event.kind) {
    case "run_started":
      return "Run started";
    case "run_finished":
      return `Run finished${duration}`;
    case "run_failed":
      return `Run failed: ${event.error ?? asString(details.error) ?? "error"}`;
    case "node_started": {
      const invocation = asNumber(details.invocation);
      return `▶ ${node}${invocation && invocation > 1 ? ` #${invocation}` : ""}`;
    }
    case "node_finished":
      return `✓ ${node}${duration}`;
    case "node_failed":
      return `✗ ${node}: ${event.error ?? "failed"}`;
    case "loop_iteration": {
      const invocation = asNumber(details.invocation);
      return `↻ ${node} iteration ${invocation ?? "?"}`;
    }
    case "edge_fired": {
      const source = asString(details.sourceNodeId) ?? node;
      const target = asString(details.targetNodeId) ?? "?";
      return `→ ${source} → ${target}`;
    }
    case "data_delivered": {
      const target = asString(details.targetNodeId) ?? node;
      const port = asNumber(details.targetPort);
      const value = event.inputs?.[0];
      return `• ${formatRunValue(value, 48)} → ${target}${port !== null ? `[${port}]` : ""}`;
    }
    case "variable_read": {
      const name = asString(details.variableName) ?? "?";
      return `var ${name} = ${formatRunValue(event.outputs?.[0], 48)}`;
    }
    case "variable_changed": {
      const name = asString(details.variableName) ?? "?";
      return `var ${name} := ${formatRunValue(details.value, 48)}`;
    }
    case "queue_changed":
    case "queue_waited": {
      const name = asString(details.queueName) ?? "?";
      const action = asString(details.action) ?? event.kind;
      const state = asString(details.state) ?? "?";
      const length = asNumber(details.length) ?? 0;
      const capacity = asNumber(details.capacity) ?? 0;
      const error = asString(details.error);
      return `queue ${name}: ${action} → ${state} (${length}/${capacity})${error ? ` · ${error}` : ""}`;
    }
    case "activation_suspended":
      return `⏸ ${node} waiting (${asString(details.reason) ?? "blocked"})`;
    case "activation_resumed":
      return `▶ ${node} resumed (${asString(details.reason) ?? "ready"})`;
    case "fork_started":
      return `⑂ fork ${node} (${asNumber(details.branches) ?? 0} branches)`;
    case "fork_branch_started":
      return `⑂ branch ${asNumber(details.branchIndex) ?? "?"} → ${asString(details.targetNodeId) ?? "?"}`;
    case "fork_branch_finished": {
      const error = asString(details.error);
      return `⑂ branch ${asNumber(details.branchIndex) ?? "?"} done${error ? `: ${error}` : ""}`;
    }
    case "join_arrived":
      return `⊕ ${node} arrived on port ${asNumber(details.inputPort) ?? "?"}`;
    case "join_completed":
      return `⊕ ${node} joined ${asNumber(details.receivedInputs) ?? "?"}/${asNumber(details.expectedInputs) ?? "?"}`;
    case "fork_finished":
      return `⑂ fork ${node} done`;
    default:
      return `${event.kind}${event.nodeName ? ` ${event.nodeName}` : ""}`;
  }
}
