<script lang="ts">
  import { getContext } from "svelte";
  import { BaseEdge, getBezierPath, type Edge, type EdgeProps } from "@xyflow/svelte";
  import type { CanvasWire } from "../lib/canvas/types";
  import {
    CANVAS_DIAGNOSTICS_KEY,
    type CanvasDiagnosticsContext,
  } from "../lib/canvas/context";

  type SaberFlowEdge = Edge<{ wire: CanvasWire }, "saber">;

  let {
    id,
    sourceX,
    sourceY,
    targetX,
    targetY,
    sourcePosition,
    targetPosition,
    markerEnd,
    selected,
    data,
  }: EdgeProps<SaberFlowEdge> = $props();

  const diagnostics = getContext<CanvasDiagnosticsContext>(CANVAS_DIAGNOSTICS_KEY);
  const path = $derived(
    getBezierPath({
      sourceX,
      sourceY,
      sourcePosition,
      targetX,
      targetY,
      targetPosition,
    })[0],
  );
  const severity = $derived(diagnostics.edgeSeverity.get(id) ?? null);
  const message = $derived(diagnostics.edgeMessages.get(id) ?? "");
  const wire = $derived(data?.wire);
  const stroke = $derived(
    severity === "error"
      ? "#ff5c5c"
      : severity === "warning"
        ? "#ffc95c"
        : wire?.isError
          ? "#ff6b6b"
          : wire?.kind === "exec"
            ? "#8b96a1"
            : "#4dabf7",
  );
</script>

<g class={`saber-edge ${selected ? "selected" : ""} ${severity ? `severity-${severity}` : ""}`}>
  <title>{message}</title>
  <BaseEdge
    {id}
    {path}
    {markerEnd}
    interactionWidth={18}
    style={`stroke:${stroke};stroke-width:${selected ? 3.5 : 2};`}
  />
</g>
