<script lang="ts">
  import { onDestroy, onMount, setContext, tick } from "svelte";
  import {
    Background,
    ConnectionMode,
    Controls,
    MarkerType,
    SvelteFlow,
    useSvelteFlow,
    type Connection,
    type Edge,
    type Node,
  } from "@xyflow/svelte";
  import SaberNode from "./SaberNode.svelte";
  import SaberEdge from "./SaberEdge.svelte";
  import { readTextFile, writeTextFile } from "../lib/tauri";
  import { getHighestSeverity } from "../lib/catalog";
  import type { NodeDefinition, ProjectModel } from "../lib/types";
  import { newId } from "../lib/canvas/ids";
  import {
    CANVAS_DIAGNOSTICS_KEY,
    type CanvasDiagnosticsContext,
  } from "../lib/canvas/context";
  import {
    importExcalidrawGraph,
    serializeCanvasGraph,
  } from "../lib/canvas/excalidraw";
  import { createNodeAt, nodeCenter } from "../lib/canvas/layout";
  import { findDirectionalNode, nearestNodeToPoint, type DirectionKey } from "../lib/canvas/navigation";
  import type {
    CanvasDiagnostic,
    CanvasGraph,
    CanvasNode,
    CanvasWire,
  } from "../lib/canvas/types";
  import {
    buildCanvasDiagnosticContext,
    validateCanvasGraph,
  } from "../lib/canvas/validation";
  import {
    buildWire,
    findBestEffortWirePairs,
    normalizeConnection,
    validateConnectionPins,
  } from "../lib/canvas/wiring";

  interface Props {
    project: ProjectModel;
    graphPath: string;
    onDirtyChange?: (dirty: boolean) => void;
  }

  let { project, graphPath, onDirtyChange }: Props = $props();

  interface SaberNodeData extends Record<string, unknown> {
    canvas: CanvasNode;
  }
  interface SaberEdgeData extends Record<string, unknown> {
    wire: CanvasWire;
  }
  type SaberFlowNode = Node<SaberNodeData, "saber">;
  type SaberFlowEdge = Edge<SaberEdgeData, "saber">;

  const nodeTypes = { saber: SaberNode };
  const edgeTypes = { saber: SaberEdge };

  const flow = useSvelteFlow();

  let flowNodes = $state<SaberFlowNode[]>([]);
  let flowEdges = $state<SaberFlowEdge[]>([]);
  let baseDiagnostics = $state<CanvasDiagnostic[]>([]);
  let loading = $state(true);
  let loadError = $state<string | null>(null);
  let dirty = $state(false);
  let saving = $state(false);
  let selectedNodeId = $state<string | null>(null);
  let recentNodeIds = $state<string[]>([]);
  let toast = $state<string | null>(null);
  let toastTimer: ReturnType<typeof setTimeout> | null = null;
  let wrapperEl = $state<HTMLDivElement | null>(null);
  let lastPointer = $state<{ x: number; y: number } | null>(null);
  let search = $state({
    open: false,
    screenX: 0,
    screenY: 0,
    flowX: 0,
    flowY: 0,
    query: "",
    index: 0,
  });
  let searchInput = $state<HTMLInputElement | null>(null);

  const diagnosticsContext = $state<CanvasDiagnosticsContext>({
    nodeSeverity: new Map(),
    edgeSeverity: new Map(),
    pinSeverity: new Map(),
    nodeMessages: new Map(),
    edgeMessages: new Map(),
  });
  setContext(CANVAS_DIAGNOSTICS_KEY, diagnosticsContext);

  const canvasGraph = $derived.by(
    (): CanvasGraph => ({
      nodes: flowNodes.map((node) => ({
        ...node.data.canvas,
        x: node.position.x,
        y: node.position.y,
      })),
      wires: flowEdges.flatMap((edge) => (edge.data ? [edge.data.wire] : [])),
    }),
  );

  const liveDiagnostics = $derived(validateCanvasGraph(canvasGraph, project));
  const diagnostics = $derived.by((): CanvasDiagnostic[] => {
    const merged = new Map<string, CanvasDiagnostic>();
    for (const diagnostic of [...baseDiagnostics, ...liveDiagnostics]) {
      const key = `${diagnostic.severity}|${diagnostic.code}|${diagnostic.elementId ?? ""}|${diagnostic.message}`;
      if (!merged.has(key)) merged.set(key, diagnostic);
    }
    return [...merged.values()];
  });

  const errorCount = $derived(diagnostics.filter((diagnostic) => diagnostic.severity === "error").length);
  const warningCount = $derived(
    diagnostics.filter((diagnostic) => diagnostic.severity === "warning").length,
  );

  const allDefinitions = $derived([...project.builtins, ...project.nodes]);
  const searchResults = $derived.by((): NodeDefinition[] => {
    const query = search.query.trim().toLowerCase();
    if (!query) return allDefinitions.slice(0, 60);
    const rank = (definition: NodeDefinition): number => {
      const name = definition.name.toLowerCase();
      if (name === query) return 0;
      if (name.startsWith(query)) return 1;
      if (name.includes(query)) return 2;
      return 3;
    };
    return allDefinitions
      .filter((definition) => {
        const haystack = [
          definition.name,
          definition.kind,
          definition.language ?? "",
          definition.catalogPath ?? "",
          definition.graph ?? "",
        ]
          .join(" ")
          .toLowerCase();
        return haystack.includes(query);
      })
      .sort((a, b) => rank(a) - rank(b) || a.name.localeCompare(b.name))
      .slice(0, 60);
  });
  const activeIndex = $derived(
    Math.max(0, Math.min(search.index, searchResults.length - 1)),
  );
  const activeResult = $derived(searchResults[activeIndex] ?? null);

  $effect(() => {
    onDirtyChange?.(dirty);
  });

  $effect(() => {
    const context = buildCanvasDiagnosticContext(canvasGraph, diagnostics);
    diagnosticsContext.nodeSeverity = context.nodeSeverity;
    diagnosticsContext.edgeSeverity = context.edgeSeverity;
    diagnosticsContext.pinSeverity = context.pinSeverity;
    diagnosticsContext.nodeMessages = context.nodeMessages;
    diagnosticsContext.edgeMessages = context.edgeMessages;
  });

  onMount(() => {
    void loadGraph();
  });

  onDestroy(() => {
    if (toastTimer) clearTimeout(toastTimer);
  });

  function toFlowNode(node: CanvasNode): SaberFlowNode {
    return {
      id: node.id,
      type: "saber",
      position: { x: node.x, y: node.y },
      data: { canvas: node },
    };
  }

  function toFlowEdge(wire: CanvasWire): SaberFlowEdge {
    return {
      id: wire.id,
      type: "saber",
      source: wire.sourceNodeId,
      target: wire.targetNodeId,
      sourceHandle: wire.sourcePinId,
      targetHandle: wire.targetPinId,
      data: { wire },
      markerEnd: MarkerType.ArrowClosed,
    };
  }

  async function loadGraph(): Promise<void> {
    loading = true;
    loadError = null;
    selectedNodeId = null;
    recentNodeIds = [];
    try {
      const text = await readTextFile(project.root, graphPath);
      const raw = JSON.parse(text) as unknown;
      const imported = importExcalidrawGraph(raw, project);
      baseDiagnostics = imported.diagnostics;
      flowNodes = imported.graph.nodes.map(toFlowNode);
      flowEdges = imported.graph.wires.map(toFlowEdge);
      dirty = false;
      await tick();
      requestAnimationFrame(() => {
        void flow.fitView({ padding: 0.2, duration: 0 });
      });
    } catch (error) {
      loadError = error instanceof Error ? error.message : String(error);
      flowNodes = [];
      flowEdges = [];
      baseDiagnostics = [];
    } finally {
      loading = false;
    }
  }

  function markDirty(): void {
    if (!dirty) dirty = true;
  }

  function showToast(message: string): void {
    toast = message;
    if (toastTimer) clearTimeout(toastTimer);
    toastTimer = setTimeout(() => {
      toast = null;
      toastTimer = null;
    }, 3200);
  }

  async function saveGraph(): Promise<void> {
    if (saving) return;
    saving = true;
    try {
      const document = serializeCanvasGraph(canvasGraph);
      await writeTextFile(project.root, graphPath, JSON.stringify(document, null, 2) + "\n");
      baseDiagnostics = importExcalidrawGraph(document, project).diagnostics;
      dirty = false;
      showToast("Saved");
    } catch (error) {
      showToast(`Save failed: ${error instanceof Error ? error.message : String(error)}`);
    } finally {
      saving = false;
    }
  }

  function selectNode(nodeId: string): void {
    selectedNodeId = nodeId;
    flowNodes = flowNodes.map((node) => ({ ...node, selected: node.id === nodeId }));
    flowEdges = flowEdges.map((edge) => ({ ...edge, selected: false }));
  }

  function clearSelection(): void {
    selectedNodeId = null;
    flowNodes = flowNodes.map((node) => ({ ...node, selected: false }));
    flowEdges = flowEdges.map((edge) => ({ ...edge, selected: false }));
  }

  function updateRecent(nodeId: string): void {
    if (recentNodeIds.length === 0) {
      recentNodeIds = [nodeId];
    } else if (recentNodeIds.length === 1) {
      recentNodeIds = [recentNodeIds[0], nodeId];
    } else {
      recentNodeIds = [recentNodeIds[recentNodeIds.length - 1], nodeId];
    }
  }

  function handleConnect(connection: Connection): void {
    if (!connection.source || !connection.target || !connection.sourceHandle || !connection.targetHandle) {
      return;
    }
    const graph = canvasGraph;
    const normalized = normalizeConnection(
      graph,
      connection.source,
      connection.sourceHandle,
      connection.target,
      connection.targetHandle,
    );
    if (!normalized) {
      showToast("Connect an output pin to an input pin");
      return;
    }
    const check = validateConnectionPins(graph, normalized.sourcePinId, normalized.targetPinId);
    if (!check.ok) {
      showToast(check.reason ?? "Invalid connection");
      return;
    }
    const wire = buildWire(graph, newId("wire"), normalized.sourcePinId, normalized.targetPinId);
    if (!wire) return;
    flowEdges = [...flowEdges, toFlowEdge(wire)];
    markDirty();
  }

  function handleDelete(params: { nodes: SaberFlowNode[]; edges: SaberFlowEdge[] }): void {
    if (params.nodes.length > 0 || params.edges.length > 0) {
      const removedNodes = new Set(params.nodes.map((node) => node.id));
      const removedEdges = new Set(params.edges.map((edge) => edge.id));
      flowNodes = flowNodes.filter((node) => !removedNodes.has(node.id));
      flowEdges = flowEdges.filter(
        (edge) =>
          !removedEdges.has(edge.id) &&
          !removedNodes.has(edge.source) &&
          !removedNodes.has(edge.target),
      );
      markDirty();
      if (
        selectedNodeId &&
        params.nodes.some((node) => node.id === selectedNodeId)
      ) {
        selectedNodeId = null;
      }
    }
  }

  function handleSelectionChange(params: {
    nodes: SaberFlowNode[];
    edges: SaberFlowEdge[];
  }): void {
    if (params.nodes.length > 0) {
      selectedNodeId = params.nodes[0].id;
    } else {
      selectedNodeId = null;
    }
  }

  function navigate(direction: DirectionKey): void {
    const graph = canvasGraph;
    if (!selectedNodeId || !graph.nodes.some((node) => node.id === selectedNodeId)) {
      if (!wrapperEl) return;
      const rect = wrapperEl.getBoundingClientRect();
      const center = flow.screenToFlowPosition({
        x: rect.left + rect.width / 2,
        y: rect.top + rect.height / 2,
      });
      const nearest = nearestNodeToPoint(graph.nodes, center);
      if (nearest) selectNode(nearest);
      return;
    }
    const targetId = findDirectionalNode(graph.nodes, selectedNodeId, direction);
    if (!targetId) return;
    selectNode(targetId);
    const target = graph.nodes.find((node) => node.id === targetId);
    if (!target) return;
    const center = nodeCenter(target);
    void flow.setCenter(center.x, center.y, {
      zoom: flow.getZoom(),
      duration: 140,
    });
  }

  function wireRecent(): void {
    if (recentNodeIds.length < 2) {
      showToast("Add two nodes with 'a' before using 'w'");
      return;
    }
    const [olderId, latestId] = recentNodeIds.slice(-2);
    const result = findBestEffortWirePairs(canvasGraph, olderId, latestId);
    if (result.skippedReason) {
      showToast(result.skippedReason);
      return;
    }
    let graph = canvasGraph;
    const newEdges: SaberFlowEdge[] = [];
    for (const pair of result.wires) {
      const check = validateConnectionPins(graph, pair.sourcePinId, pair.targetPinId);
      if (!check.ok) continue;
      const wire = buildWire(graph, newId("wire"), pair.sourcePinId, pair.targetPinId);
      if (!wire) continue;
      graph = { ...graph, wires: [...graph.wires, wire] };
      newEdges.push(toFlowEdge(wire));
    }
    if (newEdges.length === 0) {
      showToast("No unambiguous compatible pairs to wire");
      return;
    }
    flowEdges = [...flowEdges, ...newEdges];
    markDirty();
    const older = graph.nodes.find((node) => node.id === olderId);
    const latest = graph.nodes.find((node) => node.id === latestId);
    let message = `Wired ${newEdges.length} connection${newEdges.length === 1 ? "" : "s"}: ${older?.title ?? "?"} → ${latest?.title ?? "?"}`;
    if (result.skippedAmbiguous.length > 0) {
      message += ` · skipped ${result.skippedAmbiguous.length} ambiguous pair${result.skippedAmbiguous.length === 1 ? "" : "s"}`;
    }
    showToast(message);
  }

  async function openSearch(): Promise<void> {
    if (!wrapperEl) return;
    const rect = wrapperEl.getBoundingClientRect();
    let clientX = lastPointer?.x ?? rect.left + rect.width / 2;
    let clientY = lastPointer?.y ?? rect.top + rect.height / 2;
    if (
      clientX < rect.left ||
      clientX > rect.right ||
      clientY < rect.top ||
      clientY > rect.bottom
    ) {
      clientX = rect.left + rect.width / 2;
      clientY = rect.top + rect.height / 2;
    }
    const flowPoint = flow.screenToFlowPosition({ x: clientX, y: clientY });
    const popoverWidth = 380;
    const popoverHeight = 340;
    search = {
      open: true,
      screenX: Math.max(8, Math.min(clientX, window.innerWidth - popoverWidth - 8)),
      screenY: Math.max(48, Math.min(clientY, window.innerHeight - popoverHeight - 8)),
      flowX: flowPoint.x,
      flowY: flowPoint.y,
      query: "",
      index: 0,
    };
    await tick();
    searchInput?.focus();
  }

  function closeSearch(): void {
    search.open = false;
    search.query = "";
    search.index = 0;
    searchInput?.blur();
  }

  function insertDefinition(definition: NodeDefinition): void {
    const node = createNodeAt(definition, search.flowX, search.flowY);
    flowNodes = [...flowNodes, toFlowNode(node)];
    selectNode(node.id);
    updateRecent(node.id);
    markDirty();
    closeSearch();
  }

  function handleSearchKeydown(event: KeyboardEvent): void {
    event.stopPropagation();
    if (event.key === "ArrowDown") {
      event.preventDefault();
      if (searchResults.length > 0) {
        search.index = (activeIndex + 1) % searchResults.length;
      }
    } else if (event.key === "ArrowUp") {
      event.preventDefault();
      if (searchResults.length > 0) {
        search.index = (activeIndex - 1 + searchResults.length) % searchResults.length;
      }
    } else if (event.key === "Enter") {
      event.preventDefault();
      if (activeResult) insertDefinition(activeResult);
    } else if (event.key === "Escape") {
      event.preventDefault();
      closeSearch();
    }
  }

  function isEditableTarget(target: EventTarget | null): boolean {
    if (!(target instanceof HTMLElement)) return false;
    const tag = target.tagName;
    return tag === "INPUT" || tag === "TEXTAREA" || tag === "SELECT" || target.isContentEditable;
  }

  function handleKeydown(event: KeyboardEvent): void {
    if (search.open) return;
    if (isEditableTarget(event.target)) return;
    if ((event.ctrlKey || event.metaKey) && event.key.toLowerCase() === "s") {
      event.preventDefault();
      void saveGraph();
      return;
    }
    if (event.ctrlKey || event.metaKey || event.altKey) return;
    if (event.key === "a") {
      event.preventDefault();
      void openSearch();
    } else if (event.key === "w") {
      event.preventDefault();
      wireRecent();
    } else if (event.key === "h" || event.key === "j" || event.key === "k" || event.key === "l") {
      event.preventDefault();
      navigate(event.key as DirectionKey);
    } else if (event.key === "Escape") {
      event.preventDefault();
      closeSearch();
      clearSelection();
    }
  }

  function handlePointerMove(event: PointerEvent): void {
    lastPointer = { x: event.clientX, y: event.clientY };
  }
</script>

<svelte:window onkeydown={handleKeydown} />

<div
  class="graph-canvas"
  role="application"
  aria-label="Saber graph canvas"
  bind:this={wrapperEl}
  onpointermove={handlePointerMove}
>
  {#if loading}
    <div class="canvas-status">Loading graph…</div>
  {:else if loadError}
    <div class="canvas-status error">
      <p>Could not load graph: {loadError}</p>
      <button class="primary-button" onclick={() => void loadGraph()}>Retry</button>
    </div>
  {:else}
    <div class="graph-toolbar">
      <div class="graph-path" title={graphPath}>
        {graphPath}{#if dirty}<span class="dirty-dot" title="Unsaved changes">●</span>{/if}
      </div>
      <div class="lint-summary">
        {#if errorCount > 0}
          <span class="lint-badge error">{errorCount} errors</span>
        {/if}
        {#if warningCount > 0}
          <span class="lint-badge warning">{warningCount} warnings</span>
        {/if}
        {#if errorCount === 0 && warningCount === 0}
          <span class="lint-badge ok">clean</span>
        {/if}
      </div>
      <button class="toolbar-button" onclick={() => void saveGraph()} disabled={saving}>
        {saving ? "Saving…" : "Save"}
      </button>
    </div>

    <SvelteFlow
      bind:nodes={flowNodes}
      bind:edges={flowEdges}
      {nodeTypes}
      {edgeTypes}
      connectionMode={ConnectionMode.Loose}
      deleteKey={["Backspace", "Delete"]}
      minZoom={0.15}
      maxZoom={2.5}
      fitView={false}
      onconnect={handleConnect}
      onnodeclick={({ node }) => {
        selectedNodeId = node.id;
      }}
      onedgeclick={() => {
        selectedNodeId = null;
      }}
      onpaneclick={() => {
        selectedNodeId = null;
        if (search.open) closeSearch();
      }}
      onselectionchange={handleSelectionChange}
      onnodedragstop={() => markDirty()}
      ondelete={handleDelete}
    >
      <Background />
      <Controls />
    </SvelteFlow>

    {#if search.open}
      <div
        class="node-search"
        style={`left:${search.screenX}px;top:${search.screenY}px;`}
      >
        <input
          bind:this={searchInput}
          bind:value={search.query}
          class="node-search-input"
          placeholder="Add node…"
          spellcheck={false}
          autocomplete="off"
          onkeydown={handleSearchKeydown}
          oninput={() => {
            search.index = 0;
          }}
        />
        <div class="node-search-results">
          {#if searchResults.length === 0}
            <div class="search-empty">No nodes match “{search.query}”</div>
          {:else}
            {#each searchResults as definition, index (`${definition.catalogPath ?? "builtin"}:${definition.name}:${index}`)}
              <button
                class={`search-result ${index === activeIndex ? "active" : ""}`}
                onmousedown={(event) => {
                  event.preventDefault();
                  insertDefinition(definition);
                }}
                title={definition.catalogPath ?? "built-in"}
              >
                <span class={`search-kind kind-${definition.kind}`}>
                  {definition.kind === "graph" ? "G" : definition.kind === "builtin" ? "B" : "S"}
                </span>
                <span class="search-name">{definition.name}</span>
                {#if definition.language}
                  <span class="search-meta">{definition.language}</span>
                {/if}
                {#if definition.catalogPath}
                  <span class="search-path">{definition.catalogPath}</span>
                {/if}
                {#if getHighestSeverity(definition.issues)}
                  <span class={`status-dot severity-${getHighestSeverity(definition.issues)}`}></span>
                {/if}
              </button>
            {/each}
          {/if}
        </div>
        <div class="node-search-help">↑↓ navigate · Enter add · Esc cancel</div>
      </div>
    {/if}

    {#if diagnostics.length > 0}
      <div class="canvas-diagnostics">
        <div class="diagnostics-title">Diagnostics</div>
        <div class="diagnostics-list">
          {#each diagnostics as diagnostic, index (`${diagnostic.severity}:${diagnostic.code}:${diagnostic.elementId ?? ""}:${index}`)}
            <div class={`diagnostic-row severity-${diagnostic.severity}`}>
              <span class="diagnostic-severity">{diagnostic.severity}</span>
              <code>{diagnostic.code}</code>
              <span>{diagnostic.message}</span>
            </div>
          {/each}
        </div>
      </div>
    {/if}

    {#if toast}
      <div class="canvas-toast">{toast}</div>
    {/if}
  {/if}
</div>
