<script lang="ts">
  import { onDestroy, onMount, setContext, tick } from "svelte";
  import {
    Background,
    ConnectionMode,
    Controls,
    MarkerType,
    SvelteFlow,
    ViewportPortal,
    useSvelteFlow,
    type Connection,
    type Edge,
    type Node,
  } from "@xyflow/svelte";
  import SaberNode from "./SaberNode.svelte";
  import SaberEdge from "./SaberEdge.svelte";
  import Icon from "./Icon.svelte";
  import NodeDetailsPanel from "./NodeDetailsPanel.svelte";
  import CommentDetailsPanel from "./CommentDetailsPanel.svelte";
  import GraphVariablesDialog from "./GraphVariablesDialog.svelte";
  import {
    checkGraph,
    deleteTextFile,
    listenGraphTrace,
    pythonNodeDocstring,
    rustNodeDocstring,
    readTextFile,
    runGraph as executeGraph,
    runNodeTests,
    writeTextFile,
  } from "../lib/tauri";
  import { getHighestSeverity, parentDirectory } from "../lib/catalog";
  import { saveNodeTests } from "../lib/nodeTestsService";
  import { findTestSuite, testSuiteKey } from "../lib/testsFile";
  import { eventMatchesBinding, type Keybindings } from "../lib/keybindings";
  import type {
    CheckGraphResult,
    NodeDefinition,
    NodeTestSuite,
    ProjectModel,
    RunExecutionRecord,
    RunGraphResult,
    RunTraceEvent,
    TestCase,
    TestRunResult,
    TestSuiteReport,
  } from "../lib/types";
  import { newId } from "../lib/canvas/ids";
  import {
    nextBreakTupleLabel,
    removeBreakTupleOutputPin,
  } from "../lib/canvas/breakTuple";
  import type { EdgeStyle } from "../lib/canvas/edgeStyle";
  import { commentBackgroundCss, commentStrokeColor } from "../lib/canvas/comments";
  import {
    parseGraphSignalsDetailed,
    type GraphSignalDef,
    type GraphSignalIssue,
  } from "../lib/graphSignals";
  import {
    buildGraphVariable,
    parseGraphVarsDetailed,
    removeGraphVariable,
    renameGraphVariable as renameVariableInList,
    serializeGraphVars,
    updateGraphVariable as updateVariableInList,
    validateGraphVariableName,
    type GraphVariableDef,
    type GraphVariableIssue,
    type GraphVariablePatch,
    type NewGraphVariableInput,
  } from "../lib/graphVars";
  import { inferLiteralType } from "../lib/canvas/literals";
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
  import { deriveRunNodeStates, formatRunTuple, formatRunValue } from "../lib/runReport";
  import {
    buildVariablePaletteItems,
    variableTypeLabel,
    type VariablePaletteItem,
  } from "../lib/variablePalette";
  import {
    applyLiveTraceEvent,
    createLiveTraceState,
    describeTraceEvent,
    expireActiveWire,
    type LiveTraceState,
  } from "../lib/liveRun";
  import {
    importExcalidrawGraph,
    serializeCanvasGraph,
  } from "../lib/canvas/excalidraw";
  import { SnapshotHistory } from "../lib/canvas/history";
  import {
    createNodeAt,
    dynamicExecSideForBuiltin,
    MAX_VARIABLE_EXEC_PINS,
    MIN_VARIABLE_EXEC_PINS,
    nodeCenter,
    syncNodeLayout,
  } from "../lib/canvas/layout";
  import { findDirectionalNode, nearestNodeToPoint, type DirectionKey } from "../lib/canvas/navigation";
  import type {
    CanvasComment,
    CanvasDiagnostic,
    CanvasGraph,
    CanvasNode,
    CanvasPin,
    CanvasWire,
  } from "../lib/canvas/types";
  import {
    buildCanvasDiagnosticContext,
    validateCanvasGraph,
  } from "../lib/canvas/validation";
  import { resolveDiagnosticTarget } from "../lib/canvas/diagnostics";
  import { defaultNodeOrder, effectiveOrderNumbers, orphanNodeIds } from "../lib/canvas/order";
  import {
    buildWire,
    findBestEffortWirePairs,
    normalizeConnection,
    validateConnectionPins,
  } from "../lib/canvas/wiring";

  interface Props {
    project: ProjectModel;
    keybindings: Keybindings;
    edgeStyle: EdgeStyle;
    graphPath: string;
    active?: boolean;
    onDirtyChange?: (dirty: boolean) => void;
    onUseAsGraphNode?: (graphPath: string) => void;
    onProjectChanged?: () => Promise<void> | void;
    onCreateNodeRequested?: (
      directory: string,
      position: { x: number; y: number },
      onCreated: (definition: NodeDefinition) => void,
    ) => void;
    onVariablesStateChange?: (
      state: {
        graphPath: string;
        variables: GraphVariableDef[];
        issues: GraphVariableIssue[];
        referenceCounts: Record<string, number>;
      } | null,
    ) => void;
    onVariablesActions?: (
      actions: { graphPath: string; openDialog: () => void } | null,
    ) => void;
    onOpenNodeScriptInNewTab?: (definition: NodeDefinition) => void;
    onOpenNodeGraphInNewTab?: (graphPath: string) => void;
    onEditGraphInPlace?: (graphPath: string, nodeId: string, nodeName: string) => void;
    onPrepareRun?: (graphPath: string) => Promise<boolean> | boolean;
    onRegisterSaveAction?: (
      graphPath: string,
      save: (() => Promise<boolean>) | null,
    ) => void;
  }

  let {
    project,
    keybindings,
    edgeStyle,
    graphPath,
    active = true,
    onDirtyChange,
    onUseAsGraphNode,
    onProjectChanged,
    onCreateNodeRequested,
    onVariablesStateChange,
    onVariablesActions,
    onOpenNodeScriptInNewTab,
    onOpenNodeGraphInNewTab,
    onEditGraphInPlace,
    onPrepareRun,
    onRegisterSaveAction,
  }: Props = $props();

  interface SaberNodeData extends Record<string, unknown> {
    canvas: CanvasNode;
    onLiteralChange?: (value: string) => void;
    onDoubleClick?: () => void;
  }
  interface SaberEdgeData extends Record<string, unknown> {
    wire: CanvasWire;
    onAddWaypoint?: (clientX: number, clientY: number) => void;
    onMoveWaypoint?: (index: number, clientX: number, clientY: number) => void;
    onRemoveWaypoint?: (index: number) => void;
  }
  type SaberFlowNode = Node<SaberNodeData, "saber">;
  type SaberFlowEdge = Edge<SaberEdgeData, "saber">;

  const nodeTypes = { saber: SaberNode };
  const edgeTypes = { saber: SaberEdge };

  const flow = useSvelteFlow();

  let flowNodes = $state<SaberFlowNode[]>([]);
  let flowEdges = $state<SaberFlowEdge[]>([]);
  let canUndo = $state(false);
  let canRedo = $state(false);
  let baseDiagnostics = $state<CanvasDiagnostic[]>([]);
  let loading = $state(true);
  let loadError = $state<string | null>(null);
  let dirty = $state(false);
  let saving = $state(false);
  let running = $state(false);
  let runResult = $state<RunGraphResult | null>(null);
  let runError = $state<string | null>(null);
  let checking = $state(false);
  let checkResult = $state<CheckGraphResult | null>(null);
  let checkError = $state<string | null>(null);
  let outputKind = $state<"run" | "check">("run");
  let liveTrace = $state<LiveTraceState>(createLiveTraceState());
  let liveEvents = $state<RunTraceEvent[]>([]);
  let liveRunId: string | null = null;
  const liveEdgeTimers = new Map<string, ReturnType<typeof setTimeout>>();
  const MAX_LIVE_EVENTS = 200;
  let outputOpen = $state(false);
  let testReports = $state<Record<string, TestSuiteReport>>({});
  let runningTestKeys = $state<Record<string, boolean>>({});
  let testsRunning = $state(false);
  let testRunResult = $state<TestRunResult | null>(null);
  let testRunError = $state<string | null>(null);
  let testPanelOpen = $state(false);
  let selectedNodeId = $state<string | null>(null);
  let selectedNodeIds = $state<string[]>([]);
  let selectionAnchorId = $state<string | null>(null);
  let highlightedNodeId = $state<string | null>(null);
  let comments = $state<CanvasComment[]>([]);
  let graphVariables = $state<GraphVariableDef[]>([]);
  let graphVarsLoaded = $state(false);
  let graphVarsIssues = $state<GraphVariableIssue[]>([]);
  let graphSignals = $state<GraphSignalDef[]>([]);
  let graphSignalsLoaded = $state(false);
  let graphSignalsIssues = $state<GraphSignalIssue[]>([]);
  let variablesDialogOpen = $state(false);
  let nodeContextMenu = $state<{ x: number; y: number; nodeId: string } | null>(null);
  let selectedCommentId = $state<string | null>(null);
  let editingCommentId = $state<string | null>(null);
  let detailsOpen = $state(true);
  let docstring = $state<string | null>(null);
  let docstringLoading = $state(false);
  let recentNodeIds = $state<string[]>([]);
  let toast = $state<string | null>(null);
  let toastTimer: ReturnType<typeof setTimeout> | null = null;
  let wrapperEl = $state<HTMLDivElement | null>(null);
  let lastPointer = $state<{ x: number; y: number } | null>(null);
  let search = $state({
    open: false,
    mode: "insert" as "insert" | "select",
    screenX: 0,
    screenY: 0,
    flowX: 0,
    flowY: 0,
    query: "",
    index: 0,
  });
  let searchInput = $state<HTMLInputElement | null>(null);
  let tabHoldTimer: ReturnType<typeof setTimeout> | null = null;
  let tabDown = false;
  let tabHoldTriggered = false;
  let tabBackwards = false;
  let commentDrag: {
    id: string;
    startFlowX: number;
    startFlowY: number;
    startX: number;
    startY: number;
    moved: boolean;
    stickyNodes: Array<{ id: string; x: number; y: number }>;
  } | null = null;
  let commentResize: {
    id: string;
    startFlowX: number;
    startFlowY: number;
    startWidth: number;
    startHeight: number;
    moved: boolean;
  } | null = null;

  const diagnosticsContext = $state<CanvasDiagnosticsContext>({
    nodeSeverity: new Map(),
    edgeSeverity: new Map(),
    pinSeverity: new Map(),
    nodeMessages: new Map(),
    edgeMessages: new Map(),
  });
  setContext(CANVAS_DIAGNOSTICS_KEY, diagnosticsContext);
  const testsContext = $state<CanvasTestsContext>({
    nodeStatus: new Map(),
    nodeMessages: new Map(),
  });
  setContext(CANVAS_TESTS_KEY, testsContext);
  const runContext = $state<CanvasRunContext>({
    nodeStatus: new Map(),
    nodeCounts: new Map(),
    nodeMessages: new Map(),
  });
  setContext(CANVAS_RUN_KEY, runContext);
  const liveContext: CanvasLiveContext = {
    get activeNodeIds() {
      return liveTrace.activeNodeIds;
    },
    get suspendedNodeIds() {
      return liveTrace.suspendedNodeIds;
    },
    get failedNodeIds() {
      return liveTrace.failedNodeIds;
    },
    get loopCounts() {
      return liveTrace.loopCounts;
    },
    get activeWireIds() {
      return liveTrace.activeWireIds;
    },
  };
  setContext(CANVAS_LIVE_KEY, liveContext);
  const selectionContext: CanvasSelectionContext = {
    get orderNumbers() {
      return effectiveOrderNumbers(canvasGraph, selectedNodeIds);
    },
    get selectionOrdered() {
      return selectedNodeIds.length > 1;
    },
    get activeNodeId() {
      return selectedNodeId;
    },
    get highlightedNodeId() {
      return highlightedNodeId;
    },
  };
  setContext(CANVAS_SELECTION_KEY, selectionContext);

  function currentCanvasGraph(): CanvasGraph {
    return {
      nodes: flowNodes.map((node) => ({
        ...node.data.canvas,
        x: node.position.x,
        y: node.position.y,
      })),
      wires: flowEdges.flatMap((edge) => (edge.data ? [edge.data.wire] : [])),
      comments: comments.map((comment) => ({ ...comment })),
    };
  }

  function cloneGraph(graph: CanvasGraph): CanvasGraph {
    return JSON.parse(JSON.stringify(graph)) as CanvasGraph;
  }

  function graphKey(graph: CanvasGraph): string {
    return JSON.stringify({
      nodes: graph.nodes.map((node) => {
        const { definition: _definition, ...rest } = node;
        return rest;
      }),
      wires: graph.wires,
      comments: graph.comments ?? [],
    });
  }

  const history = new SnapshotHistory<CanvasGraph>(
    { nodes: [], wires: [], comments: [] },
    { keyOf: graphKey },
  );

  const canvasGraph = $derived.by((): CanvasGraph => currentCanvasGraph());

  const liveDiagnostics = $derived(
    validateCanvasGraph(canvasGraph, project, graphPath, {
      variables: graphVariables,
      loaded: graphVarsLoaded,
      signals: graphSignals,
      signalsLoaded: graphSignalsLoaded,
    }),
  );
  const sidecarDiagnostics = $derived.by((): CanvasDiagnostic[] => [
    ...graphVarsIssues.map((issue) => ({
      severity: issue.severity,
      code: issue.code,
      message: issue.message,
      elementId: null,
    })),
    ...graphSignalsIssues.map((issue) => ({
      severity: issue.severity,
      code: issue.code,
      message: issue.message,
      elementId: null,
    })),
  ]);
  const diagnostics = $derived.by((): CanvasDiagnostic[] => {
    const merged = new Map<string, CanvasDiagnostic>();
    for (const diagnostic of [...baseDiagnostics, ...sidecarDiagnostics, ...liveDiagnostics]) {
      const key = `${diagnostic.severity}|${diagnostic.code}|${diagnostic.elementId ?? ""}|${diagnostic.message}`;
      if (!merged.has(key)) merged.set(key, diagnostic);
    }
    return [...merged.values()];
  });

  const errorCount = $derived(diagnostics.filter((diagnostic) => diagnostic.severity === "error").length);
  const warningCount = $derived(
    diagnostics.filter((diagnostic) => diagnostic.severity === "warning").length,
  );
  const areaComments = $derived(comments.filter((comment) => comment.kind === "area"));
  const labelComments = $derived(comments.filter((comment) => comment.kind === "label"));
  const graphVarsPath = $derived(graphPath.replace(/\.excalidraw$/, ".vars"));
  const graphSignalsPath = $derived(graphPath.replace(/\.excalidraw$/, ".signals"));
  const variableReferenceCounts = $derived.by((): Record<string, number> => {
    const counts: Record<string, number> = {};
    for (const node of flowNodes) {
      const canvas = node.data.canvas;
      if (canvas.title !== "var" && canvas.title !== "var_set") continue;
      const name = (canvas.variableName ?? "").trim();
      if (name) counts[name] = (counts[name] ?? 0) + 1;
    }
    return counts;
  });
  $effect(() => {
    if (active) return;
    resetTabState();
    commentDrag = null;
    commentResize = null;
    nodeContextMenu = null;
    if (search.open) closeSearch();
  });
  $effect(() => {
    if (!active) return;
    onVariablesStateChange?.({
      graphPath,
      variables: graphVariables,
      issues: graphVarsIssues,
      referenceCounts: variableReferenceCounts,
    });
    return () => onVariablesStateChange?.(null);
  });
  $effect(() => {
    if (!active) return;
    onVariablesActions?.({
      graphPath,
      openDialog: () => {
        variablesDialogOpen = true;
      },
    });
    return () => onVariablesActions?.(null);
  });

  $effect(() => {
    onRegisterSaveAction?.(graphPath, () => saveGraph({ quiet: true }));
    return () => onRegisterSaveAction?.(graphPath, null);
  });

  const selectedComment = $derived(
    comments.find((comment) => comment.id === selectedCommentId) ?? null,
  );
  const selectedEdgeCount = $derived(flowEdges.filter((edge) => edge.selected).length);
  const selectedWireStyle = $derived.by((): "curved" | "orthogonal" | "mixed" | null => {
    const selected = flowEdges.filter((edge) => edge.selected && edge.data);
    if (selected.length === 0) return null;
    const allElbowed = selected.every((edge) => edge.data!.wire.elbowed);
    const allCurved = selected.every((edge) => !edge.data!.wire.elbowed);
    return allElbowed ? "orthogonal" : allCurved ? "curved" : "mixed";
  });
  const selectedCanvas = $derived(
    flowNodes.find((node) => node.id === selectedNodeId)?.data.canvas ?? null,
  );
  const nodeContextMenuCanvas = $derived(
    nodeContextMenu
      ? flowNodes.find((node) => node.id === nodeContextMenu!.nodeId)?.data.canvas ?? null
      : null,
  );
  const selectedDefinition = $derived(selectedCanvas?.definition ?? null);
  const selectedTestSuite = $derived(
    selectedDefinition ? findTestSuite(project, selectedDefinition) : null,
  );
  const selectedTestKey = $derived(
    selectedDefinition?.catalogPath
      ? testSuiteKey(selectedDefinition.catalogPath, selectedDefinition.name)
      : null,
  );
  const selectedTestReport = $derived(
    selectedTestKey ? testReports[selectedTestKey] ?? null : null,
  );
  const selectedTestRunning = $derived(
    selectedTestKey ? Boolean(runningTestKeys[selectedTestKey]) : false,
  );
  const anyTestRunning = $derived(Object.values(runningTestKeys).some(Boolean));
  const selectedNodeDiagnostics = $derived.by((): CanvasDiagnostic[] => {
    const canvas = selectedCanvas;
    if (!canvas) return [];
    const ids = new Set<string>([canvas.id, ...canvas.pins.map((pin) => pin.id)]);
    return diagnostics.filter(
      (diagnostic) => diagnostic.elementId !== null && ids.has(diagnostic.elementId),
    );
  });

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
  type InsertPaletteItem =
    | { kind: "definition"; definition: NodeDefinition }
    | VariablePaletteItem
    | { kind: "label-comment" }
    | { kind: "area-comment" }
    | { kind: "create" };

  const variablePaletteItems = $derived(
    buildVariablePaletteItems(graphVariables, search.query),
  );

  const insertPaletteItems = $derived.by((): InsertPaletteItem[] => {
    const query = search.query.trim().toLowerCase();
    const commentTerms = ["note", "comment", "label", "area", "annotation", "attach"];
    const showComments =
      !query || commentTerms.some((term) => term.includes(query) || query.includes(term));
    const catalogItems = searchResults
      .filter((definition) => definition.name !== "var" && definition.name !== "var_set")
      .map((definition) => ({ kind: "definition" as const, definition }));
    const items: InsertPaletteItem[] = [
      ...variablePaletteItems,
      ...catalogItems,
    ];
    if (showComments) {
      items.push({ kind: "label-comment" as const });
      items.push({ kind: "area-comment" as const });
    }
    items.push({ kind: "create" as const });
    return items;
  });

  const hasInsertMatches = $derived(
    insertPaletteItems.some(
      (item) =>
        item.kind !== "label-comment" &&
        item.kind !== "area-comment" &&
        item.kind !== "create",
    ),
  );
  const selectPaletteNodes = $derived.by((): CanvasNode[] => {
    const query = search.query.trim().toLowerCase();
    const nodes = canvasGraph.nodes;
    if (!query) return nodes;
    return nodes.filter((node) =>
      `${node.title} ${node.id}`.toLowerCase().includes(query),
    );
  });
  const paletteLength = $derived(
    search.mode === "insert" ? insertPaletteItems.length : selectPaletteNodes.length,
  );
  const activeIndex = $derived(
    paletteLength > 0 ? Math.max(0, Math.min(search.index, paletteLength - 1)) : 0,
  );
  const activeInsertItem = $derived(
    search.mode === "insert" ? insertPaletteItems[activeIndex] ?? null : null,
  );
  const activeSelectNode = $derived(
    search.mode === "select" ? selectPaletteNodes[activeIndex] ?? null : null,
  );

  $effect(() => {
    if (!search.open || search.mode !== "select") {
      highlightedNodeId = null;
      return;
    }
    const node = activeSelectNode;
    highlightedNodeId = node?.id ?? null;
    if (node) {
      const center = nodeCenter(node);
      void flow.setCenter(center.x, center.y, {
        zoom: flow.getZoom(),
        duration: 120,
      });
    }
  });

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

  $effect(() => {
    const status = new Map<string, "running" | "passed" | "failed">();
    const messages = new Map<string, string>();
    for (const node of flowNodes) {
      const definition = node.data.canvas.definition;
      if (!definition?.catalogPath) continue;
      const key = testSuiteKey(definition.catalogPath, definition.name);
      if (runningTestKeys[key]) {
        status.set(node.id, "running");
        messages.set(node.id, "Node tests running…");
        continue;
      }
      const report = testReports[key];
      if (!report) continue;
      status.set(node.id, report.status === "passed" ? "passed" : "failed");
      const failure = report.cases.find((testCase) => testCase.status !== "passed");
      const message =
        failure?.message ??
        report.message ??
        (report.status === "passed" ? "Node tests passed" : "Node tests failed");
      messages.set(node.id, message);
    }
    testsContext.nodeStatus = status;
    testsContext.nodeMessages = messages;
  });

  $effect(() => {
    const validNodeIds = new Set(flowNodes.map((node) => node.id));
    const states = deriveRunNodeStates(runResult?.report ?? null, validNodeIds);
    const status = new Map<string, "executed" | "failed">();
    const counts = new Map<string, number>();
    const messages = new Map<string, string>();
    for (const [nodeId, state] of states) {
      status.set(nodeId, state.status);
      counts.set(nodeId, state.count);
      messages.set(nodeId, state.message);
    }
    runContext.nodeStatus = status;
    runContext.nodeCounts = counts;
    runContext.nodeMessages = messages;
  });

  $effect(() => {
    const canvas = selectedCanvas;
    const definition = canvas?.definition ?? null;
    if (
      !canvas ||
      !definition ||
      definition.kind !== "script" ||
      (definition.language !== "python" && definition.language !== "rust") ||
      !definition.script
    ) {
      docstring = null;
      docstringLoading = false;
      return;
    }
    const script = definition.script;
    const functionName = definition.name;
    const loadDocstring =
      definition.language === "rust" ? rustNodeDocstring : pythonNodeDocstring;
    let cancelled = false;
    docstring = null;
    docstringLoading = true;
    void loadDocstring(project.root, script, functionName)
      .then((text) => {
        if (!cancelled) docstring = text;
      })
      .catch(() => {
        if (!cancelled) docstring = null;
      })
      .finally(() => {
        if (!cancelled) docstringLoading = false;
      });
    return () => {
      cancelled = true;
    };
  });

  onMount(() => {
    void loadGraph();
  });

  onDestroy(() => {
    if (toastTimer) clearTimeout(toastTimer);
    resetTabState();
  });

  function toFlowNode(node: CanvasNode): SaberFlowNode {
    return {
      id: node.id,
      type: "saber",
      position: { x: node.x, y: node.y },
      data: {
        canvas: node,
        onLiteralChange:
          node.definition?.name === "literal"
            ? (value: string) => updateLiteralValue(node.id, value)
            : undefined,
        onDoubleClick:
          node.definition?.kind === "graph" && node.definition.graph
            ? () => openGraphInPlace(node)
            : undefined,
      },
    };
  }

  function syncHistoryFlags(): void {
    canUndo = history.canUndo;
    canRedo = history.canRedo;
    dirty = history.isDirty;
  }

  function commitGraph(options: { coalesceKey?: string | null } = {}): boolean {
    const changed = history.checkpoint(cloneGraph(currentCanvasGraph()), options);
    if (changed) syncHistoryFlags();
    return changed;
  }

  function applySnapshot(snapshot: CanvasGraph): void {
    const definitions = new Map(
      [...project.builtins, ...project.nodes].map((definition) => [definition.name, definition]),
    );
    for (const node of snapshot.nodes) {
      if (node.definition) {
        node.definition = definitions.get(node.title) ?? node.definition;
      }
    }
    const validIds = new Set(snapshot.nodes.map((node) => node.id));
    selectedNodeIds = selectedNodeIds.filter(
      (id, index) => validIds.has(id) && selectedNodeIds.indexOf(id) === index,
    );
    if (selectedNodeId && !validIds.has(selectedNodeId)) {
      selectedNodeId = selectedNodeIds[selectedNodeIds.length - 1] ?? null;
    } else if (!selectedNodeId && selectedNodeIds.length > 0) {
      selectedNodeId = selectedNodeIds[selectedNodeIds.length - 1] ?? null;
    }
    if (selectionAnchorId && !validIds.has(selectionAnchorId)) {
      selectionAnchorId = selectedNodeId;
    }
    const selectedSet = new Set(selectedNodeIds);
    comments = (snapshot.comments ?? []).map((comment) => ({ ...comment }));
    if (selectedCommentId && !comments.some((comment) => comment.id === selectedCommentId)) {
      selectedCommentId = null;
    }
    editingCommentId = null;
    flowNodes = snapshot.nodes.map((node) => ({
      ...toFlowNode(node),
      selected: selectedSet.has(node.id),
    }));
    flowEdges = snapshot.wires.map((wire) => toFlowEdge(wire));
    recentNodeIds = recentNodeIds.filter((nodeId) => validIds.has(nodeId));
  }

  function undoGraph(): void {
    const snapshot = history.undo();
    if (!snapshot) return;
    applySnapshot(cloneGraph(snapshot));
    syncHistoryFlags();
  }

  function redoGraph(): void {
    const snapshot = history.redo();
    if (!snapshot) return;
    applySnapshot(cloneGraph(snapshot));
    syncHistoryFlags();
  }

  function updateLiteralValue(nodeId: string, value: string): void {
    let changed = false;
    flowNodes = flowNodes.map((node) => {
      if (node.id !== nodeId || node.data.canvas.literalValue === value) return node;
      changed = true;
      const literalType = inferLiteralType(value);
      return {
        ...node,
        data: {
          ...node.data,
          canvas: {
            ...node.data.canvas,
            literalValue: value,
            pins: node.data.canvas.pins.map((pin) =>
              pin.kind === "data" && pin.side === "output"
                ? { ...pin, type: literalType }
                : pin,
            ),
          },
        },
      };
    });
    if (changed) commitGraph({ coalesceKey: `literal:${nodeId}` });
  }

  function updateEventNode(
    nodeId: string,
    patch: {
      eventName?: string;
      signalId?: string | null;
      eventMode?: "sequence" | "parallel";
    },
  ): void {
    let changed = false;
    flowNodes = flowNodes.map((node) => {
      const canvas = node.data.canvas;
      if (node.id !== nodeId || (canvas.title !== "emit" && canvas.title !== "listen")) {
        return node;
      }
      const signalId =
        patch.signalId !== undefined ? patch.signalId : canvas.signalId ?? null;
      const selectedSignal = signalId
        ? graphSignals.find((signal) => signal.id === signalId)
        : null;
      const eventName =
        patch.signalId !== undefined
          ? selectedSignal?.name ?? ""
          : patch.eventName ?? canvas.eventName ?? "";
      const eventMode =
        canvas.title === "emit"
          ? patch.eventMode ?? canvas.eventMode ?? "sequence"
          : canvas.eventMode;
      if (
        canvas.eventName === eventName &&
        (canvas.signalId ?? null) === (signalId || null) &&
        canvas.eventMode === eventMode
      ) {
        return node;
      }
      changed = true;
      return {
        ...node,
        data: {
          ...node.data,
          canvas: { ...canvas, eventName, signalId: signalId || null, eventMode },
        },
      };
    });
    if (changed) {
      commitGraph({ coalesceKey: `event-config:${nodeId}` });
    }
  }

  function addExecPin(nodeId: string, side: "input" | "output"): void {
    let blocked = false;
    let changed = false;
    flowNodes = flowNodes.map((node) => {
      if (node.id !== nodeId) return node;
      const canvas = node.data.canvas;
      if (dynamicExecSideForBuiltin(canvas.title) !== side) return node;
      const sidePins = canvas.pins.filter(
        (pin) => pin.kind === "exec" && pin.side === side,
      );
      if (sidePins.length >= MAX_VARIABLE_EXEC_PINS) {
        blocked = true;
        return node;
      }
      const nextOrdinal =
        Math.max(-1, ...sidePins.map((pin) => pin.ordinal)) + 1;
      const pin: CanvasPin = {
        id: newId("pin"),
        kind: "exec",
        side,
        label: null,
        type: null,
        isError: false,
        ordinal: nextOrdinal,
      };
      changed = true;
      return {
        ...node,
        data: {
          ...node.data,
          canvas: syncNodeLayout({ ...canvas, pins: [...canvas.pins, pin] }),
        },
      };
    });
    if (blocked) showToast(`Maximum ${MAX_VARIABLE_EXEC_PINS} exec ${side} pins`);
    if (changed) commitGraph({ coalesceKey: `exec-pins:${nodeId}` });
  }

  function removeExecPin(nodeId: string, pinId: string): void {
    let blocked = false;
    let changed = false;
    flowEdges = flowEdges.filter(
      (edge) =>
        edge.data?.wire.sourcePinId !== pinId && edge.data?.wire.targetPinId !== pinId,
    );
    flowNodes = flowNodes.map((node) => {
      if (node.id !== nodeId) return node;
      const canvas = node.data.canvas;
      const target = canvas.pins.find((pin) => pin.id === pinId);
      if (!target || target.kind !== "exec") return node;
      const sidePins = canvas.pins.filter(
        (pin) => pin.kind === "exec" && pin.side === target.side,
      );
      if (sidePins.length <= MIN_VARIABLE_EXEC_PINS) {
        blocked = true;
        return node;
      }
      const remaining = sidePins
        .filter((pin) => pin.id !== pinId)
        .sort((a, b) => a.ordinal - b.ordinal);
      const ordinals = new Map(remaining.map((pin, ordinal) => [pin.id, ordinal]));
      const pins = canvas.pins
        .filter((pin) => pin.id !== pinId)
        .map((pin) =>
          ordinals.has(pin.id) ? { ...pin, ordinal: ordinals.get(pin.id)! } : pin,
        );
      changed = true;
      return {
        ...node,
        data: { ...node.data, canvas: syncNodeLayout({ ...canvas, pins }) },
      };
    });
    if (blocked) {
      showToast(`At least ${MIN_VARIABLE_EXEC_PINS} exec pins are required`);
    }
    if (changed) commitGraph();
  }

  function syncVariableNodeCanvas(canvas: CanvasNode, variableName: string): CanvasNode {
    if (canvas.title !== "var" && canvas.title !== "var_set") return canvas;
    const trimmedName = variableName.trim();
    const variable = graphVariables.find((item) => item.name === trimmedName);
    const type = variable?.type ?? (canvas.title === "var" ? "queue" : "any");
    const pinLabel = trimmedName || "value";
    const dataOuts = canvas.pins
      .filter((pin) => pin.kind === "data" && pin.side === "output")
      .sort((a, b) => a.ordinal - b.ordinal);
    const dataIns = canvas.pins
      .filter((pin) => pin.kind === "data" && pin.side === "input")
      .sort((a, b) => a.ordinal - b.ordinal);
    const outputPin =
      dataOuts[0] ??
      ({
        id: newId("pin"),
        kind: "data",
        side: "output",
        label: pinLabel,
        type,
        isError: false,
        ordinal: 0,
      } satisfies CanvasPin);
    const inputPin =
      canvas.title === "var_set"
        ? dataIns[0] ??
          ({
            id: newId("pin"),
            kind: "data",
            side: "input",
            label: pinLabel,
            type,
            isError: false,
            ordinal: 0,
          } satisfies CanvasPin)
        : null;
    const pins = canvas.pins.map((pin) => {
      if (pin.kind !== "data") return pin;
      if (pin.side === "output" && pin.id === outputPin.id) {
        return { ...pin, label: pinLabel, type };
      }
      if (
        inputPin &&
        pin.side === "input" &&
        pin.id === inputPin.id
      ) {
        return { ...pin, label: pinLabel, type };
      }
      return pin;
    });
    if (!dataOuts.some((pin) => pin.id === outputPin.id)) {
      pins.push(outputPin);
    }
    if (
      inputPin &&
      !dataIns.some((pin) => pin.id === inputPin.id)
    ) {
      pins.push(inputPin);
    }
    return syncNodeLayout({ ...canvas, variableName: trimmedName, pins });
  }

  function updateNodeConfigFields(
    nodeId: string,
    patch: Partial<Pick<CanvasNode, "exposeReference" | "callableFrozen" | "variableName" | "eventName" | "eventMode">>,
  ): void {
    let changed = false;
    flowNodes = flowNodes.map((node) => {
      if (node.id !== nodeId) return node;
      const canvas = node.data.canvas;
      if (
        canvas.title === "emit" ||
        canvas.title === "listen"
      ) {
        const eventName = patch.eventName ?? canvas.eventName ?? "";
        const eventMode = patch.eventMode ?? canvas.eventMode ?? (canvas.title === "emit" ? "sequence" : undefined);
        if (canvas.eventName === eventName && canvas.eventMode === eventMode) return node;
        changed = true;
        return { ...node, data: { ...node.data, canvas: { ...canvas, eventName, eventMode } } };
      }
      if (canvas.title === "var" || canvas.title === "var_set") {
        const variableName = patch.variableName ?? canvas.variableName ?? "";
        if (canvas.variableName === variableName) return node;
        changed = true;
        return {
          ...node,
          data: {
            ...node.data,
            canvas: syncVariableNodeCanvas(canvas, variableName),
          },
        };
      }
      if (!canvas.definition || canvas.definition.kind === "builtin") return node;
      const exposeReference = patch.exposeReference ?? canvas.exposeReference ?? false;
      const callableFrozen = patch.callableFrozen ?? canvas.callableFrozen ?? true;
      if (canvas.exposeReference === exposeReference && canvas.callableFrozen === callableFrozen) return node;
      let pins = [...canvas.pins];
      const hasRef = pins.some((pin) => pin.kind === "data" && pin.side === "output" && pin.label === "callable_ref");
      if (exposeReference && !hasRef) {
        pins.push({
          id: newId("pin"),
          kind: "data",
          side: "output",
          label: "callable_ref",
          type: "callable",
          isError: false,
          ordinal: Math.max(-1, ...pins.filter((p) => p.kind === "data" && p.side === "output").map((p) => p.ordinal)) + 1,
        });
      } else if (!exposeReference && hasRef) {
        const refPin = pins.find((p) => p.kind === "data" && p.side === "output" && p.label === "callable_ref");
        if (refPin) {
          flowEdges = flowEdges.filter((edge) => edge.data?.wire.sourcePinId !== refPin.id && edge.data?.wire.targetPinId !== refPin.id);
        }
        pins = pins.filter((p) => !(p.kind === "data" && p.side === "output" && p.label === "callable_ref"));
      }
      changed = true;
      return {
        ...node,
        data: {
          ...node.data,
          canvas: syncNodeLayout({ ...canvas, exposeReference, callableFrozen, pins }),
        },
      };
    });
    if (changed) commitGraph({ coalesceKey: `node-config:${nodeId}` });
  }

  function addDataOutputPin(nodeId: string): void {
    let changed = false;
    flowNodes = flowNodes.map((node) => {
      if (node.id !== nodeId || node.data.canvas.title !== "break_tuple") return node;
      const canvas = node.data.canvas;
      const outputs = canvas.pins.filter((pin) => pin.kind === "data" && pin.side === "output");
      const pin: CanvasPin = {
        id: newId("pin"),
        kind: "data",
        side: "output",
        label: nextBreakTupleLabel(outputs),
        type: "any",
        isError: false,
        ordinal: Math.max(-1, ...outputs.map((p) => p.ordinal)) + 1,
      };
      changed = true;
      return { ...node, data: { ...node.data, canvas: syncNodeLayout({ ...canvas, pins: [...canvas.pins, pin] }) } };
    });
    if (changed) commitGraph();
  }

  function updateDataOutputPinLabel(nodeId: string, pinId: string, label: string): void {
    let changed = false;
    flowNodes = flowNodes.map((node) => {
      if (node.id !== nodeId || node.data.canvas.title !== "break_tuple") return node;
      const canvas = node.data.canvas;
      const pins = canvas.pins.map((pin) => {
        if (pin.id !== pinId) return pin;
        changed = true;
        return { ...pin, label };
      });
      return changed
        ? { ...node, data: { ...node.data, canvas: syncNodeLayout({ ...canvas, pins }) } }
        : node;
    });
    if (changed) commitGraph();
  }

  function removeDataOutputPin(nodeId: string, pinId: string): void {
    const target = flowNodes.find((node) => node.id === nodeId);
    if (!target || target.data.canvas.title !== "break_tuple") return;
    const outputs = target.data.canvas.pins.filter(
      (pin) => pin.kind === "data" && pin.side === "output",
    );
    if (outputs.length <= 1) return;
    flowEdges = flowEdges.filter(
      (edge) =>
        edge.data?.wire.sourcePinId !== pinId &&
        edge.data?.wire.targetPinId !== pinId,
    );
    let changed = false;
    flowNodes = flowNodes.map((node) => {
      if (node.id !== nodeId || node.data.canvas.title !== "break_tuple") return node;
      const canvas = node.data.canvas;
      const pins = removeBreakTupleOutputPin(canvas.pins, pinId);
      if (pins === canvas.pins) return node;
      changed = true;
      return { ...node, data: { ...node.data, canvas: syncNodeLayout({ ...canvas, pins }) } };
    });
    if (changed) commitGraph();
  }

  async function persistGraphVariables(next: GraphVariableDef[]): Promise<void> {
    if (next.length === 0) {
      if (graphVarsLoaded || graphVarsIssues.length > 0) {
        try {
          await deleteTextFile(project.root, graphVarsPath);
        } catch (error) {
          const message = error instanceof Error ? error.message : String(error);
          if (!message.includes("file not found")) throw error;
        }
      }
      graphVarsLoaded = false;
    } else {
      await writeTextFile(project.root, graphVarsPath, serializeGraphVars(next));
      graphVarsLoaded = true;
    }
    graphVariables = next;
    graphVarsIssues = [];
    void onProjectChanged?.();
  }

  async function createGraphVariable(input: NewGraphVariableInput): Promise<void> {
    const trimmed = input.name.trim();
    const nameError = validateGraphVariableName(graphVariables, trimmed);
    if (nameError) throw new Error(nameError);
    const variable = buildGraphVariable({ ...input, name: trimmed }, newId("var"));
    const next: GraphVariableDef[] = [...graphVariables, variable];
    await persistGraphVariables(next);
    if (
      selectedNodeId &&
      (selectedCanvas?.title === "var" || selectedCanvas?.title === "var_set") &&
      !(selectedCanvas.variableName ?? "").trim()
    ) {
      updateNodeConfigFields(selectedNodeId, { variableName: trimmed });
    }
    const category = variable.language ?? "language agnostic";
    showToast(`Created ${category} variable '${trimmed}'`);
  }

  async function renameGraphVariable(id: string, name: string): Promise<void> {
    const variable = graphVariables.find((item) => item.id === id);
    if (!variable) throw new Error("Graph variable no longer exists.");
    const next = renameVariableInList(graphVariables, id, name);
    await persistGraphVariables(next);
    let changed = false;
    flowNodes = flowNodes.map((node) => {
      const canvas = node.data.canvas;
      if (
        (canvas.title !== "var" && canvas.title !== "var_set") ||
        canvas.variableName !== variable.name
      ) {
        return node;
      }
      changed = true;
      return {
        ...node,
        data: {
          ...node.data,
          canvas: syncVariableNodeCanvas(canvas, name.trim()),
        },
      };
    });
    if (changed) commitGraph();
    showToast(`Renamed '${variable.name}' to '${name.trim()}'`);
  }

  async function updateGraphVariable(
    id: string,
    patch: GraphVariablePatch,
  ): Promise<void> {
    const variable = graphVariables.find((item) => item.id === id);
    const next = updateVariableInList(graphVariables, id, patch);
    await persistGraphVariables(next);
    if (variable) {
      let changed = false;
      flowNodes = flowNodes.map((node) => {
        const canvas = node.data.canvas;
        if (
          (canvas.title !== "var" && canvas.title !== "var_set") ||
          canvas.variableName !== variable.name
        ) {
          return node;
        }
        const updated = syncVariableNodeCanvas(canvas, variable.name);
        if (JSON.stringify(updated.pins) === JSON.stringify(canvas.pins)) return node;
        changed = true;
        return { ...node, data: { ...node.data, canvas: updated } };
      });
      if (changed) commitGraph();
    }
    showToast("Updated graph variable");
  }

  async function deleteGraphVariable(id: string): Promise<void> {
    const variable = graphVariables.find((item) => item.id === id);
    if (!variable) throw new Error("Graph variable no longer exists.");
    const refs = variableReferenceCounts[variable.name] ?? 0;
    if (refs > 0) {
      throw new Error(
        `Cannot delete '${variable.name}': still referenced by ${refs} variable node${refs === 1 ? "" : "s"}. Reassign or remove those nodes first.`,
      );
    }
    const next = removeGraphVariable(graphVariables, id);
    await persistGraphVariables(next);
    showToast(`Deleted variable '${variable.name}'`);
  }

  function updateStartNode(
    updater: (canvas: CanvasNode) => CanvasNode,
    options: { coalesceKey?: string | null } = {},
  ): void {
    let changed = false;
    flowNodes = flowNodes.map((node) => {
      if (node.data.canvas.title !== "start") return node;
      changed = true;
      return {
        ...node,
        data: { ...node.data, canvas: syncNodeLayout(updater(node.data.canvas)) },
      };
    });
    if (changed) commitGraph(options);
  }

  function addStartInput(): void {
    updateStartNode((canvas) => {
      const dataOutputs = canvas.pins.filter(
        (pin) => pin.kind === "data" && pin.side === "output",
      );
      const names = new Set(dataOutputs.map((pin) => (pin.label ?? "").trim()));
      let suffix = 1;
      while (names.has(`input${suffix}`)) suffix += 1;
      const nextOrdinal =
        Math.max(-1, ...dataOutputs.map((pin) => pin.ordinal)) + 1;
      const pin: CanvasPin = {
        id: newId("pin"),
        kind: "data",
        side: "output",
        label: `input${suffix}`,
        type: "string",
        isError: false,
        ordinal: nextOrdinal,
      };
      return { ...canvas, pins: [...canvas.pins, pin] };
    });
  }

  function updateStartInput(pinId: string, field: "name" | "type", value: string): void {
    updateStartNode(
      (canvas) => ({
        ...canvas,
        pins: canvas.pins.map((pin) => {
          if (pin.id !== pinId || pin.kind !== "data" || pin.side !== "output") return pin;
          return field === "name" ? { ...pin, label: value } : { ...pin, type: value };
        }),
      }),
      { coalesceKey: `start-pin:${pinId}:${field}` },
    );
  }

  function removeStartInput(pinId: string): void {
    flowEdges = flowEdges.filter(
      (edge) =>
        edge.data?.wire.sourcePinId !== pinId && edge.data?.wire.targetPinId !== pinId,
    );
    updateStartNode((canvas) => ({
      ...canvas,
      pins: canvas.pins.filter((pin) => pin.id !== pinId),
    }));
  }

  function updateReturnNode(
    updater: (canvas: CanvasNode) => CanvasNode,
    options: { coalesceKey?: string | null } = {},
  ): void {
    const nodeId = selectedNodeId;
    if (!nodeId) return;
    let changed = false;
    flowNodes = flowNodes.map((node) => {
      if (node.id !== nodeId || node.data.canvas.title !== "return") return node;
      changed = true;
      return {
        ...node,
        data: { ...node.data, canvas: syncNodeLayout(updater(node.data.canvas)) },
      };
    });
    if (changed) commitGraph(options);
  }

  function addReturnOutput(): void {
    updateReturnNode((canvas) => {
      const dataInputs = canvas.pins.filter(
        (pin) => pin.kind === "data" && pin.side === "input",
      );
      const names = new Set(dataInputs.map((pin) => (pin.label ?? "").trim()));
      let suffix = 1;
      while (names.has(`output${suffix}`)) suffix += 1;
      const nextOrdinal = Math.max(-1, ...dataInputs.map((pin) => pin.ordinal)) + 1;
      const pin: CanvasPin = {
        id: newId("pin"),
        kind: "data",
        side: "input",
        label: `output${suffix}`,
        type: "string",
        isError: false,
        ordinal: nextOrdinal,
      };
      return { ...canvas, pins: [...canvas.pins, pin] };
    });
  }

  function updateReturnOutput(pinId: string, field: "name" | "type", value: string): void {
    updateReturnNode(
      (canvas) => ({
        ...canvas,
        pins: canvas.pins.map((pin) => {
          if (pin.id !== pinId || pin.kind !== "data" || pin.side !== "input") return pin;
          return field === "name" ? { ...pin, label: value } : { ...pin, type: value };
        }),
      }),
      { coalesceKey: `return-pin:${pinId}:${field}` },
    );
  }

  function removeReturnOutput(pinId: string): void {
    flowEdges = flowEdges.filter(
      (edge) =>
        edge.data?.wire.sourcePinId !== pinId && edge.data?.wire.targetPinId !== pinId,
    );
    updateReturnNode((canvas) => ({
      ...canvas,
      pins: canvas.pins.filter((pin) => pin.id !== pinId),
    }));
  }

  function toFlowEdge(wire: CanvasWire): SaberFlowEdge {
    return {
      id: wire.id,
      type: "saber",
      source: wire.sourceNodeId,
      target: wire.targetNodeId,
      sourceHandle: wire.sourcePinId,
      targetHandle: wire.targetPinId,
      data: {
        wire,
        onAddWaypoint: (clientX, clientY) =>
          addWireWaypoint(wire.id, clientX, clientY),
        onMoveWaypoint: (index, clientX, clientY) =>
          moveWireWaypoint(wire.id, index, clientX, clientY),
        onRemoveWaypoint: (index) => removeWireWaypoint(wire.id, index),
        onWaypointDragEnd: () => {
          commitGraph();
        },
      },
      markerEnd: MarkerType.ArrowClosed,
    };
  }

  function screenPointToFlow(clientX: number, clientY: number): { x: number; y: number } {
    const point = flow.screenToFlowPosition({ x: clientX, y: clientY });
    return { x: Math.round(point.x * 100) / 100, y: Math.round(point.y * 100) / 100 };
  }

  function addWireWaypoint(wireId: string, clientX: number, clientY: number): void {
    const point = screenPointToFlow(clientX, clientY);
    let changed = false;
    flowEdges = flowEdges.map((edge) => {
      if (edge.id !== wireId || !edge.data) return edge;
      changed = true;
      const wire = edge.data.wire;
      return {
        ...edge,
        data: {
          ...edge.data,
          wire: { ...wire, waypoints: [...wire.waypoints, point] },
        },
      };
    });
    if (changed) commitGraph();
  }

  function moveWireWaypoint(
    wireId: string,
    index: number,
    clientX: number,
    clientY: number,
  ): void {
    const point = screenPointToFlow(clientX, clientY);
    let changed = false;
    flowEdges = flowEdges.map((edge) => {
      if (edge.id !== wireId || !edge.data) return edge;
      const wire = edge.data.wire;
      if (index < 0 || index >= wire.waypoints.length) return edge;
      changed = true;
      const waypoints = wire.waypoints.map((waypoint, waypointIndex) =>
        waypointIndex === index ? point : waypoint,
      );
      return {
        ...edge,
        data: { ...edge.data, wire: { ...wire, waypoints } },
      };
    });
  }

  function removeWireWaypoint(wireId: string, index: number): void {
    let changed = false;
    flowEdges = flowEdges.map((edge) => {
      if (edge.id !== wireId || !edge.data) return edge;
      const wire = edge.data.wire;
      if (index < 0 || index >= wire.waypoints.length) return edge;
      changed = true;
      const waypoints = wire.waypoints.filter(
        (_, waypointIndex) => waypointIndex !== index,
      );
      return {
        ...edge,
        data: { ...edge.data, wire: { ...wire, waypoints } },
      };
    });
    if (changed) commitGraph();
  }

  function setSelectedWiresElbowed(elbowed: boolean): void {
    let changed = false;
    flowEdges = flowEdges.map((edge) => {
      if (!edge.selected || !edge.data) return edge;
      if (edge.data.wire.elbowed === elbowed) return edge;
      changed = true;
      return {
        ...edge,
        data: { ...edge.data, wire: { ...edge.data.wire, elbowed } },
      };
    });
    if (changed) commitGraph();
  }

  async function loadGraph(): Promise<void> {
    loading = true;
    loadError = null;
    selectedNodeId = null;
    selectedNodeIds = [];
    selectionAnchorId = null;
    highlightedNodeId = null;
    recentNodeIds = [];
    try {
      const text = await readTextFile(project.root, graphPath);
      let varsText: string | null = null;
      try {
        varsText = await readTextFile(project.root, graphVarsPath);
      } catch {
        varsText = null;
      }
      const parsedVars = parseGraphVarsDetailed(varsText);
      graphVariables = parsedVars.variables;
      graphVarsLoaded = parsedVars.loaded;
      graphVarsIssues = parsedVars.issues;
      variablesDialogOpen = false;
      let signalsText: string | null = null;
      try {
        signalsText = await readTextFile(project.root, graphSignalsPath);
      } catch {
        signalsText = null;
      }
      const parsedSignals = parseGraphSignalsDetailed(signalsText);
      graphSignals = parsedSignals.signals;
      graphSignalsLoaded = parsedSignals.loaded;
      graphSignalsIssues = parsedSignals.issues;
      const raw = JSON.parse(text) as unknown;
      const imported = importExcalidrawGraph(raw, project, graphSignals, graphVariables);
      baseDiagnostics = imported.diagnostics;
      comments = (imported.graph.comments ?? []).map((comment) => ({ ...comment }));
      selectedCommentId = null;
      editingCommentId = null;
      flowNodes = imported.graph.nodes.map(toFlowNode);
      flowEdges = imported.graph.wires.map(toFlowEdge);
      history.reset(cloneGraph(imported.graph), { saved: true });
      syncHistoryFlags();
      await tick();
      requestAnimationFrame(() => {
        void flow.fitView({ padding: 0.2, duration: 0 });
      });
    } catch (error) {
      loadError = error instanceof Error ? error.message : String(error);
      flowNodes = [];
      flowEdges = [];
      comments = [];
      graphVariables = [];
      graphVarsLoaded = false;
      graphVarsIssues = [];
      graphSignals = [];
      graphSignalsLoaded = false;
      graphSignalsIssues = [];
      selectedCommentId = null;
      editingCommentId = null;
      baseDiagnostics = [];
      history.reset({ nodes: [], wires: [], comments: [] }, { saved: true });
      syncHistoryFlags();
    } finally {
      loading = false;
    }
  }

  function showToast(message: string): void {
    toast = message;
    if (toastTimer) clearTimeout(toastTimer);
    toastTimer = setTimeout(() => {
      toast = null;
      toastTimer = null;
    }, 3200);
  }

  async function saveGraph(options: { quiet?: boolean } = {}): Promise<boolean> {
    if (saving) return false;
    saving = true;
    try {
      const document = serializeCanvasGraph(canvasGraph);
      await writeTextFile(project.root, graphPath, JSON.stringify(document, null, 2) + "\n");
      baseDiagnostics = importExcalidrawGraph(document, project, graphSignals, graphVariables).diagnostics;
      history.markSaved();
      syncHistoryFlags();
      if (!options.quiet) showToast("Saved");
      return true;
    } catch (error) {
      showToast(`Save failed: ${error instanceof Error ? error.message : String(error)}`);
      return false;
    } finally {
      saving = false;
    }
  }

  async function openUseAsGraphNodeDialog(): Promise<void> {
    if (saving || running) return;
    if (dirty) {
      const saved = await saveGraph({ quiet: true });
      if (!saved) return;
    }
    onUseAsGraphNode?.(graphPath);
  }

  function relativeCatalogPath(absolutePath: string): string {
    const root = project.root.replace(/\\/g, "/").replace(/\/+$/, "");
    const normalized = absolutePath.replace(/\\/g, "/");
    if (normalized.startsWith(`${root}/`)) return normalized.slice(root.length + 1);
    return normalized;
  }

  function suiteForReport(report: TestSuiteReport): NodeTestSuite | undefined {
    const relative = relativeCatalogPath(report.catalog);
    return (
      project.testSuites.find(
        (suite) => suite.nodeName === report.node && suite.catalogPath === relative,
      ) ??
      project.testSuites.find((suite) => suite.nodeName === report.node)
    );
  }

  function applyTestRunResult(result: TestRunResult): void {
    testRunResult = result;
    testRunError = result.message;
    testPanelOpen = true;
    const next = { ...testReports };
    for (const report of result.report?.nodes ?? []) {
      const suite = suiteForReport(report);
      if (!suite) continue;
      next[testSuiteKey(suite.catalogPath, suite.nodeName)] = report;
    }
    testReports = next;
  }

  async function runTestsForDefinition(definition: NodeDefinition): Promise<void> {
    if (!definition.catalogPath) {
      showToast(`Node '${definition.name}' is built-in and has no test suite`);
      return;
    }
    const key = testSuiteKey(definition.catalogPath, definition.name);
    if (testReports[key]) {
      const next = { ...testReports };
      delete next[key];
      testReports = next;
    }
    runningTestKeys = { ...runningTestKeys, [key]: true };
    testRunError = null;
    try {
      const result = await runNodeTests(project.root, [definition.name]);
      applyTestRunResult(result);
      const failures = result.report?.nodes.filter((node) => node.status !== "passed").length ?? 0;
      if (result.ok) showToast(`Tests passed for '${definition.name}'`);
      else if (failures > 0) showToast(`${failures} test suite(s) failed for '${definition.name}'`);
      else showToast(result.message ?? "Node tests could not run");
    } catch (error) {
      testRunResult = null;
      testRunError = error instanceof Error ? error.message : String(error);
      testPanelOpen = true;
      showToast(`Test run failed: ${testRunError}`);
    } finally {
      const next = { ...runningTestKeys };
      delete next[key];
      runningTestKeys = next;
      await onProjectChanged?.();
    }
  }

  async function runAllNodeTests(): Promise<void> {
    if (testsRunning) return;
    testsRunning = true;
    testRunError = null;
    testPanelOpen = true;
    testReports = {};
    const allKeys: Record<string, boolean> = {};
    for (const suite of project.testSuites) {
      if (suite.cases.length > 0) {
        allKeys[testSuiteKey(suite.catalogPath, suite.nodeName)] = true;
      }
    }
    runningTestKeys = allKeys;
    try {
      const result = await runNodeTests(project.root, []);
      applyTestRunResult(result);
      const failed = result.report?.nodes.filter((node) => node.status !== "passed").length ?? 0;
      const passed = result.report?.nodes.filter((node) => node.status === "passed").length ?? 0;
      if (result.ok) showToast(`All node tests passed (${passed} suite${passed === 1 ? "" : "s"})`);
      else if (failed > 0) showToast(`${failed} test suite${failed === 1 ? "" : "s"} failed`);
      else showToast(result.message ?? "Node tests reported errors");
    } catch (error) {
      testRunResult = null;
      testRunError = error instanceof Error ? error.message : String(error);
      showToast(`Test run failed: ${testRunError}`);
    } finally {
      runningTestKeys = {};
      testsRunning = false;
      await onProjectChanged?.();
    }
  }

  async function saveTestsForDefinition(
    definition: NodeDefinition,
    cases: TestCase[],
  ): Promise<void> {
    if (!definition.catalogPath) {
      throw new Error(`Node '${definition.name}' is built-in and has no test suite.`);
    }
    await saveNodeTests(project, definition, cases);
    const key = testSuiteKey(definition.catalogPath, definition.name);
    if (testReports[key]) {
      const next = { ...testReports };
      delete next[key];
      testReports = next;
    }
    await onProjectChanged?.();
    showToast(`Saved tests for '${definition.name}'`);
  }

  function clearLiveTimers(): void {
    for (const timer of liveEdgeTimers.values()) clearTimeout(timer);
    liveEdgeTimers.clear();
  }

  function resetLiveTrace(): void {
    clearLiveTimers();
    liveTrace = createLiveTraceState();
    liveEvents = [];
    liveRunId = null;
  }

  function scheduleWireExpiry(wireId: string): void {
    const existing = liveEdgeTimers.get(wireId);
    if (existing) clearTimeout(existing);
    const timer = setTimeout(() => {
      liveEdgeTimers.delete(wireId);
      liveTrace = expireActiveWire(liveTrace, wireId);
    }, 450);
    liveEdgeTimers.set(wireId, timer);
  }

  function handleLiveTraceEvent(event: RunTraceEvent): void {
    if (!liveRunId) return;
    liveTrace = applyLiveTraceEvent(liveTrace, event);
    liveEvents = [...liveEvents, event].slice(-MAX_LIVE_EVENTS);
    if (event.kind === "edge_fired" || event.kind === "data_delivered") {
      const wireId = event.details?.wireId;
      if (typeof wireId === "string" && wireId) scheduleWireExpiry(wireId);
    }
  }

  async function runCurrentGraph(): Promise<void> {
    if (running || checking || saving) return;
    if (onPrepareRun && !(await onPrepareRun(graphPath))) return;
    if (dirty) {
      const saved = await saveGraph({ quiet: true });
      if (!saved) return;
    }
    running = true;
    outputKind = "run";
    runError = null;
    runResult = null;
    outputOpen = true;
    resetLiveTrace();
    const runId = `run-${Date.now()}-${Math.random().toString(36).slice(2)}`;
    liveRunId = runId;
    let unlisten: (() => void) | null = null;
    try {
      try {
        unlisten = await listenGraphTrace(runId, handleLiveTraceEvent);
      } catch {
        unlisten = null;
      }
      const result = await executeGraph(project.root, graphPath, runId);
      runResult = result;
      await onProjectChanged?.();
      if (result.ok) {
        showToast(`Run finished (exit ${result.exitCode ?? 0})`);
      } else if (result.timedOut) {
        showToast("Run timed out and was stopped");
      } else {
        showToast(`Run failed (exit ${result.exitCode ?? "?"})`);
      }
    } catch (error) {
      runError = error instanceof Error ? error.message : String(error);
      showToast(`Run failed: ${runError}`);
    } finally {
      liveRunId = null;
      unlisten?.();
      clearLiveTimers();
      liveTrace = createLiveTraceState();
      liveEvents = [];
      running = false;
    }
  }

  async function checkCurrentGraph(): Promise<void> {
    if (running || checking || saving) return;
    if (onPrepareRun && !(await onPrepareRun(graphPath))) return;
    if (dirty) {
      const saved = await saveGraph({ quiet: true });
      if (!saved) return;
    }
    checking = true;
    outputKind = "check";
    checkError = null;
    checkResult = null;
    outputOpen = true;
    try {
      const result = await checkGraph(project.root, graphPath);
      checkResult = result;
      if (result.ok) {
        const compiled = result.report?.compiled ?? 0;
        showToast(
          `Check passed (${compiled} node${compiled === 1 ? "" : "s"} compiled)`,
        );
      } else if (result.timedOut) {
        showToast("Graph check timed out and was stopped");
      } else {
        const failed = result.report?.failed ?? 0;
        showToast(
          failed > 0
            ? `Check failed (${failed} node${failed === 1 ? "" : "s"} failed)`
            : "Check failed",
        );
      }
    } catch (error) {
      checkError = error instanceof Error ? error.message : String(error);
      showToast(`Check failed: ${checkError}`);
    } finally {
      checking = false;
    }
  }

  function setSelection(
    nodeIds: string[],
    activeId: string | null = null,
    anchorId?: string | null,
  ): void {
    const validIds = new Set(flowNodes.map((node) => node.id));
    const unique: string[] = [];
    for (const id of nodeIds) {
      if (validIds.has(id) && !unique.includes(id)) unique.push(id);
    }
    selectedNodeIds = unique;
    selectedNodeId =
      activeId && unique.includes(activeId)
        ? activeId
        : unique[unique.length - 1] ?? null;
    if (anchorId !== undefined) selectionAnchorId = anchorId;
    const selectedSet = new Set(unique);
    let nodesChanged = false;
    const nextNodes = flowNodes.map((node) => {
      const selected = selectedSet.has(node.id);
      if (node.selected === selected) return node;
      nodesChanged = true;
      return { ...node, selected };
    });
    if (nodesChanged) flowNodes = nextNodes;
    if (unique.length > 0) {
      selectedCommentId = null;
      let edgesChanged = false;
      const nextEdges = flowEdges.map((edge) => {
        if (!edge.selected) return edge;
        edgesChanged = true;
        return { ...edge, selected: false };
      });
      if (edgesChanged) flowEdges = nextEdges;
    }
  }

  function selectNode(nodeId: string): void {
    setSelection([nodeId], nodeId, nodeId);
  }

  function clearSelection(): void {
    selectedNodeIds = [];
    selectedNodeId = null;
    selectedCommentId = null;
    selectionAnchorId = null;
    highlightedNodeId = null;
    let nodesChanged = false;
    const nextNodes = flowNodes.map((node) => {
      if (!node.selected) return node;
      nodesChanged = true;
      return { ...node, selected: false };
    });
    if (nodesChanged) flowNodes = nextNodes;
    let edgesChanged = false;
    const nextEdges = flowEdges.map((edge) => {
      if (!edge.selected) return edge;
      edgesChanged = true;
      return { ...edge, selected: false };
    });
    if (edgesChanged) flowEdges = nextEdges;
  }

  function selectWire(wireId: string): void {
    selectedNodeIds = [];
    selectedNodeId = null;
    selectedCommentId = null;
    selectionAnchorId = null;
    highlightedNodeId = null;
    let nodesChanged = false;
    const nextNodes = flowNodes.map((node) => {
      if (!node.selected) return node;
      nodesChanged = true;
      return { ...node, selected: false };
    });
    if (nodesChanged) flowNodes = nextNodes;
    flowEdges = flowEdges.map((edge) => ({
      ...edge,
      selected: edge.id === wireId,
    }));
  }

  function selectAllNodes(): void {
    const ids = defaultNodeOrder(canvasGraph);
    if (ids.length === 0) return;
    setSelection(ids, ids[0], ids[0]);
  }

  function toggleSelectNode(nodeId: string): void {
    if (selectedNodeIds.includes(nodeId)) {
      const next = selectedNodeIds.filter((id) => id !== nodeId);
      const active =
        selectedNodeId === nodeId
          ? next[next.length - 1] ?? null
          : selectedNodeId;
      setSelection(next, active, nodeId);
    } else {
      setSelection([...selectedNodeIds, nodeId], nodeId, nodeId);
    }
  }

  function rangeSelectNodeTo(targetId: string): void {
    const order = defaultNodeOrder(canvasGraph);
    if (!order.includes(targetId)) return;
    const anchor =
      selectionAnchorId && order.includes(selectionAnchorId)
        ? selectionAnchorId
        : targetId;
    const anchorIndex = order.indexOf(anchor);
    const targetIndex = order.indexOf(targetId);
    const start = Math.min(anchorIndex, targetIndex);
    const end = Math.max(anchorIndex, targetIndex);
    setSelection(order.slice(start, end + 1), targetId, anchor);
  }

  function handleNodeClick(
    node: SaberFlowNode,
    event: MouseEvent | TouchEvent,
  ): void {
    const mouse = event as MouseEvent;
    if (mouse.shiftKey) {
      rangeSelectNodeTo(node.id);
      return;
    }
    selectionAnchorId = node.id;
    if (selectedNodeIds.includes(node.id)) {
      selectedNodeId = node.id;
    }
  }

  function openGraphInPlace(node: CanvasNode): void {
    const definition = node.definition;
    if (!definition || definition.kind !== "graph" || !definition.graph) {
      showToast(`Node '${node.title}' has no inner graph to edit`);
      return;
    }
    onEditGraphInPlace?.(definition.graph, node.id, node.title);
  }

  function handleNodeContextMenu(node: SaberFlowNode, event: MouseEvent): void {
    event.preventDefault();
    if (!selectedNodeIds.includes(node.id)) selectNode(node.id);
    nodeContextMenu = {
      x: Math.min(event.clientX, window.innerWidth - 220),
      y: Math.min(event.clientY, window.innerHeight - 120),
      nodeId: node.id,
    };
  }

  function handleSelectionChange(params: {
    nodes: SaberFlowNode[];
    edges: SaberFlowEdge[];
  }): void {
    const flowSelectedIds = params.nodes.map((node) => node.id);
    if (flowSelectedIds.length === 0) {
      selectedNodeIds = [];
      selectedNodeId = null;
      return;
    }
    selectedCommentId = null;
    const flowSelected = new Set(flowSelectedIds);
    const kept = selectedNodeIds.filter((id) => flowSelected.has(id));
    const added = canvasGraph.nodes
      .filter((node) => flowSelected.has(node.id) && !kept.includes(node.id))
      .map((node) => node.id);
    const ordered = [...kept, ...added];
    const sameOrder =
      ordered.length === selectedNodeIds.length &&
      ordered.every((id, index) => id === selectedNodeIds[index]);
    if (sameOrder) {
      if (!selectedNodeId || !ordered.includes(selectedNodeId)) {
        selectedNodeId = ordered[ordered.length - 1] ?? null;
      }
      return;
    }
    const active = added.length > 0
      ? added[added.length - 1]
      : selectedNodeId && ordered.includes(selectedNodeId)
        ? selectedNodeId
        : ordered[ordered.length - 1] ?? null;
    setSelection(ordered, active);
  }

  function centerNode(nodeId: string, duration = 160): void {
    const node = canvasGraph.nodes.find((candidate) => candidate.id === nodeId);
    if (!node) return;
    const center = nodeCenter(node);
    void flow.setCenter(center.x, center.y, {
      zoom: flow.getZoom(),
      duration,
    });
  }

  function focusRunRecord(record: RunExecutionRecord): void {
    if (!flowNodes.some((node) => node.id === record.nodeId)) {
      showToast(`Node '${record.nodeName}' ran inside a nested graph`);
      return;
    }
    selectNode(record.nodeId);
    centerNode(record.nodeId);
  }

  function selectBoundarySelected(which: "first" | "last"): void {
    const order =
      selectedNodeIds.length > 0
        ? selectedNodeIds
        : defaultNodeOrder(canvasGraph);
    if (order.length === 0) return;
    const nodeId = which === "first" ? order[0] : order[order.length - 1];
    selectNode(nodeId);
    centerNode(nodeId);
  }

  function moveSelectedNodes(dx: number, dy: number): void {
    const ids =
      selectedNodeIds.length > 0
        ? selectedNodeIds
        : selectedNodeId
          ? [selectedNodeId]
          : [];
    if (ids.length === 0) return;
    const moving = new Set(ids);
    let changed = false;
    flowNodes = flowNodes.map((node) => {
      if (!moving.has(node.id)) return node;
      changed = true;
      return {
        ...node,
        position: { x: node.position.x + dx, y: node.position.y + dy },
      };
    });
    if (changed) commitGraph({ coalesceKey: "keyboard-move" });
  }

  function wireSelectedNodes(): void {
    const ids = selectedNodeIds.filter((id) =>
      canvasGraph.nodes.some((node) => node.id === id),
    );
    if (ids.length < 2) {
      showToast("Select at least two nodes to wire in order");
      return;
    }
    let graph = canvasGraph;
    const newEdges: SaberFlowEdge[] = [];
    let skippedPairs = 0;
    let skippedAmbiguous = 0;
    for (let index = 0; index < ids.length - 1; index += 1) {
      const sourceId = ids[index];
      const targetId = ids[index + 1];
      const result = findBestEffortWirePairs(graph, sourceId, targetId);
      if (result.skippedReason) {
        skippedPairs += 1;
        continue;
      }
      for (const pair of result.wires) {
        const check = validateConnectionPins(graph, pair.sourcePinId, pair.targetPinId);
        if (!check.ok) continue;
        const wire = buildWire(graph, newId("wire"), pair.sourcePinId, pair.targetPinId, {
          elbowed: edgeStyle === "orthogonal",
        });
        if (!wire) continue;
        graph = { ...graph, wires: [...graph.wires, wire] };
        newEdges.push(toFlowEdge(wire));
      }
      skippedAmbiguous += result.skippedAmbiguous.length;
    }
    if (newEdges.length === 0) {
      showToast(
        skippedPairs > 0 || skippedAmbiguous > 0
          ? "No unambiguous compatible pairs to wire in selection order"
          : "No compatible pairs to wire in selection order",
      );
      return;
    }
    flowEdges = [...flowEdges, ...newEdges];
    commitGraph();
    let message = `Wired ${newEdges.length} connection${newEdges.length === 1 ? "" : "s"} across ${ids.length} selected nodes in order`;
    if (skippedPairs > 0) {
      message += ` · skipped ${skippedPairs} incompatible pair${skippedPairs === 1 ? "" : "s"}`;
    }
    if (skippedAmbiguous > 0) {
      message += ` · skipped ${skippedAmbiguous} ambiguous pin pair${skippedAmbiguous === 1 ? "" : "s"}`;
    }
    showToast(message);
  }

  function clearTabHoldTimer(): void {
    if (tabHoldTimer) {
      clearTimeout(tabHoldTimer);
      tabHoldTimer = null;
    }
  }

  function performTabHold(): void {
    const orphans = orphanNodeIds(canvasGraph);
    const orphanSet = new Set(orphans);
    if (selectedNodeIds.length === 0) {
      if (orphans.length === 0) {
        showToast("No orphaned nodes");
        return;
      }
      setSelection(orphans, orphans[0], orphans[0]);
      centerNode(orphans[0]);
      showToast(
        `Selected ${orphans.length} orphaned node${orphans.length === 1 ? "" : "s"}`,
      );
      return;
    }
    const kept = selectedNodeIds.filter((id) => orphanSet.has(id));
    if (kept.length === 0) {
      clearSelection();
      showToast("No orphaned nodes in the current selection");
      return;
    }
    setSelection(kept, kept[0], kept[0]);
    centerNode(kept[0]);
  }

  function performTabTap(backwards: boolean): void {
    if (selectedNodeIds.length > 1) {
      const order = selectedNodeIds;
      let index = order.indexOf(selectedNodeId ?? "");
      if (index < 0) index = 0;
      const next =
        order[(index + (backwards ? -1 : 1) + order.length) % order.length];
      setSelection(order, next);
      centerNode(next);
      return;
    }
    const order = defaultNodeOrder(canvasGraph);
    if (order.length === 0) return;
    let index = -1;
    if (selectedNodeIds.length === 1) {
      index = order.indexOf(selectedNodeIds[0]);
    }
    const nextIndex =
      index < 0
        ? backwards
          ? order.length - 1
          : 0
        : (index + (backwards ? -1 : 1) + order.length) % order.length;
    const nodeId = order[nextIndex];
    selectNode(nodeId);
    centerNode(nodeId);
  }

  function handleTabKeyDown(event: KeyboardEvent): void {
    event.preventDefault();
    const backwards = event.shiftKey;
    if (tabDown) {
      if (event.repeat && !tabHoldTriggered) {
        clearTabHoldTimer();
        tabHoldTriggered = true;
        tabBackwards = backwards;
        performTabHold();
      }
      return;
    }
    tabDown = true;
    tabHoldTriggered = false;
    tabBackwards = backwards;
    clearTabHoldTimer();
    tabHoldTimer = setTimeout(() => {
      tabHoldTimer = null;
      tabHoldTriggered = true;
      performTabHold();
    }, 320);
  }

  function handleTabKeyUp(event: KeyboardEvent): void {
    if (!active) return;
    if (event.key !== "Tab" || !tabDown) return;
    clearTabHoldTimer();
    if (!tabHoldTriggered) {
      performTabTap(tabBackwards);
    }
    tabDown = false;
    tabHoldTriggered = false;
    tabBackwards = false;
  }

  function resetTabState(): void {
    clearTabHoldTimer();
    clearLiveTimers();
    liveRunId = null;
    tabDown = false;
    tabHoldTriggered = false;
    tabBackwards = false;
  }

  function wireCenter(wire: CanvasWire): { x: number; y: number } | null {
    const points: Array<{ x: number; y: number }> = [];
    const source = canvasGraph.nodes.find((node) => node.id === wire.sourceNodeId);
    const target = canvasGraph.nodes.find((node) => node.id === wire.targetNodeId);
    if (source) points.push(nodeCenter(source));
    if (target) points.push(nodeCenter(target));
    points.push(...wire.waypoints);
    if (points.length === 0) return null;
    const x = points.reduce((sum, point) => sum + point.x, 0) / points.length;
    const y = points.reduce((sum, point) => sum + point.y, 0) / points.length;
    return { x, y };
  }

  function focusDiagnostic(diagnostic: CanvasDiagnostic): void {
    const target = resolveDiagnosticTarget(canvasGraph, diagnostic);
    if (!target) {
      showToast("No canvas element is associated with this diagnostic");
      return;
    }
    if (target.kind === "node") {
      const node = canvasGraph.nodes.find((candidate) => candidate.id === target.nodeId);
      if (!node) return;
      selectNode(node.id);
      const center = nodeCenter(node);
      void flow.setCenter(center.x, center.y, {
        zoom: flow.getZoom(),
        duration: 160,
      });
      return;
    }
    const wire = canvasGraph.wires.find((candidate) => candidate.id === target.wireId);
    if (!wire) return;
    selectWire(wire.id);
    const center = wireCenter(wire);
    if (!center) return;
    void flow.setCenter(center.x, center.y, {
      zoom: flow.getZoom(),
      duration: 160,
    });
  }

  function focusFirstDiagnostic(severity: "error" | "warning"): void {
    const diagnostic =
      diagnostics.find(
        (candidate) =>
          candidate.severity === severity &&
          resolveDiagnosticTarget(canvasGraph, candidate) !== null,
      ) ?? diagnostics.find((candidate) => candidate.severity === severity);
    if (!diagnostic) return;
    focusDiagnostic(diagnostic);
  }

  function diagnosticRowClass(diagnostic: CanvasDiagnostic): string {
    const target = resolveDiagnosticTarget(canvasGraph, diagnostic);
    return `diagnostic-row severity-${diagnostic.severity}${target ? " location-target" : ""}`;
  }

  function diagnosticRowTitle(diagnostic: CanvasDiagnostic): string {
    if (resolveDiagnosticTarget(canvasGraph, diagnostic)) {
      return "Center the graph element that raised this diagnostic";
    }
    return diagnostic.elementId
      ? "The associated element is not shown on the canvas"
      : "This diagnostic has no associated graph element";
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
    const wire = buildWire(graph, newId("wire"), normalized.sourcePinId, normalized.targetPinId, {
      elbowed: edgeStyle === "orthogonal",
    });
    if (!wire) return;
    flowEdges = [...flowEdges, toFlowEdge(wire)];
    commitGraph();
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
      selectedNodeIds = selectedNodeIds.filter((id) => !removedNodes.has(id));
      if (selectedNodeId && removedNodes.has(selectedNodeId)) {
        selectedNodeId = selectedNodeIds[selectedNodeIds.length - 1] ?? null;
      }
      if (selectionAnchorId && removedNodes.has(selectionAnchorId)) {
        selectionAnchorId = selectedNodeId;
      }
      recentNodeIds = recentNodeIds.filter((id) => !removedNodes.has(id));
      commitGraph();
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
    centerNode(targetId, 140);
  }

  async function openSearch(mode: "insert" | "select" = "insert"): Promise<void> {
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
    const popoverWidth = 400;
    const popoverHeight = 360;
    search = {
      open: true,
      mode,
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
    highlightedNodeId = null;
    searchInput?.blur();
  }

  function insertDefinitionAt(
    definition: NodeDefinition,
    flowX: number,
    flowY: number,
    closeMenu = true,
  ): void {
    const node = createNodeAt(definition, flowX, flowY);
    flowNodes = [...flowNodes, toFlowNode(node)];
    selectNode(node.id);
    updateRecent(node.id);
    commitGraph();
    if (closeMenu) closeSearch();
  }

  function insertDefinition(definition: NodeDefinition): void {
    insertDefinitionAt(definition, search.flowX, search.flowY);
  }

  function insertVariableNode(
    variable: GraphVariableDef,
    access: "get" | "set",
    flowX: number,
    flowY: number,
    closeMenu = true,
  ): void {
    if (access === "set" && variable.kind === "queue") {
      showToast(`Cannot create a setter for queue variable '${variable.name}'`);
      return;
    }
    const definitionName = access === "get" ? "var" : "var_set";
    const definition = project.builtins.find(
      (candidate) => candidate.name === definitionName,
    );
    if (!definition) {
      showToast(`Built-in node '${definitionName}' is unavailable`);
      return;
    }
    const base = createNodeAt(definition, flowX, flowY);
    const canvas = syncVariableNodeCanvas(
      { ...base, variableName: variable.name },
      variable.name,
    );
    flowNodes = [...flowNodes, toFlowNode(canvas)];
    selectNode(canvas.id);
    updateRecent(canvas.id);
    commitGraph();
    if (closeMenu) closeSearch();
  }

  function insertVariableFromPalette(item: VariablePaletteItem): void {
    insertVariableNode(
      item.variable,
      item.access,
      search.flowX,
      search.flowY,
    );
  }

  function requestCreateNode(): void {
    const position = { x: search.flowX, y: search.flowY };
    const directory = parentDirectory(graphPath);
    closeSearch();
    if (!onCreateNodeRequested) {
      showToast("Node creation is unavailable from this canvas");
      return;
    }
    onCreateNodeRequested(directory, position, (definition) => {
      insertDefinitionAt(definition, position.x, position.y, false);
      showToast(`Created and inserted node '${definition.name}'`);
    });
  }

  function activateSelectNode(
    node: CanvasNode,
    mode: "replace" | "toggle" | "range",
  ): void {
    if (mode === "range") {
      rangeSelectNodeTo(node.id);
      return;
    }
    if (mode === "toggle") {
      toggleSelectNode(node.id);
      return;
    }
    setSelection([node.id], node.id, node.id);
    centerNode(node.id);
    closeSearch();
  }

  function handleSearchKeydown(event: KeyboardEvent): void {
    event.stopPropagation();
    if (event.key === "ArrowDown") {
      event.preventDefault();
      if (paletteLength > 0) {
        search.index = (activeIndex + 1) % paletteLength;
      }
    } else if (event.key === "ArrowUp") {
      event.preventDefault();
      if (paletteLength > 0) {
        search.index = (activeIndex - 1 + paletteLength) % paletteLength;
      }
    } else if (event.key === "Enter") {
      event.preventDefault();
      if (search.mode === "insert") {
        const item = activeInsertItem;
        if (!item) return;
        if (item.kind === "create") {
          requestCreateNode();
        } else if (item.kind === "label-comment") {
          addFreeCommentFromPalette();
        } else if (item.kind === "area-comment") {
          addAreaCommentFromPalette();
        } else if (item.kind === "variable") {
          insertVariableFromPalette(item);
        } else {
          insertDefinition(item.definition);
        }
        return;
      }
      const node = activeSelectNode;
      if (!node) return;
      if (event.shiftKey) {
        activateSelectNode(node, "range");
      } else if (event.ctrlKey || event.metaKey) {
        activateSelectNode(node, "toggle");
      } else {
        activateSelectNode(node, "replace");
      }
    } else if (event.key === "Escape") {
      event.preventDefault();
      closeSearch();
    }
  }

  function handleSearchResultMouseDown(
    event: MouseEvent,
    item:
      | { kind: "definition"; definition: NodeDefinition }
      | VariablePaletteItem
      | { kind: "label-comment" }
      | { kind: "area-comment" }
      | { kind: "create" }
      | { kind: "graph-node"; node: CanvasNode },
  ): void {
    event.preventDefault();
    if (item.kind === "definition") {
      insertDefinition(item.definition);
      return;
    }
    if (item.kind === "variable") {
      insertVariableFromPalette(item);
      return;
    }
    if (item.kind === "create") {
      requestCreateNode();
      return;
    }
    if (item.kind === "label-comment") {
      addFreeCommentFromPalette();
      return;
    }
    if (item.kind === "area-comment") {
      addAreaCommentFromPalette();
      return;
    }
    if (event.shiftKey) activateSelectNode(item.node, "range");
    else if (event.ctrlKey || event.metaKey) activateSelectNode(item.node, "toggle");
    else activateSelectNode(item.node, "replace");
  }

  function isEditableTarget(target: EventTarget | null): boolean {
    if (!(target instanceof HTMLElement)) return false;
    const tag = target.tagName;
    return tag === "INPUT" || tag === "TEXTAREA" || tag === "SELECT" || target.isContentEditable;
  }

  function handleKeydown(event: KeyboardEvent): void {
    if (!active) return;
    if (nodeContextMenu) {
      if (event.key === "Escape") {
        event.preventDefault();
        nodeContextMenu = null;
        return;
      }
    }
    if (search.open) return;
    if (isEditableTarget(event.target)) return;
    if ((event.ctrlKey || event.metaKey) && event.key.toLowerCase() === "s") {
      event.preventDefault();
      void saveGraph();
      return;
    }
    if ((event.ctrlKey || event.metaKey) && event.key === "Enter") {
      event.preventDefault();
      void runCurrentGraph();
      return;
    }
    if ((event.ctrlKey || event.metaKey) && event.key.toLowerCase() === "z") {
      event.preventDefault();
      if (event.shiftKey) redoGraph();
      else undoGraph();
      return;
    }
    if ((event.ctrlKey || event.metaKey) && event.key.toLowerCase() === "y") {
      event.preventDefault();
      redoGraph();
      return;
    }
    if (event.key === "F5") {
      event.preventDefault();
      void runCurrentGraph();
      return;
    }
    if (
      (event.ctrlKey || event.metaKey) &&
      event.key.toLowerCase() === "a" &&
      !event.shiftKey &&
      !event.altKey
    ) {
      event.preventDefault();
      selectAllNodes();
      return;
    }
    if (
      event.key === "Tab" &&
      !event.ctrlKey &&
      !event.metaKey &&
      !event.altKey
    ) {
      handleTabKeyDown(event);
      return;
    }
    if (eventMatchesBinding(event, keybindings.insertNode ?? "")) {
      event.preventDefault();
      void openSearch("insert");
      return;
    }
    if (eventMatchesBinding(event, keybindings.selectNodes ?? "")) {
      event.preventDefault();
      void openSearch("select");
      return;
    }
    if (eventMatchesBinding(event, keybindings.wireSelected ?? "")) {
      event.preventDefault();
      wireSelectedNodes();
      return;
    }
    if (eventMatchesBinding(event, keybindings.firstSelected ?? "")) {
      event.preventDefault();
      selectBoundarySelected("first");
      return;
    }
    if (eventMatchesBinding(event, keybindings.lastSelected ?? "")) {
      event.preventDefault();
      selectBoundarySelected("last");
      return;
    }
    if (eventMatchesBinding(event, keybindings.addLabelComment ?? "")) {
      event.preventDefault();
      addFreeComment();
      return;
    }
    if (eventMatchesBinding(event, keybindings.addAreaComment ?? "")) {
      event.preventDefault();
      addAreaComment();
      return;
    }
    const navigation: Array<[string, DirectionKey]> = [
      ["navigateLeft", "h"],
      ["navigateDown", "j"],
      ["navigateUp", "k"],
      ["navigateRight", "l"],
    ];
    for (const [actionId, direction] of navigation) {
      if (eventMatchesBinding(event, keybindings[actionId] ?? "")) {
        event.preventDefault();
        navigate(direction);
        return;
      }
    }
    const movement: Array<[string, number, number]> = [
      ["moveLeft", -1, 0],
      ["moveDown", 0, 1],
      ["moveUp", 0, -1],
      ["moveRight", 1, 0],
    ];
    for (const [actionId, dx, dy] of movement) {
      if (
        eventMatchesBinding(event, keybindings[actionId] ?? "", {
          allowExtraShift: true,
        })
      ) {
        event.preventDefault();
        const step = event.shiftKey ? 1 : 10;
        moveSelectedNodes(dx * step, dy * step);
        return;
      }
    }
    if (event.key === "Escape") {
      event.preventDefault();
      closeSearch();
      clearSelection();
    }
  }

  function commentEditFocus(node: HTMLTextAreaElement): void {
    queueMicrotask(() => {
      node.focus();
      node.select();
    });
  }

  function updateComment(
    id: string,
    updater: (comment: CanvasComment) => CanvasComment,
  ): void {
    comments = comments.map((comment) =>
      comment.id === id ? updater(comment) : comment,
    );
  }

  function selectComment(id: string): void {
    if (!comments.some((comment) => comment.id === id)) return;
    if (selectedCommentId !== id) {
      clearSelection();
      selectedCommentId = id;
    }
  }

  function beginEditComment(id: string): void {
    selectComment(id);
    editingCommentId = id;
  }

  function finishCommentEditing(id: string): void {
    if (editingCommentId !== id) return;
    editingCommentId = null;
    updateComment(id, (comment) => {
      const trimmed = comment.text.trim();
      const fallback = comment.kind === "area" ? "# Area" : "# Comment";
      const text = !trimmed
        ? fallback
        : trimmed.startsWith("#")
          ? trimmed
          : `# ${trimmed}`;
      return comment.text === text ? comment : { ...comment, text };
    });
    commitGraph({ coalesceKey: `comment-text:${id}` });
  }

  function updateCommentText(id: string, text: string): void {
    updateComment(id, (comment) => ({ ...comment, text }));
    commitGraph({ coalesceKey: `comment-text:${id}` });
  }

  function handleCommentEditKeydown(
    event: KeyboardEvent,
    comment: CanvasComment,
  ): void {
    event.stopPropagation();
    if (
      event.key === "Escape" ||
      ((event.ctrlKey || event.metaKey) && event.key === "Enter") ||
      (comment.kind === "area" && event.key === "Enter")
    ) {
      event.preventDefault();
      finishCommentEditing(comment.id);
    }
  }

  function deleteComment(id: string): void {
    comments = comments.filter((comment) => comment.id !== id);
    if (editingCommentId === id) editingCommentId = null;
    if (selectedCommentId === id) selectedCommentId = null;
    commitGraph();
  }

  function updateSelectedComment(patch: Partial<CanvasComment>): void {
    if (!selectedCommentId) return;
    updateComment(selectedCommentId, (comment) => ({ ...comment, ...patch }));
    commitGraph({ coalesceKey: `comment-style:${selectedCommentId}` });
  }

  function addFreeCommentAt(flowX: number, flowY: number): void {
    const comment: CanvasComment = {
      id: newId("comment"),
      kind: "label",
      text: "# Comment",
      x: Math.round(flowX),
      y: Math.round(flowY),
      width: 220,
      height: 44,
    };
    comments = [...comments, comment];
    clearSelection();
    selectedCommentId = comment.id;
    editingCommentId = comment.id;
    commitGraph();
  }

  function addFreeCommentFromPalette(): void {
    const position = { x: search.flowX, y: search.flowY };
    closeSearch();
    addFreeCommentAt(position.x, position.y);
  }

  function addAreaCommentFromPalette(): void {
    const position = { x: search.flowX, y: search.flowY };
    closeSearch();
    addAreaComment(position);
  }

  function addFreeComment(): void {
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
    const point = flow.screenToFlowPosition({ x: clientX, y: clientY });
    addFreeCommentAt(point.x, point.y);
  }

  function addAreaComment(at?: { x: number; y: number }): void {
    const selectedNodes = canvasGraph.nodes.filter((node) =>
      selectedNodeIds.includes(node.id),
    );
    let x = 0;
    let y = 0;
    let width = 320;
    let height = 180;
    if (selectedNodes.length > 0) {
      const padding = 36;
      const left = Math.min(...selectedNodes.map((node) => node.x));
      const top = Math.min(...selectedNodes.map((node) => node.y));
      const right = Math.max(...selectedNodes.map((node) => node.x + node.width));
      const bottom = Math.max(...selectedNodes.map((node) => node.y + node.height));
      x = Math.round(left - padding);
      y = Math.round(top - padding - 26);
      width = Math.round(right - left + padding * 2);
      height = Math.round(bottom - top + padding * 2 + 26);
    } else if (at) {
      x = Math.round(at.x - width / 2);
      y = Math.round(at.y - height / 2);
    } else if (wrapperEl) {
      const rect = wrapperEl.getBoundingClientRect();
      const center = flow.screenToFlowPosition({
        x: rect.left + rect.width / 2,
        y: rect.top + rect.height / 2,
      });
      x = Math.round(center.x - width / 2);
      y = Math.round(center.y - height / 2);
    }
    const comment: CanvasComment = {
      id: newId("comment"),
      kind: "area",
      text: "# Area",
      x,
      y,
      width,
      height,
    };
    comments = [...comments, comment];
    clearSelection();
    selectedCommentId = comment.id;
    editingCommentId = comment.id;
    commitGraph();
  }

  function startCommentDrag(event: PointerEvent, comment: CanvasComment): void {
    if (editingCommentId === comment.id || event.button !== 0) return;
    const target = event.target as HTMLElement | null;
    if (target?.closest(".comment-delete, .comment-resize, .comment-edit")) return;
    event.stopPropagation();
    event.preventDefault();
    selectComment(comment.id);
    const start = flow.screenToFlowPosition({ x: event.clientX, y: event.clientY });
    const stickyNodes =
      comment.kind === "area" && comment.stickToNodes === true
        ? canvasGraph.nodes
            .filter((node) => {
              const centerX = node.x + node.width / 2;
              const centerY = node.y + node.height / 2;
              return (
                centerX >= comment.x &&
                centerX <= comment.x + comment.width &&
                centerY >= comment.y &&
                centerY <= comment.y + comment.height
              );
            })
            .map((node) => ({ id: node.id, x: node.x, y: node.y }))
        : [];
    commentDrag = {
      id: comment.id,
      startFlowX: start.x,
      startFlowY: start.y,
      startX: comment.x,
      startY: comment.y,
      moved: false,
      stickyNodes,
    };
  }

  function startCommentResize(event: PointerEvent, comment: CanvasComment): void {
    if (event.button !== 0) return;
    event.stopPropagation();
    event.preventDefault();
    selectComment(comment.id);
    const start = flow.screenToFlowPosition({ x: event.clientX, y: event.clientY });
    commentResize = {
      id: comment.id,
      startFlowX: start.x,
      startFlowY: start.y,
      startWidth: comment.width,
      startHeight: comment.height,
      moved: false,
    };
  }

  function handleCommentPointerMove(event: PointerEvent): void {
    if (!active) return;
    if (!commentDrag && !commentResize) return;
    const point = flow.screenToFlowPosition({ x: event.clientX, y: event.clientY });
    if (commentDrag) {
      const drag = commentDrag;
      const deltaX = point.x - drag.startFlowX;
      const deltaY = point.y - drag.startFlowY;
      const x = Math.round(drag.startX + deltaX);
      const y = Math.round(drag.startY + deltaY);
      drag.moved = drag.moved || x !== drag.startX || y !== drag.startY;
      updateComment(drag.id, (comment) => ({ ...comment, x, y }));
      if (drag.stickyNodes.length > 0) {
        const starts = new Map(drag.stickyNodes.map((node) => [node.id, node]));
        let nodesChanged = false;
        const nextNodes = flowNodes.map((node) => {
          const start = starts.get(node.id);
          if (!start) return node;
          const nextX = Math.round(start.x + deltaX);
          const nextY = Math.round(start.y + deltaY);
          if (node.position.x === nextX && node.position.y === nextY) return node;
          nodesChanged = true;
          return { ...node, position: { x: nextX, y: nextY } };
        });
        if (nodesChanged) flowNodes = nextNodes;
      }
      return;
    }
    if (commentResize) {
      const resize = commentResize;
      const width = Math.max(140, Math.round(resize.startWidth + point.x - resize.startFlowX));
      const height = Math.max(80, Math.round(resize.startHeight + point.y - resize.startFlowY));
      resize.moved =
        resize.moved || width !== resize.startWidth || height !== resize.startHeight;
      updateComment(resize.id, (comment) => ({ ...comment, width, height }));
    }
  }

  function handleCommentPointerUp(): void {
    if (!active) return;
    if (commentDrag) {
      const moved = commentDrag.moved;
      commentDrag = null;
      if (moved) commitGraph();
    }
    if (commentResize) {
      const moved = commentResize.moved;
      commentResize = null;
      if (moved) commitGraph();
    }
  }

  function handlePointerMove(event: PointerEvent): void {
    lastPointer = { x: event.clientX, y: event.clientY };
  }
</script>

<svelte:window
  onclick={() => {
    if (nodeContextMenu) nodeContextMenu = null;
  }}
  onkeydown={handleKeydown}
  onkeyup={handleTabKeyUp}
  onblur={resetTabState}
  onpointermove={handleCommentPointerMove}
  onpointerup={handleCommentPointerUp}
  onpointercancel={handleCommentPointerUp}
/>

<div class="graph-canvas">
  <div
    class="graph-stage"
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
        <Icon name="account_tree" size={15} />
        {graphPath}{#if dirty}<span class="dirty-dot" title="Unsaved changes">●</span>{/if}
      </div>
      {#if selectedEdgeCount > 0}
        <div class="wire-style-controls" role="group" aria-label="Wire routing style">
          <button
            class={`wire-style-button ${selectedWireStyle === "curved" ? "active" : ""}`}
            onclick={() => setSelectedWiresElbowed(false)}
            title="Curved wire"
          >
            <Icon name="gesture" size={14} />
            Curved
          </button>
          <button
            class={`wire-style-button ${selectedWireStyle === "orthogonal" ? "active" : ""}`}
            onclick={() => setSelectedWiresElbowed(true)}
            title="Orthogonal (elbowed) wire"
          >
            <Icon name="turn_right" size={14} />
            Orthogonal
          </button>
        </div>
        <div class="selection-hint" title="Double-click the wire to add a routing point. Double-click a point to remove it. Delete disconnects the wire.">
          Wire selected — double-click to add a point · Delete disconnects
        </div>
      {/if}
      <div class="lint-summary">
        {#if errorCount > 0}
          <button
            type="button"
            class="lint-badge error"
            onclick={() => focusFirstDiagnostic("error")}
            title="Center the first error"
          >
            <Icon name="error" size={14} />
            {errorCount} errors
          </button>
        {/if}
        {#if warningCount > 0}
          <button
            type="button"
            class="lint-badge warning"
            onclick={() => focusFirstDiagnostic("warning")}
            title="Center the first warning"
          >
            <Icon name="warning" size={14} />
            {warningCount} warnings
          </button>
        {/if}
        {#if errorCount === 0 && warningCount === 0}
          <span class="lint-badge ok">
            <Icon name="check_circle" size={14} />
            clean
          </span>
        {/if}
      </div>
      <div class="history-controls" role="group" aria-label="Undo and redo">
        <button
          class="wire-style-button"
          onclick={undoGraph}
          disabled={!canUndo}
          title="Undo (Ctrl+Z)"
        >
          <Icon name="undo" size={14} />
          Undo
        </button>
        <button
          class="wire-style-button"
          onclick={redoGraph}
          disabled={!canRedo}
          title="Redo (Ctrl+Shift+Z / Ctrl+Y)"
        >
          <Icon name="redo" size={14} />
          Redo
        </button>
      </div>
      <button
        class={`toolbar-button ${detailsOpen ? "active" : ""}`}
        onclick={() => (detailsOpen = !detailsOpen)}
        title="Toggle node details panel"
      >
        <Icon name="info" size={14} />
        {detailsOpen ? "Hide details" : "Details"}
      </button>
      <button
        class="toolbar-button"
        onclick={() => (variablesDialogOpen = true)}
        title="Manage graph variables (.vars)"
      >
        <Icon name="data_object" size={14} />
        Variables{graphVariables.length > 0 ? ` (${graphVariables.length})` : ""}
      </button>
      <button
        class="toolbar-button"
        onclick={() => void openUseAsGraphNodeDialog()}
        disabled={saving}
        title="Register this graph as a reusable graph node"
      >
        <Icon name="extension" size={14} />
        Use as Node…
      </button>
      <button
        class="toolbar-button"
        onclick={() => void runAllNodeTests()}
        disabled={testsRunning || anyTestRunning}
        title="Run all node test suites (.tests)"
      >
        <Icon
          name={testsRunning || anyTestRunning ? "progress_activity" : "science"}
          size={14}
          className={testsRunning || anyTestRunning ? "spin-icon" : ""}
        />
        {testsRunning || anyTestRunning ? "Testing…" : "Run tests"}
      </button>
      <button class="toolbar-button" onclick={() => void saveGraph()} disabled={saving}>
        <Icon name="save" size={14} />
        {saving ? "Saving…" : "Save"}
      </button>
      <button
        class="toolbar-button"
        onclick={() => void checkCurrentGraph()}
        disabled={running || checking || saving}
        title="Preflight-check graph — compiles all reachable nodes without running (saves unsaved changes first)"
      >
        <Icon
          name={checking ? "progress_activity" : "fact_check"}
          size={14}
          className={checking ? "spin-icon" : ""}
        />
        {checking ? "Checking…" : "Check"}
      </button>
      <button
        class="toolbar-button run-button"
        onclick={() => void runCurrentGraph()}
        disabled={running || checking || saving}
        title="Run graph (Ctrl+Enter or F5) — saves unsaved changes first"
      >
        <Icon
          name={running ? "progress_activity" : "play_arrow"}
          size={15}
          filled={!running}
          className={running ? "spin-icon" : ""}
        />
        {running ? "Running…" : "Run"}
      </button>
    </div>

    <SvelteFlow
      bind:nodes={flowNodes}
      bind:edges={flowEdges}
      {nodeTypes}
      {edgeTypes}
      connectionMode={ConnectionMode.Loose}
      multiSelectionKey={["Control", "Meta"]}
      deleteKey={["Backspace", "Delete"]}
      minZoom={0.15}
      maxZoom={2.5}
      fitView={false}
      onconnect={handleConnect}
      onnodeclick={({ node, event }) => handleNodeClick(node, event)}
      onnodecontextmenu={({ node, event }) => handleNodeContextMenu(node, event)}
      onedgeclick={({ edge }) => selectWire(edge.id)}
      onpaneclick={() => {
        nodeContextMenu = null;
        clearSelection();
        if (search.open) closeSearch();
      }}
      onselectionchange={handleSelectionChange}
      onnodedragstop={() => {
        commitGraph();
      }}
      ondelete={handleDelete}
    >
      <Background />
      <Controls />
      {#if areaComments.length > 0}
        <ViewportPortal target="back">
          <div class="comment-portal-layer">
            {#each areaComments as comment (comment.id)}
              <div
                role="group"
                aria-label="Area comment"
                class={`canvas-comment comment-area ${selectedCommentId === comment.id ? "selected" : ""} ${editingCommentId === comment.id ? "editing" : ""}`}
                style={`left:${comment.x}px;top:${comment.y}px;width:${comment.width}px;height:${comment.height}px;--comment-stroke:${commentStrokeColor(comment)};--comment-background:${commentBackgroundCss(comment)};`}
                onpointerdown={(event) => startCommentDrag(event, comment)}
                ondblclick={() => beginEditComment(comment.id)}
              >
                {#if editingCommentId === comment.id}
                  <textarea
                    class="comment-edit nodrag"
                    value={comment.text}
                    aria-label="Area comment text"
                    oninput={(event) =>
                      updateCommentText(comment.id, (event.currentTarget as HTMLTextAreaElement).value)}
                    onblur={() => finishCommentEditing(comment.id)}
                    onkeydown={(event) => handleCommentEditKeydown(event, comment)}
                    {@attach commentEditFocus}
                  ></textarea>
                {:else}
                  <div class="comment-area-title" title="Drag to move · Double-click to edit">
                    {comment.text}
                  </div>
                {/if}
                <span
                  class="comment-drag"
                  role="presentation"
                  title="Drag to move area comment"
                  onpointerdown={(event) => startCommentDrag(event, comment)}
                >⠿</span>
                <button
                  type="button"
                  class="comment-delete"
                  onclick={(event) => {
                    event.stopPropagation();
                    deleteComment(comment.id);
                  }}
                  aria-label="Delete area comment"
                  title="Delete area comment"
                >
                  <Icon name="delete" size={13} />
                </button>
                <span
                  class="comment-resize"
                  role="presentation"
                  title="Resize area comment"
                  onpointerdown={(event) => startCommentResize(event, comment)}
                ></span>
              </div>
            {/each}
          </div>
        </ViewportPortal>
      {/if}
      {#if labelComments.length > 0}
        <ViewportPortal target="front">
          <div class="comment-portal-layer">
            {#each labelComments as comment (comment.id)}
              <div
                role="group"
                aria-label="Free comment"
                class={`canvas-comment comment-label ${selectedCommentId === comment.id ? "selected" : ""} ${editingCommentId === comment.id ? "editing" : ""}`}
                style={`left:${comment.x}px;top:${comment.y}px;width:${comment.width}px;min-height:${comment.height}px;--comment-stroke:${commentStrokeColor(comment)};--comment-background:${commentBackgroundCss(comment)};`}
                onpointerdown={(event) => startCommentDrag(event, comment)}
                ondblclick={() => beginEditComment(comment.id)}
              >
                {#if editingCommentId === comment.id}
                  <textarea
                    class="comment-edit nodrag"
                    value={comment.text}
                    aria-label="Free comment text"
                    oninput={(event) =>
                      updateCommentText(comment.id, (event.currentTarget as HTMLTextAreaElement).value)}
                    onblur={() => finishCommentEditing(comment.id)}
                    onkeydown={(event) => handleCommentEditKeydown(event, comment)}
                    {@attach commentEditFocus}
                  ></textarea>
                {:else}
                  <div class="comment-label-text" title="Drag to move · Double-click to edit">
                    {comment.text}
                  </div>
                {/if}
                <button
                  type="button"
                  class="comment-delete"
                  onclick={(event) => {
                    event.stopPropagation();
                    deleteComment(comment.id);
                  }}
                  aria-label="Delete comment"
                  title="Delete comment"
                >
                  <Icon name="delete" size={13} />
                </button>
              </div>
            {/each}
          </div>
        </ViewportPortal>
      {/if}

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
          placeholder={search.mode === "select" ? "Select graph nodes…" : "Add node…"}
          spellcheck={false}
          autocomplete="off"
          onkeydown={handleSearchKeydown}
          oninput={() => {
            search.index = 0;
          }}
        />
        <div class="node-search-results">
          {#if search.mode === "insert"}
            {#if !hasInsertMatches}
              <div class="search-empty">No nodes or variables match “{search.query}”</div>
            {/if}
            {#each insertPaletteItems as item, index (`insert:${index}:${item.kind === "definition" ? `${item.definition.catalogPath ?? "builtin"}:${item.definition.name}` : item.kind === "variable" ? `variable:${item.access}:${item.variable.id}` : item.kind}`)}
              {#if item.kind === "variable"}
                <button
                  class={`search-result ${index === activeIndex ? "active" : ""}`}
                  onmousedown={(event) => handleSearchResultMouseDown(event, item)}
                  title={`Insert ${item.access} node for graph variable '${item.variable.name}'`}
                >
                  <span class="search-kind kind-variable">
                    <Icon
                      name={item.access === "get" ? "data_object" : "edit"}
                      size={12}
                    />
                  </span>
                  <span class="search-name">
                    {item.access} {item.variable.name}
                  </span>
                  <span class="search-meta">{variableTypeLabel(item.variable)}</span>
                  {#if item.variable.language}
                    <span class="search-path">{item.variable.language}</span>
                  {/if}
                </button>
              {:else if item.kind === "definition"}
                <button
                  class={`search-result ${index === activeIndex ? "active" : ""}`}
                  onmousedown={(event) => {
                    event.preventDefault();
                    insertDefinition(item.definition);
                  }}
                  title={item.definition.catalogPath ?? "built-in"}
                >
                  <span class={`search-kind kind-${item.definition.kind}`}>
                    <Icon
                      name={item.definition.kind === "graph" ? "account_tree" : item.definition.kind === "builtin" ? "extension" : "code"}
                      size={12}
                    />
                  </span>
                  <span class="search-name">{item.definition.name}</span>
                  {#if item.definition.language}
                    <span class="search-meta">{item.definition.language}</span>
                  {/if}
                  {#if item.definition.catalogPath}
                    <span class="search-path">{item.definition.catalogPath}</span>
                  {/if}
                  {#if getHighestSeverity(item.definition.issues)}
                    <span class={`status-dot severity-${getHighestSeverity(item.definition.issues)}`}></span>
                  {/if}
                </button>
              {:else if item.kind === "label-comment"}
                <button
                  class={`search-result ${index === activeIndex ? "active" : ""}`}
                  onmousedown={(event) => handleSearchResultMouseDown(event, { kind: "label-comment" })}
                  title="Add a free comment note at this position"
                >
                  <span class="search-kind comment">
                    <Icon name="sticky_note_2" size={12} />
                  </span>
                  <span class="search-name">Add note here</span>
                  <span class="search-meta">{keybindings.addLabelComment}</span>
                </button>
              {:else if item.kind === "area-comment"}
                <button
                  class={`search-result ${index === activeIndex ? "active" : ""}`}
                  onmousedown={(event) => handleSearchResultMouseDown(event, { kind: "area-comment" })}
                  title="Add an area comment around the current selection (or at this position)"
                >
                  <span class="search-kind comment">
                    <Icon name="crop_free" size={12} />
                  </span>
                  <span class="search-name">Add area comment</span>
                  <span class="search-meta">{keybindings.addAreaComment}</span>
                </button>
              {:else}
                <button
                  class={`search-result search-create ${index === activeIndex ? "active" : ""}`}
                  onmousedown={(event) => handleSearchResultMouseDown(event, { kind: "create" })}
                  title="Create a new catalog node and insert it at this position"
                >
                  <span class="search-kind create">
                    <Icon name="add" size={12} />
                  </span>
                  <span class="search-name">Create new node…</span>
                </button>
              {/if}
            {/each}
          {:else}
            {#if selectPaletteNodes.length === 0}
              <div class="search-empty">No graph nodes match “{search.query}”</div>
            {:else}
              {#each selectPaletteNodes as node, index (node.id)}
                <button
                  class={`search-result ${index === activeIndex ? "active" : ""}`}
                  onmousedown={(event) =>
                    handleSearchResultMouseDown(event, { kind: "graph-node", node })}
                  title={node.id}
                >
                  <span class={`search-kind kind-${node.definition?.kind ?? node.kind}`}>
                    <Icon
                      name={node.definition?.kind === "graph" ? "account_tree" : node.kind === "builtin" ? "extension" : "code"}
                      size={12}
                    />
                  </span>
                  <span class="search-name">{node.title}</span>
                  {#if selectedNodeIds.includes(node.id)}
                    <span class="search-meta">selected</span>
                  {/if}
                </button>
              {/each}
            {/if}
          {/if}
        </div>
        <div class="node-search-help">
          {#if search.mode === "select"}
            ↑↓ navigate · Enter select · Ctrl+Enter toggle · Shift+Enter range · Esc cancel
          {:else}
            ↑↓ navigate · Enter add/create · Esc cancel
          {/if}
        </div>
      </div>
    {/if}

    {#if diagnostics.length > 0 || outputOpen || testPanelOpen}
      <div class="canvas-bottom-dock">
        {#if diagnostics.length > 0}
          <div class="canvas-diagnostics">
            <div class="diagnostics-title">
              <Icon name="bug_report" size={14} />
              Diagnostics
            </div>
            <div class="diagnostics-list">
              {#each diagnostics as diagnostic, index (`${diagnostic.severity}:${diagnostic.code}:${diagnostic.elementId ?? ""}:${index}`)}
                <button
                  type="button"
                  class={diagnosticRowClass(diagnostic)}
                  onclick={() => focusDiagnostic(diagnostic)}
                  title={diagnosticRowTitle(diagnostic)}
                >
                  <span class="diagnostic-severity">{diagnostic.severity}</span>
                  <code>{diagnostic.code}</code>
                  <span>{diagnostic.message}</span>
                </button>
              {/each}
            </div>
          </div>
        {/if}

        {#if outputOpen}
          <div
            class="run-output"
            role="region"
            aria-label={outputKind === "check" ? "Graph check output" : "Graph run output"}
          >
            <div class="run-output-header">
              <div class="run-output-title">
                <Icon name={outputKind === "check" ? "fact_check" : "terminal"} size={14} />
                <span>{outputKind === "check" ? "Graph check" : "Run output"}</span>
                {#if outputKind === "check"}
                  {#if checking}
                    <span class="run-status running">checking…</span>
                  {:else if checkError}
                    <span class="run-status error">error</span>
                  {:else if checkResult}
                    {#if checkResult.ok}
                      <span class="run-status ok">
                        {checkResult.report?.compiled ?? 0} compiled
                      </span>
                    {:else if checkResult.timedOut}
                      <span class="run-status error">timed out</span>
                    {:else}
                      <span class="run-status error">
                        {checkResult.report?.failed ?? 0} failed
                      </span>
                    {/if}
                    <span class="run-meta">
                      {checkResult.durationMs}ms{checkResult.interpreter ? ` · ${checkResult.interpreter}` : ""}
                    </span>
                  {/if}
                {:else if running}
                  <span class="run-status running">running…</span>
                {:else if runError}
                  <span class="run-status error">error</span>
                {:else if runResult}
                  {#if runResult.ok}
                    <span class="run-status ok">exit {runResult.exitCode ?? 0}</span>
                  {:else if runResult.timedOut}
                    <span class="run-status error">timed out</span>
                  {:else}
                    <span class="run-status error">exit {runResult.exitCode ?? "?"}</span>
                  {/if}
                  <span class="run-meta">
                    {runResult.durationMs}ms{runResult.interpreter ? ` · ${runResult.interpreter}` : ""}
                  </span>
                {/if}
              </div>
              <button
                class="run-output-close"
                onclick={() => (outputOpen = false)}
                aria-label={outputKind === "check" ? "Close graph check output" : "Close run output"}
              >
                <Icon name="close" size={15} />
              </button>
            </div>
            <div class="run-output-body">
              {#if outputKind === "check"}
                {#if checking}
                  <div class="run-output-empty">Checking graph…</div>
                {:else if checkError}
                  <pre class="run-stream error">{checkError}</pre>
                {:else if checkResult}
                  {#if checkResult.report}
                    {#each checkResult.report.nodes as node (node.nodeId)}
                      <div class={`check-node-row ${node.status}`}>
                        <span class="check-node-status">
                          {node.status === "ok" ? "ok" : "fail"}
                        </span>
                        <span class="check-node-name">{node.nodeName}</span>
                        {#if node.language}
                          <span class="check-node-language">{node.language}</span>
                        {/if}
                        {#if node.status === "ok" && node.artifactKind}
                          <span class="check-node-meta">
                            {node.artifactKind}{node.cacheKey ? ` · ${node.cacheKey}` : ""}
                          </span>
                        {:else if node.message}
                          <span class="check-node-message">{node.message}</span>
                        {/if}
                      </div>
                    {/each}
                    {#each checkResult.report.diagnostics as diagnostic, index (`${diagnostic.code}:${index}`)}
                      <div class={`check-diagnostic severity-${diagnostic.severity}`}>
                        <span class="check-diagnostic-severity">{diagnostic.severity}</span>
                        <code>{diagnostic.code}</code>
                        <span>{diagnostic.message}</span>
                      </div>
                    {/each}
                    {#if checkResult.report.error && checkResult.report.nodes.length === 0}
                      <pre class="run-stream error">{checkResult.report.error.message}</pre>
                    {/if}
                    {#if checkResult.report.nodes.length === 0 && checkResult.report.diagnostics.length === 0 && !checkResult.report.error}
                      <div class="run-output-empty">No reachable nodes compiled.</div>
                    {/if}
                  {:else if checkResult.message}
                    <pre class="run-stream error">{checkResult.message}</pre>
                  {:else if checkResult.stderr}
                    <pre class="run-stream stderr">{checkResult.stderr.trimEnd()}</pre>
                  {:else if checkResult.stdout}
                    <pre class="run-stream">{checkResult.stdout.trimEnd()}</pre>
                  {:else}
                    <div class="run-output-empty">No check output</div>
                  {/if}
                {/if}
              {:else if running}
                <div class="run-output-empty">Running graph…</div>
                {#if liveTrace.eventCount > 0}
                  <div class="run-live-summary">
                    <span>{liveTrace.eventCount} events</span>
                    {#if liveTrace.activeNodeIds.size > 0}
                      <span>{liveTrace.activeNodeIds.size} active</span>
                    {/if}
                    {#if liveTrace.suspendedNodeIds.size > 0}
                      <span>{liveTrace.suspendedNodeIds.size} waiting</span>
                    {/if}
                    {#if liveTrace.failedNodeIds.size > 0}
                      <span class="failed">{liveTrace.failedNodeIds.size} failed</span>
                    {/if}
                  </div>
                  {#if liveTrace.queueStates.size > 0}
                    <div class="run-live-queues">
                      {#each Array.from(liveTrace.queueStates.values()) as queue (queue.name)}
                        <span class={`run-live-queue ${queue.state}`}>
                          {queue.name}: {queue.length}/{queue.capacity} {queue.state}
                        </span>
                      {/each}
                    </div>
                  {/if}
                  {#if liveEvents.length > 0}
                    <div class="run-live-feed">
                      {#each liveEvents.slice(-14) as event (event.sequence)}
                        <div class={`run-live-event kind-${event.kind}`}>
                          <span class="run-live-time">
                            {event.elapsedMs.toFixed(0)}ms
                          </span>
                          <span>{describeTraceEvent(event)}</span>
                        </div>
                      {/each}
                    </div>
                  {/if}
                {/if}
              {:else if runError}
                <pre class="run-stream error">{runError}</pre>
              {:else if runResult}
                {#if runResult.report}
                  {#if !runResult.report.ok && runResult.report.error}
                    <div class="run-failure">
                      <div class="run-failure-title">
                        <span>{runResult.report.error.phase}</span>
                        {#if runResult.report.error.nodeName}
                          <span> · {runResult.report.error.nodeName}</span>
                        {/if}
                        {#if runResult.report.error.type}
                          <span> · {runResult.report.error.type}</span>
                        {/if}
                      </div>
                      <pre class="run-stream error">{runResult.report.error.message}</pre>
                      {#if runResult.report.error.traceback}
                        <pre class="run-stream stderr">{runResult.report.error.traceback}</pre>
                      {/if}
                    </div>
                  {:else if !runResult.report.ok && runResult.report.message}
                    <pre class="run-stream error">{runResult.report.message}</pre>
                  {/if}
                  {#if runResult.report.ok && runResult.report.outputs && Object.keys(runResult.report.outputs).length > 0}
                    <div class="run-section-title">Graph outputs</div>
                    <pre class="run-output-values">{JSON.stringify(runResult.report.outputs, null, 2)}</pre>
                  {/if}
                  {#if (runResult.report.records?.length ?? 0) > 0}
                    <div class="run-section-title">
                      Execution records ({runResult.report.records?.length})
                    </div>
                    <div class="run-record-list">
                      {#each runResult.report.records ?? [] as record (record.sequence)}
                        <button
                          type="button"
                          class={`run-record-row ${record.error ? "failed" : ""}`}
                          onclick={() => focusRunRecord(record)}
                          title="Click to focus this node on the canvas"
                        >
                          <span class="run-record-seq">#{record.sequence}</span>
                          <span class="run-record-name">{record.nodeName}</span>
                          {#if record.context && record.context !== "root"}
                            <span class="run-record-context">{record.context}</span>
                          {/if}
                          <span class="run-record-duration">
                            {record.durationMs.toFixed(1)} ms
                          </span>
                          <span class="run-record-values">
                            in {formatRunTuple(record.inputs)}
                            <span class="run-record-arrow">→</span>
                            out {formatRunTuple(record.outputs)}
                          </span>
                          {#if record.error}
                            <span class="run-record-error">{record.error}</span>
                          {/if}
                        </button>
                      {/each}
                    </div>
                  {/if}
                  {#if (runResult.report.diagnostics?.length ?? 0) > 0}
                    <div class="run-section-title">Diagnostics</div>
                    {#each runResult.report.diagnostics ?? [] as diagnostic, index (`${diagnostic.code}:${index}`)}
                      <div class={`check-diagnostic severity-${diagnostic.severity}`}>
                        <span class="check-diagnostic-severity">{diagnostic.severity}</span>
                        <code>{diagnostic.code}</code>
                        <span>{diagnostic.message}</span>
                      </div>
                    {/each}
                  {/if}
                {:else if runResult.message}
                  <pre class="run-stream error">{runResult.message}</pre>
                {/if}
                {#if runResult.stdout}
                  <pre class="run-stream stdout">{runResult.stdout.trimEnd()}</pre>
                {/if}
                {#if runResult.stderr}
                  <pre class="run-stream stderr">{runResult.stderr.trimEnd()}</pre>
                {/if}
                {#if !runResult.report && !runResult.message && !runResult.stdout && !runResult.stderr}
                  <div class="run-output-empty">No output</div>
                {/if}
              {/if}
            </div>
          </div>
        {/if}

        {#if testPanelOpen}
          <div class="run-output test-output" role="region" aria-label="Node test results">
            <div class="run-output-header">
              <div class="run-output-title">
                <Icon name="science" size={14} />
                <span>Node tests</span>
                {#if anyTestRunning}
                  <span class="run-status running">running…</span>
                {:else if testRunError}
                  <span class="run-status error">error</span>
                {:else if testRunResult}
                  {#if testRunResult.ok}
                    <span class="run-status ok">passed</span>
                  {:else}
                    <span class="run-status error">failed</span>
                  {/if}
                  <span class="run-meta">
                    {testRunResult.durationMs}ms{testRunResult.interpreter ? ` · ${testRunResult.interpreter}` : ""}
                  </span>
                {/if}
              </div>
              <button
                class="run-output-close"
                onclick={() => (testPanelOpen = false)}
                aria-label="Close node test results"
              >
                <Icon name="close" size={15} />
              </button>
            </div>
            <div class="run-output-body">
              {#if anyTestRunning}
                <div class="run-output-empty">Running node tests…</div>
              {:else if testRunError}
                <pre class="run-stream error">{testRunError}</pre>
              {:else if testRunResult?.report}
                {#each testRunResult.report.errors as error, index (index)}
                  <pre class="run-stream stderr">error: {error}</pre>
                {/each}
                {#each testRunResult.report.nodes as suite (suite.catalog + suite.node)}
                  <div class="test-result-suite">
                    <div class="test-result-line">
                      <span class={`run-status ${suite.status === "passed" ? "ok" : "error"}`}>
                        {suite.status === "passed" ? "PASS" : "FAIL"}
                      </span>
                      <strong>{suite.node}</strong>
                      <span class="run-meta">{suite.durationMs.toFixed(1)} ms</span>
                    </div>
                    {#if suite.message}
                      <div class="test-result-message">{suite.message}</div>
                    {/if}
                    {#each suite.cases.filter((testCase) => testCase.status !== "passed") as testCase (testCase.name)}
                      <div class="test-result-message">
                        {testCase.name}: {testCase.message ?? "failed"}
                      </div>
                    {/each}
                  </div>
                {/each}
                {#if testRunResult.report.nodes.length === 0 && testRunResult.report.errors.length === 0}
                  <div class="run-output-empty">No node tests found.</div>
                {/if}
              {:else if testRunResult}
                <div class="run-output-empty">{testRunResult.message ?? "Tests could not run."}</div>
              {/if}
            </div>
          </div>
        {/if}
      </div>
    {/if}

    {#if nodeContextMenu && nodeContextMenuCanvas}
      <div
        class="context-menu"
        role="menu"
        tabindex="-1"
        style={`left:${nodeContextMenu.x}px;top:${nodeContextMenu.y}px;`}
      >
        {#if nodeContextMenuCanvas.definition?.kind === "script" && nodeContextMenuCanvas.definition.script}
          <button
            role="menuitem"
            onclick={() => {
              const definition = nodeContextMenuCanvas?.definition;
              nodeContextMenu = null;
              if (definition) onOpenNodeScriptInNewTab?.(definition);
            }}
          >
            <Icon name="code" size={15} />
            Open Script in New Tab
          </button>
        {:else if nodeContextMenuCanvas.definition?.kind === "graph" && nodeContextMenuCanvas.definition.graph}
          <button
            role="menuitem"
            onclick={() => {
              const canvas = nodeContextMenuCanvas;
              nodeContextMenu = null;
              if (canvas) openGraphInPlace(canvas);
            }}
          >
            <Icon name="open_in_full" size={15} />
            Edit Graph In Place
          </button>
          <button
            role="menuitem"
            onclick={() => {
              const graphPath = nodeContextMenuCanvas?.definition?.graph;
              nodeContextMenu = null;
              if (graphPath) onOpenNodeGraphInNewTab?.(graphPath);
            }}
          >
            <Icon name="open_in_new" size={15} />
            Open Graph in New Tab
          </button>
        {:else}
          <button role="menuitem" disabled>No script or graph</button>
        {/if}
      </div>
    {/if}
    {#if toast}
      <div class="canvas-toast">{toast}</div>
    {/if}
    {/if}
  </div>

  {#if !loading && !loadError && detailsOpen}
    {#if selectedComment}
      <CommentDetailsPanel
        comment={selectedComment}
        onUpdate={updateSelectedComment}
        onClose={() => (detailsOpen = false)}
      />
    {:else}
    <NodeDetailsPanel
      canvas={selectedCanvas}
      diagnostics={selectedNodeDiagnostics}
      onFocusDiagnostic={focusDiagnostic}
      {docstring}
      {docstringLoading}
      testSuite={selectedTestSuite}
      testReport={selectedTestReport}
      testRunning={selectedTestRunning}
      onRunTests={() => {
        if (selectedDefinition) void runTestsForDefinition(selectedDefinition);
      }}
      onSaveTests={async (cases) => {
        if (!selectedDefinition) throw new Error("Select a node first.");
        await saveTestsForDefinition(selectedDefinition, cases);
      }}
      onClose={() => (detailsOpen = false)}
      onAddStartInput={addStartInput}
      onUpdateStartInput={updateStartInput}
      onRemoveStartInput={removeStartInput}
      onAddReturnOutput={addReturnOutput}
      onUpdateReturnOutput={updateReturnOutput}
      onRemoveReturnOutput={removeReturnOutput}
      onAddExecPin={(side) => {
        if (selectedNodeId) addExecPin(selectedNodeId, side);
      }}
      onRemoveExecPin={(pinId) => {
        if (selectedNodeId) removeExecPin(selectedNodeId, pinId);
      }}
      onUpdateEventName={(value) => {
        if (selectedNodeId) updateEventNode(selectedNodeId, { eventName: value });
      }}
      onUpdateEventMode={(mode) => {
        if (selectedNodeId) updateEventNode(selectedNodeId, { eventMode: mode });
      }}
      graphVariables={graphVariables}
      graphSignals={graphSignals}
      onUpdateVariableName={(value) => {
        if (selectedNodeId) updateNodeConfigFields(selectedNodeId, { variableName: value });
      }}
      onOpenVariables={() => (variablesDialogOpen = true)}
      onEditGraphInPlace={() => {
        if (selectedCanvas) openGraphInPlace(selectedCanvas);
      }}
      onUpdateSignalId={(value) => {
        if (selectedNodeId) updateEventNode(selectedNodeId, { signalId: value || null });
      }}
      onUpdateExposeReference={(value) => {
        if (selectedNodeId) updateNodeConfigFields(selectedNodeId, { exposeReference: value });
      }}
      onUpdateCallableFrozen={(value) => {
        if (selectedNodeId) updateNodeConfigFields(selectedNodeId, { callableFrozen: value });
      }}
      onAddDataOutputPin={() => {
        if (selectedNodeId) addDataOutputPin(selectedNodeId);
      }}
      onRemoveDataOutputPin={(pinId) => {
        if (selectedNodeId) removeDataOutputPin(selectedNodeId, pinId);
      }}
      onUpdateDataOutputPinLabel={(pinId, label) => {
        if (selectedNodeId) updateDataOutputPinLabel(selectedNodeId, pinId, label);
      }}
    />
    {/if}
  {/if}
</div>
{#if variablesDialogOpen}
  <GraphVariablesDialog
    variables={graphVariables}
    issues={graphVarsIssues}
    referenceCounts={variableReferenceCounts}
    onRename={renameGraphVariable}
    onUpdate={updateGraphVariable}
    onCreate={createGraphVariable}
    onDelete={deleteGraphVariable}
    onClose={() => (variablesDialogOpen = false)}
  />
{/if}
