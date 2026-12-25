import { describe, expect, it } from "vitest";
import {
  applyLiveTraceEvent,
  createLiveTraceState,
  describeTraceEvent,
  expireActiveWire,
} from "./liveRun";
import type { RunTraceEvent } from "./types";

let sequence = 0;
function event(
  kind: string,
  fields: Partial<RunTraceEvent> = {},
): RunTraceEvent {
  sequence += 1;
  return {
    sequence,
    kind,
    elapsedMs: sequence * 10,
    context: "root",
    ...fields,
  };
}

describe("live trace state", () => {
  it("tracks node lifecycle, suspension, loops, and queue state", () => {
    let state = createLiveTraceState();
    state = applyLiveTraceEvent(
      state,
      event("node_started", { nodeId: "n1", nodeName: "add", details: { invocation: 1 } }),
    );
    expect(state.activeNodeIds.has("n1")).toBe(true);

    state = applyLiveTraceEvent(
      state,
      event("activation_suspended", {
        nodeId: "n1",
        nodeName: "add",
        details: {
          reason: "queue_wait",
          queueName: "jobs",
          action: "wait",
          state: "empty",
          length: 0,
          revision: 2,
          capacity: 4,
          onFull: "wait",
          closed: false,
        },
      }),
    );
    expect(state.activeNodeIds.has("n1")).toBe(false);
    expect(state.suspendedNodeIds.has("n1")).toBe(true);
    expect(state.queueStates.get("jobs")).toMatchObject({
      state: "empty",
      length: 0,
      capacity: 4,
      onFull: "wait",
    });

    state = applyLiveTraceEvent(
      state,
      event("activation_resumed", {
        nodeId: "n1",
        nodeName: "add",
        details: { reason: "queue_wait" },
      }),
    );
    expect(state.suspendedNodeIds.has("n1")).toBe(false);
    expect(state.activeNodeIds.has("n1")).toBe(true);

    state = applyLiveTraceEvent(
      state,
      event("loop_iteration", { nodeId: "n1", nodeName: "add", details: { invocation: 3 } }),
    );
    expect(state.loopCounts.get("n1")).toBe(3);

    state = applyLiveTraceEvent(
      state,
      event("queue_changed", {
        nodeId: "n2",
        details: {
          queueName: "jobs",
          action: "add",
          state: "partial",
          length: 1,
          revision: 3,
          capacity: 4,
          onFull: "wait",
          closed: false,
        },
      }),
    );
    expect(state.queueStates.get("jobs")).toMatchObject({
      state: "partial",
      length: 1,
      revision: 3,
      action: "add",
    });

    state = applyLiveTraceEvent(
      state,
      event("node_finished", { nodeId: "n1", nodeName: "add", durationMs: 1.5 }),
    );
    expect(state.activeNodeIds.has("n1")).toBe(false);
    expect(state.completedNodeIds.has("n1")).toBe(true);
  });

  it("tracks active wires and fork lifetime", () => {
    let state = createLiveTraceState();
    state = applyLiveTraceEvent(
      state,
      event("edge_fired", {
        nodeId: "fork",
        nodeName: "fork",
        details: {
          wireId: "wire-1",
          sourceNodeId: "fork",
          targetNodeId: "left",
        },
      }),
    );
    expect(state.activeWireIds.has("wire-1")).toBe(true);
    state = expireActiveWire(state, "wire-1");
    expect(state.activeWireIds.has("wire-1")).toBe(false);

    state = applyLiveTraceEvent(
      state,
      event("node_started", { nodeId: "fork", nodeName: "fork" }),
    );
    state = applyLiveTraceEvent(
      state,
      event("fork_started", {
        nodeId: "fork",
        nodeName: "fork",
        details: { regionId: "r", branches: 2 },
      }),
    );
    expect(state.activeForkNodeIds.has("fork")).toBe(true);
    // Fork's own record finishes before branches complete; it stays active.
    state = applyLiveTraceEvent(
      state,
      event("node_finished", { nodeId: "fork", nodeName: "fork" }),
    );
    expect(state.activeNodeIds.has("fork")).toBe(true);
    state = applyLiveTraceEvent(
      state,
      event("join_arrived", {
        nodeId: "join",
        nodeName: "join",
        details: { regionId: "r", inputPort: 0 },
      }),
    );
    state = applyLiveTraceEvent(
      state,
      event("fork_finished", {
        nodeId: "fork",
        nodeName: "fork",
        details: { regionId: "r", branches: 2, joins: 1 },
      }),
    );
    expect(state.activeForkNodeIds.has("fork")).toBe(false);
    expect(state.activeNodeIds.has("fork")).toBe(false);
    expect(state.completedNodeIds.has("fork")).toBe(true);
  });
});

describe("live trace descriptions", () => {
  it("summarizes queue, activation, loop, and edge events", () => {
    expect(
      describeTraceEvent(
        event("queue_changed", {
          nodeId: "q",
          details: {
            queueName: "jobs",
            action: "add",
            state: "partial",
            length: 1,
            capacity: 4,
          },
        }),
      ),
    ).toBe("queue jobs: add → partial (1/4)");
    expect(
      describeTraceEvent(
        event("activation_suspended", {
          nodeId: "wait",
          nodeName: "queue_wait",
          details: { reason: "queue_wait" },
        }),
      ),
    ).toBe("⏸ queue_wait waiting (queue_wait)");
    expect(
      describeTraceEvent(
        event("loop_iteration", {
          nodeId: "n",
          nodeName: "increment",
          details: { invocation: 3 },
        }),
      ),
    ).toBe("↻ increment iteration 3");
    expect(
      describeTraceEvent(
        event("edge_fired", {
          nodeId: "a",
          details: { sourceNodeId: "a", targetNodeId: "b" },
        }),
      ),
    ).toBe("→ a → b");
  });
});
