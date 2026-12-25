<script lang="ts">
  import { getContext } from "svelte";
  import { Handle, Position, type Node, type NodeProps } from "@xyflow/svelte";
  import type { CanvasNode, CanvasPin } from "../lib/canvas/types";
  import {
    CANVAS_DIAGNOSTICS_KEY,
    CANVAS_LIVE_KEY,
    CANVAS_RUN_KEY,
    CANVAS_SELECTION_KEY,
    CANVAS_TESTS_KEY,
    type CanvasDiagnosticsContext,
    type CanvasLiveContext,
    type CanvasRunContext,
    type CanvasSelectionContext,
    type CanvasTestsContext,
  } from "../lib/canvas/context";
  import {
    HEADER_HEIGHT,
    ROW_HEIGHT,
    layoutPins,
  } from "../lib/canvas/layout";

  interface SaberNodeData extends Record<string, unknown> {
    canvas: CanvasNode;
    onLiteralChange?: (value: string) => void;
    onDoubleClick?: () => void;
  }
  type SaberFlowNode = Node<SaberNodeData, "saber">;

  let { id, data, selected }: NodeProps<SaberFlowNode> = $props();
  const diagnostics = getContext<CanvasDiagnosticsContext>(CANVAS_DIAGNOSTICS_KEY);
  const tests = getContext<CanvasTestsContext>(CANVAS_TESTS_KEY);
  const run = getContext<CanvasRunContext>(CANVAS_RUN_KEY);
  const live = getContext<CanvasLiveContext>(CANVAS_LIVE_KEY);
  const selection = getContext<CanvasSelectionContext>(CANVAS_SELECTION_KEY);

  const canvas = $derived(data.canvas);
  const layout = $derived(layoutPins(canvas.pins));
  const severity = $derived(diagnostics.nodeSeverity.get(id) ?? null);
  const message = $derived(diagnostics.nodeMessages.get(id) ?? "");
  const testStatus = $derived(tests.nodeStatus.get(id) ?? null);
  const testMessage = $derived(tests.nodeMessages.get(id) ?? "");
  const runStatus = $derived(run.nodeStatus.get(id) ?? null);
  const runCount = $derived(run.nodeCounts.get(id) ?? 0);
  const runMessage = $derived(run.nodeMessages.get(id) ?? "");
  const liveActive = $derived(live.activeNodeIds.has(id));
  const liveSuspended = $derived(live.suspendedNodeIds.has(id));
  const liveFailed = $derived(live.failedNodeIds.has(id));
  const loopCount = $derived(live.loopCounts.get(id) ?? 0);
  const liveMessage = $derived(
    liveSuspended
      ? "Activation suspended while waiting"
      : liveActive
        ? "Running…"
        : loopCount > 1
          ? `Loop iteration ${loopCount}`
          : "",
  );
  const isLiteral = $derived(canvas.definition?.name === "literal");
  const isEventNode = $derived(canvas.title === "emit" || canvas.title === "listen");
  const isConcurrency = $derived(canvas.title === "fork" || canvas.title === "join");
  const orderNumber = $derived(selection.orderNumbers.get(id) ?? null);
  const primarySelection = $derived(selection.activeNodeId === id && selected);
  const searchHighlighted = $derived(selection.highlightedNodeId === id);

  function pinSeverity(pinId: string): string | null {
    return diagnostics.pinSeverity.get(pinId) ?? null;
  }

  function rowY(index: number): number {
    return HEADER_HEIGHT + index * ROW_HEIGHT + ROW_HEIGHT / 2;
  }

  function displayPinLabel(pin: CanvasPin): string {
    if (pin.kind === "data") return pin.label ?? `pin_${pin.ordinal}`;
    const sidePins = pin.side === "input" ? layout.left : layout.right;
    const count = sidePins.filter((candidate) => candidate.kind === "exec").length;
    return count > 1 ? String(pin.ordinal) : "";
  }

  function handleDoubleClick(event: MouseEvent): void {
    const target = event.target as HTMLElement | null;
    if (
      target &&
      (target.tagName === "INPUT" ||
        target.tagName === "TEXTAREA" ||
        target.tagName === "SELECT" ||
        target.isContentEditable)
    ) {
      return;
    }
    event.stopPropagation();
    data.onDoubleClick?.();
  }

  function pinClass(pin: CanvasPin): string {
    const classes = ["pin-shape", pin.kind, pin.side];
    if (pin.isError) classes.push("error");
    const pinSev = pinSeverity(pin.id);
    if (pinSev) classes.push(`severity-${pinSev}`);
    return classes.join(" ");
  }
</script>

<div
  role="group"
  aria-label={canvas.title || canvas.id}
  class={`saber-node ${isConcurrency ? "node-concurrency" : ""} ${selected ? "selected" : ""} ${primarySelection ? "selection-primary" : ""} ${searchHighlighted ? "search-highlighted" : ""} ${severity ? `severity-${severity}` : ""} ${testStatus ? `test-${testStatus}` : ""} ${runStatus ? `run-${runStatus}` : ""} ${liveActive ? "live-active" : ""} ${liveSuspended ? "live-suspended" : ""} ${liveFailed ? "live-failed" : ""}`}
  style={`width:${canvas.width}px;height:${canvas.height}px;`}
  title={[message, testMessage, runMessage, liveMessage].filter(Boolean).join("\n")}
  ondblclick={handleDoubleClick}
>
  <div class="node-header">
    <span class="node-title">{canvas.title || canvas.id}</span>
    {#if isEventNode}
      <span
        class="node-event-badge"
        title={canvas.title === "emit"
          ? `Event portal: ${canvas.eventName?.trim() || "(unnamed)"} · ${canvas.eventMode ?? "sequence"}`
          : `Event portal listener: ${canvas.eventName?.trim() || "(unnamed)"}`}
      >
        {canvas.eventName?.trim() || "event"}
        {#if canvas.title === "emit"}·{canvas.eventMode === "parallel" ? "∥" : "→"}{/if}
      </span>
    {/if}
    {#if isConcurrency}
      <span class="node-thread-badge" title="Multithreading built-in">threads</span>
    {/if}
    {#if loopCount > 1}
      <span
        class="node-loop-badge"
        title={`Re-executed ${loopCount} times (loop iteration ${loopCount})`}
      >
        ↻{loopCount}
      </span>
    {/if}
    {#if liveSuspended}
      <span class="node-live-badge suspended" title={liveMessage}>waiting</span>
    {:else if liveFailed}
      <span class="node-live-badge failed" title={liveMessage}>run ✗</span>
    {/if}
    {#if runStatus}
      <span
        class={`node-run-badge ${runStatus}`}
        title={runMessage || `Node ran (${runStatus})`}
      >
        {runStatus === "failed" ? "run ✗" : runCount > 1 ? `run ×${runCount}` : "ran"}
      </span>
    {/if}
    {#if testStatus && testStatus !== "passed"}
      <span
        class={`node-test-badge ${testStatus}`}
        title={testMessage || `Node tests ${testStatus}`}
      >
        {testStatus === "failed" ? "tests ✗" : "tests…"}
      </span>
    {/if}
    <span class={`node-kind kind-${canvas.kind}`}>{canvas.kind}</span>
    {#if orderNumber !== null}
      <span
        class="node-order-badge"
        title={selection.selectionOrdered && selected
          ? `Selection order ${orderNumber}`
          : `Node order ${orderNumber}`}
      >
        {orderNumber}
      </span>
    {/if}
  </div>

  {#if isLiteral}
    <input
      class="literal-input nodrag"
      value={canvas.literalValue ?? ""}
      placeholder="value…"
      spellcheck="false"
      autocomplete="off"
      aria-label="Literal value"
      onpointerdown={(event) => event.stopPropagation()}
      onmousedown={(event) => event.stopPropagation()}
      oninput={(event) =>
        data.onLiteralChange?.((event.currentTarget as HTMLInputElement).value)}
    />
  {/if}

  {#each layout.left as pin, index (pin.id)}
    <Handle
      id={pin.id}
      type="target"
      position={Position.Left}
      class="pin-handle"
      style={`top:${rowY(index)}px;left:0px;right:auto;transform:translate(-50%,-50%);width:24px;height:24px;opacity:0;`}
    />
    <div class={pinClass(pin)} style={`top:${rowY(index)}px;left:0px;`}></div>
    {#if displayPinLabel(pin)}
      <div class="pin-label left" style={`top:${rowY(index)}px;`}>
        <span>{displayPinLabel(pin)}</span>
        {#if pin.kind === "data" && pin.type}
          <span class="pin-type">{pin.type}</span>
        {/if}
      </div>
    {/if}
  {/each}

  {#each layout.right as pin, index (pin.id)}
    <Handle
      id={pin.id}
      type="source"
      position={Position.Right}
      class="pin-handle"
      style={`top:${rowY(index)}px;left:${canvas.width}px;right:auto;transform:translate(-50%,-50%);width:24px;height:24px;opacity:0;`}
    />
    <div class={pinClass(pin)} style={`top:${rowY(index)}px;left:${canvas.width}px;`}></div>
    {#if displayPinLabel(pin)}
      <div class="pin-label right" style={`top:${rowY(index)}px;`}>
        <span>{displayPinLabel(pin)}</span>
        {#if pin.kind === "data" && pin.type}
          <span class="pin-type">{pin.type}</span>
        {/if}
      </div>
    {/if}
  {/each}
</div>
