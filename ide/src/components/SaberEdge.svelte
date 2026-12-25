<script lang="ts">
  import { getContext } from "svelte";
  import {
    getBezierPath,
    type Edge,
    type EdgeProps,
  } from "@xyflow/svelte";
  import type { CanvasWire } from "../lib/canvas/types";
  import {
    elbowPath,
    orthogonalRoute,
    smoothPathThrough,
  } from "../lib/canvas/edgePath";
  import {
    CANVAS_DIAGNOSTICS_KEY,
    CANVAS_LIVE_KEY,
    type CanvasDiagnosticsContext,
    type CanvasLiveContext,
  } from "../lib/canvas/context";

  interface SaberEdgeData extends Record<string, unknown> {
    wire: CanvasWire;
    onAddWaypoint?: (clientX: number, clientY: number) => void;
    onMoveWaypoint?: (index: number, clientX: number, clientY: number) => void;
    onRemoveWaypoint?: (index: number) => void;
    onWaypointDragEnd?: () => void;
  }

  type SaberFlowEdge = Edge<SaberEdgeData, "saber">;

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

  let draggingIndex: number | null = null;
  let edgeGroupEl = $state<SVGGElement | null>(null);

  const diagnostics = getContext<CanvasDiagnosticsContext>(CANVAS_DIAGNOSTICS_KEY);
  const live = getContext<CanvasLiveContext>(CANVAS_LIVE_KEY);
  const liveActive = $derived(live.activeWireIds.has(id));
  const wire = $derived(data?.wire);
  const waypoints = $derived(wire?.waypoints ?? []);
  const path = $derived.by(() => {
    if (wire?.elbowed) {
      return elbowPath(
        orthogonalRoute(
          { x: sourceX, y: sourceY },
          waypoints,
          { x: targetX, y: targetY },
        ),
      );
    }
    if (waypoints.length > 0) {
      return smoothPathThrough([
        { x: sourceX, y: sourceY },
        ...waypoints,
        { x: targetX, y: targetY },
      ]);
    }
    return getBezierPath({
      sourceX,
      sourceY,
      sourcePosition,
      targetX,
      targetY,
      targetPosition,
    })[0];
  });
  const severity = $derived(diagnostics.edgeSeverity.get(id) ?? null);
  const message = $derived(diagnostics.edgeMessages.get(id) ?? "");
  const stroke = $derived(
    severity === "error"
      ? "var(--danger)"
      : severity === "warning"
        ? "var(--warning)"
        : wire?.isError
          ? "var(--danger-pin)"
          : wire?.kind === "exec"
            ? "var(--text-secondary)"
            : "var(--accent)",
  );

  function waypointFromEvent(event: Event): { index: number; element: Element } | null {
    const target = event.target as Element | null;
    const element = target?.closest?.("[data-waypoint-index]") ?? null;
    if (!element) return null;
    const index = Number(element.getAttribute("data-waypoint-index"));
    return Number.isInteger(index) ? { index, element } : null;
  }

  function handleEdgeDoubleClick(event: MouseEvent): void {
    event.stopPropagation();
    event.preventDefault();
    const waypoint = waypointFromEvent(event);
    if (waypoint) {
      data?.onRemoveWaypoint?.(waypoint.index);
      return;
    }
    data?.onAddWaypoint?.(event.clientX, event.clientY);
  }

  function handleWaypointPointerDown(event: PointerEvent): void {
    const waypoint = waypointFromEvent(event);
    if (!waypoint) return;
    event.stopPropagation();
    event.preventDefault();
    draggingIndex = waypoint.index;
    waypoint.element.setPointerCapture(event.pointerId);
  }

  function handleWaypointPointerMove(event: PointerEvent): void {
    if (draggingIndex === null) return;
    event.stopPropagation();
    event.preventDefault();
    data?.onMoveWaypoint?.(draggingIndex, event.clientX, event.clientY);
  }

  function handleWaypointPointerUp(event: PointerEvent): void {
    if (draggingIndex === null) return;
    event.stopPropagation();
    const waypoint = waypointFromEvent(event);
    if (waypoint && waypoint.element.hasPointerCapture(event.pointerId)) {
      waypoint.element.releasePointerCapture(event.pointerId);
    }
    draggingIndex = null;
    data?.onWaypointDragEnd?.();
  }

  function handleWaypointMouseDown(event: MouseEvent): void {
    if (!waypointFromEvent(event)) return;
    event.stopPropagation();
    event.preventDefault();
  }

  $effect(() => {
    const element = edgeGroupEl;
    if (!element) return;
    const onDoubleClick = (event: MouseEvent) => handleEdgeDoubleClick(event);
    const onPointerDown = (event: PointerEvent) => handleWaypointPointerDown(event);
    const onPointerMove = (event: PointerEvent) => handleWaypointPointerMove(event);
    const onPointerUp = (event: PointerEvent) => handleWaypointPointerUp(event);
    const onLostPointerCapture = () => {
      if (draggingIndex === null) return;
      draggingIndex = null;
      data?.onWaypointDragEnd?.();
    };
    const onMouseDown = (event: MouseEvent) => handleWaypointMouseDown(event);
    element.addEventListener("dblclick", onDoubleClick);
    element.addEventListener("pointerdown", onPointerDown);
    element.addEventListener("pointermove", onPointerMove);
    element.addEventListener("pointerup", onPointerUp);
    element.addEventListener("pointercancel", onPointerUp);
    element.addEventListener("lostpointercapture", onLostPointerCapture);
    element.addEventListener("mousedown", onMouseDown);
    return () => {
      element.removeEventListener("dblclick", onDoubleClick);
      element.removeEventListener("pointerdown", onPointerDown);
      element.removeEventListener("pointermove", onPointerMove);
      element.removeEventListener("pointerup", onPointerUp);
      element.removeEventListener("pointercancel", onPointerUp);
      element.removeEventListener("lostpointercapture", onLostPointerCapture);
      element.removeEventListener("mousedown", onMouseDown);
    };
  });
</script>

<g
  bind:this={edgeGroupEl}
  class={`saber-edge ${selected ? "selected" : ""} ${liveActive ? "live-active" : ""} ${severity ? `severity-${severity}` : ""}`}
  role="group"
  aria-label="Graph wire"
>
  <title>{message}</title>
  {#if selected}
    <path class="saber-edge-halo" d={path} fill="none" />
  {/if}
  <path
    {id}
    class="svelte-flow__edge-path"
    d={path}
    marker-end={markerEnd}
    fill="none"
    style={`stroke:${stroke};stroke-width:${selected ? 4.5 : 2};`}
  />
  <path
    class="svelte-flow__edge-interaction"
    d={path}
    stroke-opacity="0"
    stroke-width="24"
    fill="none"
  />
  {#if selected}
    {#each waypoints as point, index (index)}
      <circle
        class="saber-edge-waypoint"
        cx={point.x}
        cy={point.y}
        r="6"
        role="button"
        tabindex="-1"
        data-waypoint-index={index}
        aria-label={`Waypoint ${index + 1}`}
      >
        <title>Drag to route · Double-click to remove</title>
      </circle>
    {/each}
  {/if}
</g>
