<script lang="ts">
  import { onDestroy, onMount, tick } from "svelte";
  import { open } from "@tauri-apps/plugin-dialog";
  import {
    scanWorkspace,
    readTextFile,
    writeTextFile,
    checkNodeCompiles,
    openInDefaultEditor,
    backendStatus,
    runNodeTests,
    waitOpenCodeSession,
  } from "./lib/tauri";
  import { getHighestSeverity, loadProjectModel, parentDirectory } from "./lib/catalog";
  import { buildFileTree, flattenTree } from "./lib/tree";
  import {
    addRecentProject,
    projectDisplayName,
    readRecentProjects,
    writeRecentProjects,
  } from "./lib/recentProjects";
  import GraphCanvas from "./components/GraphCanvas.svelte";
  import TerminalPanel from "./components/TerminalPanel.svelte";
  import CodeEditor from "./components/CodeEditor.svelte";
  import CreateNodeDialog from "./components/CreateNodeDialog.svelte";
  import EditNodeDialog from "./components/EditNodeDialog.svelte";
  import NewGraphDialog from "./components/NewGraphDialog.svelte";
  import NewProjectDialog from "./components/NewProjectDialog.svelte";
  import SettingsView from "./components/SettingsView.svelte";
  import Icon from "./components/Icon.svelte";
  import {
    DEFAULT_THEME,
    DEFAULT_THEME_MODE,
    applyTheme,
    initializeTheme,
    writeThemeSettings,
    type ThemeId,
    type ThemeMode,
  } from "./lib/theme";
  import UseAsGraphNodeDialog from "./components/UseAsGraphNodeDialog.svelte";
  import type { CreatedBaseNode } from "./lib/scaffold";
  import type { CreatedAgentNode } from "./lib/agentNodeService";
  import type { SavedNodeContract } from "./lib/editNodeService";
  import type { EditedNodeWithAgent } from "./lib/editNodeService";
  import { testsPathForDefinition } from "./lib/nodeTestsService";
  import {
    createEditorTab,
    eraseTab,
    isTabDirty,
    updateTab,
    type EditorTab,
  } from "./lib/editorTabs";
  import { readOpenCodeConnection } from "./lib/opencodeSettings";
  import {
    addOpenTab,
    neighborOpenTabAfterClose,
    removeOpenTab,
    type OpenTab,
  } from "./lib/openTabs";
  import {
    EMPTY_OVERLAY_STATE,
    closeOverlayFrom,
    dirtyOverlayDescendants,
    findOverlayIndex,
    pushOverlay,
    setOverlayActiveIndex,
    type GraphOverlayState,
  } from "./lib/graphOverlays";
  import {
    DEFAULT_OVERLAY_INSET,
    normalizeOverlayInset,
    readOverlayInset,
    writeOverlayInset,
  } from "./lib/canvas/overlaySettings";
  import {
    readSkipDirtyOverlayRunWarning,
    writeSkipDirtyOverlayRunWarning,
  } from "./lib/runSettings";
  import type { CreatedGraph } from "./lib/graphFile";
  import type { GraphVariableDef, GraphVariableIssue } from "./lib/graphVars";
  import type { CreatedGraphNode } from "./lib/graphNode";
  import type {
    BackendStatus,
    NodeDefinition,
    ProjectModel,
    TestRunResult,
  } from "./lib/types";
  import {
    defaultKeybindings,
    eventMatchesBinding,
    readKeybindings,
    writeKeybindings,
    type Keybindings,
  } from "./lib/keybindings";
  import {
    readEdgeStyle,
    writeEdgeStyle,
    type EdgeStyle,
  } from "./lib/canvas/edgeStyle";

  let project = $state<ProjectModel | null>(null);
  let projectError = $state<string | null>(null);
  let busy = $state(false);
  let menuOpen = $state(false);
  let selectedNode = $state<NodeDefinition | null>(null);
  let selectedFile = $state<string | null>(null);
  let selectedDirectory = $state<string | null>(null);
  let collapsed = $state<Record<string, boolean>>({});
  let createDialog = $state<{ directory: string } | null>(null);
  let pendingCanvasInsert = $state<{
    callback: (definition: NodeDefinition) => void;
  } | null>(null);
  let newGraphDialog = $state<{ directory: string } | null>(null);
  let newProjectDialog = $state(false);
  let settingsOpen = $state(false);
  let graphNodeDialog = $state<{ graphPath: string } | null>(null);
  let contextMenu = $state<{
    x: number;
    y: number;
    directory: string;
    graphPath?: string;
    node?: NodeDefinition;
  } | null>(null);
  let editNodeDialog = $state<{ definition: NodeDefinition } | null>(null);
  let openTabs = $state<OpenTab[]>([]);
  let graphDirtyByPath = $state<Record<string, boolean>>({});
  let overlayStacks = $state<Record<string, GraphOverlayState>>({});
  let editorTabs = $state<EditorTab[]>([]);
  let nodeTestsRunning = $state(false);
  let nodeTestsResult = $state<TestRunResult | null>(null);
  let nodeTestsError = $state<string | null>(null);
  let nodeTestsFor = $state<string | null>(null);
  let confirmMessage = $state<string | null>(null);
  let pendingConfirmResolve: ((ok: boolean) => void) | null = null;
  let runWarning = $state<{
    message: string;
    dirtyPaths: string[];
    dontShowAgain: boolean;
  } | null>(null);
  let pendingRunWarningResolve:
    | ((result: { proceed: boolean; dontShowAgain: boolean }) => void)
    | null = null;
  let appToast = $state<string | null>(null);
  let appToastTimer: ReturnType<typeof setTimeout> | null = null;
  let buildStatus = $state<{ nodeName: string; sessionId: string } | null>(null);
  let recentProjects = $state<string[]>([]);
  let backend = $state<BackendStatus | null>(null);
  let keybindings = $state<Keybindings>(defaultKeybindings());
  let edgeStyle = $state<EdgeStyle>("curved");
  let overlayInset = $state(DEFAULT_OVERLAY_INSET);
  let theme = $state<ThemeId>(DEFAULT_THEME);
  let themeMode = $state<ThemeMode>(DEFAULT_THEME_MODE);
  let skipDirtyOverlayRunWarning = $state(false);
  const graphSaveActions = new Map<string, () => Promise<boolean>>();
  let terminalOpen = $state(false);
  interface TerminalPanelHandle {
    runGraph(root: string, graphPath: string): Promise<void>;
    openShell(): Promise<void>;
  }
  let terminalPanel = $state<TerminalPanelHandle | null>(null);
  let graphVariablesView = $state<{
    graphPath: string;
    variables: GraphVariableDef[];
    issues: GraphVariableIssue[];
    referenceCounts: Record<string, number>;
  } | null>(null);
  let graphVariablesActions = $state<{ openDialog: () => void } | null>(null);

  function updateKeybindings(next: Keybindings): void {
    keybindings = next;
    writeKeybindings(next);
  }

  function updateEdgeStyle(next: EdgeStyle): void {
    edgeStyle = next;
    writeEdgeStyle(next);
  }

  function updateOverlayInset(next: number): void {
    overlayInset = normalizeOverlayInset(next);
    writeOverlayInset(overlayInset);
  }

  function updateTheme(next: ThemeId): void {
    theme = next;
    applyTheme(theme, themeMode);
    writeThemeSettings(theme, themeMode);
  }

  function updateThemeMode(next: ThemeMode): void {
    themeMode = next;
    applyTheme(theme, themeMode);
    writeThemeSettings(theme, themeMode);
  }

  function handleRegisterSaveAction(
    graphPath: string,
    save: (() => Promise<boolean>) | null,
  ): void {
    if (save) graphSaveActions.set(graphPath, save);
    else graphSaveActions.delete(graphPath);
  }

  function handleVariablesStateChange(
    state: {
      graphPath: string;
      variables: GraphVariableDef[];
      issues: GraphVariableIssue[];
      referenceCounts: Record<string, number>;
    } | null,
  ): void {
    if (state) {
      if (state.graphPath !== activeEditorPath) return;
      graphVariablesView = state;
    } else {
      if (activeEditorPath?.endsWith(".excalidraw")) return;
      graphVariablesView = null;
    }
  }

  function handleVariablesActions(
    actions: { graphPath: string; openDialog: () => void } | null,
  ): void {
    if (actions) {
      if (actions.graphPath !== activeEditorPath) return;
      graphVariablesActions = actions;
    } else {
      if (activeEditorPath?.endsWith(".excalidraw")) return;
      graphVariablesActions = null;
    }
  }

  const pythonVariables = $derived(
    graphVariablesView?.variables.filter((variable) => variable.language === "python") ?? [],
  );
  const rustVariables = $derived(
    graphVariablesView?.variables.filter((variable) => variable.language === "rust") ?? [],
  );
  const agnosticVariables = $derived(
    graphVariablesView?.variables.filter((variable) => variable.language === null) ?? [],
  );

  const projectName = $derived(
    project ? project.root.split(/[\\/]/).filter(Boolean).pop() ?? project.root : "",
  );
  const tree = $derived(
    project
      ? buildFileTree(
          project.entries,
          project.nodes,
          project.catalogIssues,
          projectName,
        )
      : null,
  );
  const rows = $derived(tree ? flattenTree(tree, collapsed) : []);
  const activeTab = $derived(
    editorTabs.find((tab) => tab.path === selectedFile) ?? null,
  );
  const graphTabs = $derived(openTabs.filter((tab) => tab.kind === "graph"));
  const activeOverlayState = $derived(
    selectedFile && selectedFile.endsWith(".excalidraw")
      ? overlayStacks[selectedFile] ?? EMPTY_OVERLAY_STATE
      : EMPTY_OVERLAY_STATE,
  );
  const activeOverlayIndex = $derived(
    activeOverlayState.entries.length === 0
      ? -1
      : Math.min(
          activeOverlayState.entries.length - 1,
          Math.max(-1, activeOverlayState.activeIndex),
        ),
  );
  const activeEditorPath = $derived(
    activeOverlayIndex >= 0
      ? activeOverlayState.entries[activeOverlayIndex].graphPath
      : selectedFile,
  );
  function overlayStateFor(rootPath: string): GraphOverlayState {
    return overlayStacks[rootPath] ?? EMPTY_OVERLAY_STATE;
  }

  function overlayActiveIndexFor(rootPath: string): number {
    const state = overlayStateFor(rootPath);
    if (state.entries.length === 0) return -1;
    return Math.min(state.entries.length - 1, Math.max(-1, state.activeIndex));
  }

  const projectIssueCount = $derived(
    project
      ? project.nodes.filter((node) => getHighestSeverity(node.issues) !== null).length +
          project.catalogIssues.length
      : 0,
  );

  async function fetchProjectModel(root: string): Promise<ProjectModel> {
    const files = await scanWorkspace(root);
    return loadProjectModel(files, {
      readTextFile: (relativePath) => readTextFile(files.root, relativePath),
      checkNodeCompiles: (catalogPath, nodeName) =>
        checkNodeCompiles(files.root, catalogPath, nodeName),
    });
  }

  async function loadProject(root: string): Promise<void> {
    busy = true;
    projectError = null;
    selectedNode = null;
    selectedFile = null;
    selectedDirectory = "";
    createDialog = null;
    pendingCanvasInsert = null;
    newGraphDialog = null;
    newProjectDialog = false;
    graphNodeDialog = null;
    editNodeDialog = null;
    settingsOpen = false;
    contextMenu = null;
    openTabs = [];
    graphDirtyByPath = {};
    overlayStacks = {};
    editorTabs = [];
    graphVariablesView = null;
    graphVariablesActions = null;
    nodeTestsRunning = false;
    nodeTestsResult = null;
    nodeTestsError = null;
    nodeTestsFor = null;
    collapsed = {};
    try {
      const model = await fetchProjectModel(root);
      project = model;
      recentProjects = addRecentProject(recentProjects, model.root);
      writeRecentProjects(recentProjects);
      void refreshBackendStatus();
    } catch (error) {
      project = null;
      projectError = error instanceof Error ? error.message : String(error);
    } finally {
      busy = false;
    }
  }

  async function refreshProjectPreservingView(): Promise<void> {
    if (!project) return;
    const previousNode = selectedNode;
    const model = await fetchProjectModel(project.root);
    project = model;
    if (previousNode && previousNode.kind !== "builtin") {
      const updated = model.nodes.find(
        (node) =>
          node.name === previousNode.name && node.catalogPath === previousNode.catalogPath,
      );
      if (updated) selectedNode = updated;
    }
  }

  function showAppToast(message: string): void {
    appToast = message;
    if (appToastTimer) clearTimeout(appToastTimer);
    appToastTimer = setTimeout(() => {
      appToast = null;
      appToastTimer = null;
    }, 4200);
  }

  function promptConfirm(message: string): Promise<boolean> {
    confirmMessage = message;
    return new Promise((resolve) => {
      pendingConfirmResolve = resolve;
    });
  }

  async function openTextFile(relativePath: string): Promise<void> {
    if (!project) return;
    contextMenu = null;
    settingsOpen = false;
    selectedNode = null;
    selectedDirectory = parentDirectory(relativePath);
    if (openTabs.some((tab) => tab.path === relativePath)) {
      activateTab(relativePath);
      return;
    }
    openTabs = addOpenTab(openTabs, relativePath);
    editorTabs = [
      ...editorTabs,
      { ...createEditorTab(relativePath), loading: true },
    ];
    selectedFile = relativePath;
    try {
      const content = await readTextFile(project.root, relativePath);
      editorTabs = updateTab(editorTabs, relativePath, {
        content,
        savedContent: content,
        loading: false,
        error: null,
      });
    } catch (error) {
      const message = error instanceof Error ? error.message : String(error);
      editorTabs = updateTab(editorTabs, relativePath, {
        loading: false,
        error: message,
      });
      showAppToast(`Could not open '${relativePath}': ${message}`);
    }
  }

  function updateEditorTabContent(relativePath: string, value: string): void {
    editorTabs = updateTab(editorTabs, relativePath, {
      content: value,
      error: null,
    });
  }

  async function saveEditorTab(relativePath: string): Promise<void> {
    if (!project) return;
    const tab = editorTabs.find((candidate) => candidate.path === relativePath);
    if (!tab || tab.loading || tab.saving) return;
    if (!isTabDirty(tab)) return;
    editorTabs = updateTab(editorTabs, relativePath, {
      saving: true,
      error: null,
    });
    try {
      await writeTextFile(project.root, relativePath, tab.content);
      editorTabs = updateTab(editorTabs, relativePath, {
        savedContent: tab.content,
        saving: false,
        error: null,
      });
      try {
        await refreshProjectPreservingView();
      } catch (error) {
        showAppToast(
          `Saved '${relativePath}', but rescanning the project failed: ${
            error instanceof Error ? error.message : String(error)
          }`,
        );
      }
    } catch (error) {
      const message = error instanceof Error ? error.message : String(error);
      editorTabs = updateTab(editorTabs, relativePath, {
        saving: false,
        error: message,
      });
      showAppToast(`Could not save '${relativePath}': ${message}`);
    }
  }

  async function reloadEditorTab(relativePath: string): Promise<void> {
    if (!project) return;
    const tab = editorTabs.find((candidate) => candidate.path === relativePath);
    if (!tab) return;
    if (
      isTabDirty(tab) &&
      !(await promptConfirm(
        `Discard unsaved changes to '${relativePath}' and reload from disk?`,
      ))
    ) {
      return;
    }
    editorTabs = updateTab(editorTabs, relativePath, {
      loading: true,
      error: null,
    });
    try {
      const content = await readTextFile(project.root, relativePath);
      editorTabs = updateTab(editorTabs, relativePath, {
        content,
        savedContent: content,
        loading: false,
        error: null,
      });
    } catch (error) {
      const message = error instanceof Error ? error.message : String(error);
      editorTabs = updateTab(editorTabs, relativePath, {
        loading: false,
        error: message,
      });
      showAppToast(`Could not reload '${relativePath}': ${message}`);
    }
  }

  function activateTab(path: string): void {
    const tab = openTabs.find((candidate) => candidate.path === path);
    if (!tab) return;
    contextMenu = null;
    settingsOpen = false;
    selectedNode = null;
    selectedDirectory = parentDirectory(path);
    selectedFile = path;
  }

  function isGraphDirty(path: string): boolean {
    return Boolean(graphDirtyByPath[path]);
  }

  function setGraphTabDirty(path: string, dirty: boolean): void {
    if (Boolean(graphDirtyByPath[path]) === dirty) return;
    graphDirtyByPath = { ...graphDirtyByPath, [path]: dirty };
  }

  function isOpenTabDirty(tab: OpenTab): boolean {
    if (tab.kind === "graph") return isGraphDirty(tab.path);
    const editorTab = editorTabs.find((candidate) => candidate.path === tab.path);
    return editorTab ? isTabDirty(editorTab) : false;
  }

  function dirtyGraphPathsForTab(rootPath: string): string[] {
    const paths: string[] = [];
    if (isGraphDirty(rootPath)) paths.push(rootPath);
    const state = overlayStacks[rootPath];
    if (state) {
      for (const entry of state.entries) {
        if (isGraphDirty(entry.graphPath) && !paths.includes(entry.graphPath)) {
          paths.push(entry.graphPath);
        }
      }
    }
    return paths;
  }

  function focusExistingGraphEditor(targetGraphPath: string): boolean {
    if (
      openTabs.some(
        (tab) => tab.kind === "graph" && tab.path === targetGraphPath,
      )
    ) {
      activateTab(targetGraphPath);
      return true;
    }
    for (const [rootPath, state] of Object.entries(overlayStacks)) {
      const index = findOverlayIndex(state, targetGraphPath);
      if (index >= 0) {
        activateTab(rootPath);
        setOverlayActive(rootPath, index);
        return true;
      }
    }
    return false;
  }

  function setOverlayActive(rootPath: string, index: number): void {
    const state = overlayStacks[rootPath];
    if (!state) return;
    const next = setOverlayActiveIndex(state, index);
    if (next === state) return;
    overlayStacks = { ...overlayStacks, [rootPath]: next };
  }

  async function openGraphInPlace(
    rootPath: string,
    targetGraphPath: string,
    nodeId: string,
    nodeName: string,
    sourceGraphPath: string,
  ): Promise<void> {
    if (!project) return;
    if (
      !project.entries.some(
        (entry) =>
          entry.kind === "file" && entry.relativePath === targetGraphPath,
      )
    ) {
      showAppToast(`Graph file '${targetGraphPath}' is not in the project.`);
      return;
    }
    if (focusExistingGraphEditor(targetGraphPath)) return;
    const state = overlayStacks[rootPath] ?? EMPTY_OVERLAY_STATE;
    const sourceIndex =
      sourceGraphPath === rootPath
        ? -1
        : findOverlayIndex(state, sourceGraphPath);
    if (sourceGraphPath !== rootPath && sourceIndex < 0) return;
    const truncateFrom = sourceIndex + 1;
    if (truncateFrom < state.entries.length) {
      const deeper = state.entries.slice(truncateFrom);
      const dirtyDeeper = deeper
        .filter((entry) => isGraphDirty(entry.graphPath))
        .map((entry) => entry.graphPath);
      if (dirtyDeeper.length > 0) {
        const ok = await promptConfirm(
          `Opening '${targetGraphPath}' will close unsaved nested graph${
            dirtyDeeper.length === 1 ? "" : "s"
          } ${dirtyDeeper.map((path) => `'${path}'`).join(", ")}. Discard them?`,
        );
        if (!ok) return;
      }
      const nextDirty = { ...graphDirtyByPath };
      for (const entry of deeper) delete nextDirty[entry.graphPath];
      graphDirtyByPath = nextDirty;
    }
    const baseState: GraphOverlayState = {
      entries: state.entries.slice(0, truncateFrom),
      activeIndex: sourceIndex,
    };
    overlayStacks = {
      ...overlayStacks,
      [rootPath]: pushOverlay(baseState, {
        graphPath: targetGraphPath,
        nodeId,
        nodeName,
      }),
    };
  }

  async function closeOverlayLevel(rootPath: string, index: number): Promise<void> {
    const state = overlayStacks[rootPath];
    if (!state || index < 0 || index >= state.entries.length) return;
    const closing = state.entries.slice(index);
    const dirty = closing
      .filter((entry) => isGraphDirty(entry.graphPath))
      .map((entry) => entry.graphPath);
    if (dirty.length > 0) {
      const ok = await promptConfirm(
        dirty.length === 1
          ? `You have unsaved changes to '${dirty[0]}'. Discard them?`
          : `You have unsaved changes to ${dirty.map((path) => `'${path}'`).join(", ")}. Discard them?`,
      );
      if (!ok) return;
    }
    const nextState = closeOverlayFrom(state, index);
    const nextStacks = { ...overlayStacks };
    if (nextState.entries.length === 0) delete nextStacks[rootPath];
    else nextStacks[rootPath] = nextState;
    overlayStacks = nextStacks;
    const nextDirty = { ...graphDirtyByPath };
    for (const entry of closing) delete nextDirty[entry.graphPath];
    graphDirtyByPath = nextDirty;
  }

  async function saveDirtyGraphs(paths: string[]): Promise<boolean> {
    for (const path of paths) {
      const save = graphSaveActions.get(path);
      if (!save) {
        showAppToast(`Cannot save '${path}': its editor is not open.`);
        return false;
      }
      const ok = await save();
      if (!ok) return false;
    }
    return true;
  }

  function promptRunWarning(
    dirtyPaths: string[],
  ): Promise<{ proceed: boolean; dontShowAgain: boolean }> {
    runWarning = {
      message: `Running this graph requires saving the unsaved work on ${dirtyPaths.join(", ")}. Save and proceed?`,
      dirtyPaths,
      dontShowAgain: false,
    };
    return new Promise((resolve) => {
      pendingRunWarningResolve = resolve;
    });
  }

  function resolveRunWarning(proceed: boolean): void {
    const resolve = pendingRunWarningResolve;
    const dontShowAgain = runWarning?.dontShowAgain ?? false;
    pendingRunWarningResolve = null;
    runWarning = null;
    resolve?.({ proceed, dontShowAgain });
  }

  async function runGraphInTerminal(graphPath: string): Promise<void> {
    if (!project) return;
    terminalOpen = true;
    await tick();
    const panel = terminalPanel;
    if (!panel) throw new Error("Terminal panel is not ready.");
    try {
      await panel.runGraph(project.root, graphPath);
    } catch (error) {
      const message = error instanceof Error ? error.message : String(error);
      showAppToast(`Could not run '${graphPath}' in terminal: ${message}`);
      throw error;
    }
  }

  function toggleTerminal(): void {
    terminalOpen = !terminalOpen;
  }

  function handleTerminalShortcut(event: KeyboardEvent): void {
    if (
      event.altKey ||
      !(event.ctrlKey || event.metaKey) ||
      event.key !== "`" ||
      runWarning ||
      confirmMessage ||
      createDialog ||
      newGraphDialog ||
      newProjectDialog ||
      graphNodeDialog ||
      editNodeDialog
    ) {
      return;
    }
    event.preventDefault();
    event.stopPropagation();
    if (event.shiftKey) {
      terminalOpen = true;
      void tick().then(async () => {
        try {
          await terminalPanel?.openShell();
        } catch (error) {
          showAppToast(
            `Could not open terminal: ${error instanceof Error ? error.message : String(error)}`,
          );
        }
      });
    } else {
      terminalOpen = !terminalOpen;
    }
  }

  async function prepareRunForGraph(
    rootPath: string,
    graphPath: string,
  ): Promise<boolean> {
    const state = overlayStacks[rootPath];
    if (!state || state.entries.length === 0) return true;
    const dirtyPaths = dirtyOverlayDescendants(
      state,
      graphPath,
      graphDirtyByPath,
    );
    if (dirtyPaths.length === 0) return true;
    if (!skipDirtyOverlayRunWarning) {
      const result = await promptRunWarning(dirtyPaths);
      if (!result.proceed) return false;
      if (result.dontShowAgain) {
        skipDirtyOverlayRunWarning = true;
        writeSkipDirtyOverlayRunWarning(true);
      }
    }
    return saveDirtyGraphs(dirtyPaths);
  }

  async function closeTab(relativePath: string): Promise<void> {
    const tab = openTabs.find((candidate) => candidate.path === relativePath);
    if (!tab) return;
    if (tab.kind === "graph") {
      const dirty = dirtyGraphPathsForTab(relativePath);
      if (dirty.length > 0) {
        const ok = await promptConfirm(
          dirty.length === 1
            ? `You have unsaved changes to '${dirty[0]}'. Discard them?`
            : `You have unsaved changes to ${dirty.map((path) => `'${path}'`).join(", ")}. Discard them?`,
        );
        if (!ok) return;
      }
    } else {
      const editorTab = editorTabs.find((candidate) => candidate.path === relativePath);
      if (
        editorTab &&
        isTabDirty(editorTab) &&
        !(await promptConfirm(
          `Discard unsaved changes to '${relativePath}' and close the tab?`,
        ))
      ) {
        return;
      }
    }
    const nextActive = neighborOpenTabAfterClose(openTabs, relativePath, selectedFile);
    openTabs = removeOpenTab(openTabs, relativePath);
    if (tab.kind === "text") {
      editorTabs = eraseTab(editorTabs, relativePath);
    } else {
      const nextDirty = { ...graphDirtyByPath };
      delete nextDirty[relativePath];
      const state = overlayStacks[relativePath];
      if (state) {
        for (const entry of state.entries) delete nextDirty[entry.graphPath];
      }
      graphDirtyByPath = nextDirty;
      if (overlayStacks[relativePath]) {
        const nextStacks = { ...overlayStacks };
        delete nextStacks[relativePath];
        overlayStacks = nextStacks;
      }
    }
    if (selectedFile === relativePath) {
      if (nextActive) {
        activateTab(nextActive);
      } else {
        selectedFile = null;
        selectedNode = null;
      }
    }
  }

  function openEditNodeDialog(node: NodeDefinition): void {
    contextMenu = null;
    menuOpen = false;
    editNodeDialog = { definition: node };
  }

  async function openNodeScript(node: NodeDefinition): Promise<void> {
    contextMenu = null;
    if (!node.script) {
      showAppToast(`Node '${node.name}' has no script file.`);
      return;
    }
    await openTextFile(node.script);
  }

  function openNodeScriptInNewTab(node: NodeDefinition): void {
    void openNodeScript(node);
  }

  function openNodeGraphInNewTab(graphPath: string): void {
    void selectFile(graphPath);
  }

  async function openNodeTests(node: NodeDefinition): Promise<void> {
    contextMenu = null;
    const path = testsPathForDefinition(node);
    if (!path) {
      showAppToast(`Node '${node.name}' has no tests file.`);
      return;
    }
    if (
      !project?.entries.some(
        (entry) => entry.kind === "file" && entry.relativePath === path,
      )
    ) {
      showAppToast(`No tests file '${path}' exists yet.`);
      return;
    }
    await openTextFile(path);
  }

  async function openNodeContractFile(node: NodeDefinition): Promise<void> {
    contextMenu = null;
    const path = node.fragmentPath ?? node.catalogPath;
    if (!path) {
      showAppToast(`Node '${node.name}' has no catalog file.`);
      return;
    }
    await openTextFile(path);
  }

  async function copyNodeName(node: NodeDefinition): Promise<void> {
    contextMenu = null;
    try {
      await navigator.clipboard.writeText(node.name);
      showAppToast(`Copied node name '${node.name}'`);
    } catch (error) {
      showAppToast(
        `Could not copy node name: ${error instanceof Error ? error.message : String(error)}`,
      );
    }
  }

  async function runSelectedNodeTests(node: NodeDefinition): Promise<void> {
    if (!project || node.kind === "builtin" || nodeTestsRunning) return;
    nodeTestsRunning = true;
    nodeTestsResult = null;
    nodeTestsError = null;
    nodeTestsFor = node.name;
    try {
      const result = await runNodeTests(project.root, [node.name]);
      if (nodeTestsFor === node.name) nodeTestsResult = result;
    } catch (error) {
      if (nodeTestsFor === node.name) {
        nodeTestsError = error instanceof Error ? error.message : String(error);
      }
    } finally {
      if (nodeTestsFor === node.name) nodeTestsRunning = false;
    }
  }

  async function runNodeTestsFromTree(node: NodeDefinition): Promise<void> {
    contextMenu = null;
    if (node.kind === "builtin") return;
    if (selectedNode !== node) await selectNode(node);
    if (selectedNode !== node) return;
    void runSelectedNodeTests(node);
  }

  async function handleNodeContractSaved(result: SavedNodeContract): Promise<void> {
    try {
      await refreshProjectPreservingView();
    } catch (error) {
      showAppToast(
        `Saved contract for '${result.nodeName}', but rescanning the project failed: ${
          error instanceof Error ? error.message : String(error)
        }`,
      );
      return;
    }
    showAppToast(`Saved contract for '${result.nodeName}'`);
  }

  async function handleNodeAgentStarted(result: EditedNodeWithAgent): Promise<void> {
    try {
      await refreshProjectPreservingView();
    } catch (error) {
      showAppToast(
        `Saved contract for '${result.nodeName}', but rescanning the project failed: ${
          error instanceof Error ? error.message : String(error)
        }`,
      );
    }
    if (result.sessionError) {
      showAppToast(
        `Saved contract for '${result.nodeName}', but starting the OpenCode session failed: ${result.sessionError}`,
      );
    } else if (result.session) {
      if (result.autonomous) {
        startAutonomousBuild(result);
      } else {
        showAppToast(
          `Saved contract for '${result.nodeName}' and opened OpenCode session "${result.session.title}"`,
        );
      }
    }
  }

  async function refreshBackendStatus(): Promise<void> {
    try {
      backend = await backendStatus();
    } catch (error) {
      backend = {
        ok: false,
        pythonVersion: null,
        interpreter: null,
        backendPath: null,
        message: error instanceof Error ? error.message : String(error),
      };
    }
  }

  onMount(() => {
    recentProjects = readRecentProjects();
    keybindings = readKeybindings();
    edgeStyle = readEdgeStyle();
    overlayInset = readOverlayInset();
    const appearance = initializeTheme();
    theme = appearance.theme;
    themeMode = appearance.mode;
    skipDirtyOverlayRunWarning = readSkipDirtyOverlayRunWarning();
    window.addEventListener("keydown", handleTerminalShortcut, { capture: true });
    void refreshBackendStatus();
  });

  onDestroy(() => {
    window.removeEventListener("keydown", handleTerminalShortcut, { capture: true });
    if (appToastTimer) clearTimeout(appToastTimer);
  });

  function openCreateNodeDialog(
    directory: string,
    pending: { callback: (definition: NodeDefinition) => void } | null = null,
  ): void {
    menuOpen = false;
    contextMenu = null;
    selectedDirectory = directory;
    pendingCanvasInsert = pending;
    createDialog = { directory };
  }

  function openCreateNodeForCanvas(
    directory: string,
    _position: { x: number; y: number },
    onCreated: (definition: NodeDefinition) => void,
  ): void {
    openCreateNodeDialog(directory, { callback: onCreated });
  }

  function consumePendingCanvasInsert(
    nodeName: string,
    catalogPath: string | null,
  ): void {
    const pending = pendingCanvasInsert;
    if (!pending) return;
    pendingCanvasInsert = null;
    const definition = project?.nodes.find(
      (node) => node.name === nodeName && node.catalogPath === catalogPath,
    );
    if (definition) {
      pending.callback(definition);
    } else {
      showAppToast(`Created node '${nodeName}', but could not insert it on the graph.`);
    }
  }

  function openSettings(): void {
    menuOpen = false;
    contextMenu = null;
    settingsOpen = true;
  }

  function closeSettings(): void {
    settingsOpen = false;
  }

  function openNewGraphDialog(directory: string): void {
    menuOpen = false;
    contextMenu = null;
    selectedDirectory = directory;
    newGraphDialog = { directory };
  }

  function openUseAsGraphNode(graphPath: string): void {
    menuOpen = false;
    contextMenu = null;
    graphNodeDialog = { graphPath };
  }

  function openUseAsGraphNodeFromTree(graphPath: string): void {
    if (isGraphDirty(graphPath)) {
      showAppToast("Save the graph before using it as a node.");
      contextMenu = null;
      return;
    }
    openUseAsGraphNode(graphPath);
  }

  function openDirectoryContextMenu(event: MouseEvent, directory: string): void {
    event.preventDefault();
    selectedDirectory = directory;
    contextMenu = {
      x: Math.min(event.clientX, window.innerWidth - 190),
      y: Math.min(event.clientY, window.innerHeight - 80),
      directory,
    };
  }

  function openGraphFileContextMenu(event: MouseEvent, graphPath: string): void {
    event.preventDefault();
    const directory = parentDirectory(graphPath);
    selectedDirectory = directory;
    contextMenu = {
      x: Math.min(event.clientX, window.innerWidth - 210),
      y: Math.min(event.clientY, window.innerHeight - 60),
      directory,
      graphPath,
    };
  }

  function openNodeContextMenu(event: MouseEvent, node: NodeDefinition): void {
    event.preventDefault();
    selectedDirectory = node.directory;
    contextMenu = {
      x: Math.min(event.clientX, window.innerWidth - 230),
      y: Math.min(event.clientY, window.innerHeight - 260),
      directory: node.directory,
      node,
    };
  }

  function handleWindowClick(): void {
    if (contextMenu) contextMenu = null;
  }

  function handleGlobalKeydown(event: KeyboardEvent): void {
    if (runWarning) {
      if (event.key === "Escape") {
        event.preventDefault();
        resolveRunWarning(false);
      }
      return;
    }
    if (confirmMessage) {
      if (event.key === "Escape") {
        event.preventDefault();
        resolveConfirm(false);
      }
      return;
    }
    if (createDialog || newGraphDialog || graphNodeDialog || editNodeDialog) return;
    if (event.key === "Escape") {
      if (settingsOpen) {
        settingsOpen = false;
        return;
      }
      if (contextMenu || menuOpen) {
        contextMenu = null;
        menuOpen = false;
      }
      return;
    }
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
    if (settingsOpen) return;
    if (
      activeTab &&
      (event.ctrlKey || event.metaKey) &&
      event.key.toLowerCase() === "s"
    ) {
      event.preventDefault();
      void saveEditorTab(activeTab.path);
      return;
    }
    if (
      eventMatchesBinding(event, keybindings.newCatalogNode) &&
      project &&
      selectedDirectory !== null
    ) {
      event.preventDefault();
      openCreateNodeDialog(selectedDirectory);
      return;
    }
    if (
      eventMatchesBinding(event, keybindings.newGraph) &&
      project &&
      selectedDirectory !== null
    ) {
      event.preventDefault();
      openNewGraphDialog(selectedDirectory);
      return;
    }
    if (event.ctrlKey || event.metaKey || event.altKey) return;
  }

  async function handleGraphCreated(result: CreatedGraph): Promise<void> {
    try {
      await refreshProjectPreservingView();
    } catch (error) {
      showAppToast(
        `Created graph '${result.relativePath}', but rescanning the project failed: ${
          error instanceof Error ? error.message : String(error)
        }`,
      );
      return;
    }
    selectedDirectory = result.directory;
    selectedNode = null;
    if (!openTabs.some((tab) => tab.path === result.relativePath)) {
      openTabs = addOpenTab(openTabs, result.relativePath);
    }
    selectedFile = result.relativePath;
    showAppToast(`Created '${result.relativePath}'`);
  }

  async function handleGraphNodeCreated(result: CreatedGraphNode): Promise<void> {
    try {
      await refreshProjectPreservingView();
    } catch (error) {
      showAppToast(
        `Created graph node '${result.nodeName}', but rescanning the project failed: ${
          error instanceof Error ? error.message : String(error)
        }`,
      );
      return;
    }
    selectedDirectory = result.directory;
    showAppToast(`Created graph node '${result.nodeName}' in ${result.catalogPath}`);
  }

  async function handleNodeCreated(result: CreatedBaseNode): Promise<void> {
    try {
      await refreshProjectPreservingView();
    } catch (error) {
      showAppToast(
        `Created node '${result.nodeName}', but rescanning the project failed: ${
          error instanceof Error ? error.message : String(error)
        }`,
      );
    }
    selectedDirectory = result.directory;
    if (project && !selectedFile) {
      const created = project.nodes.find(
        (node) =>
          node.name === result.nodeName && node.catalogPath === result.catalogPath,
      );
      if (created) {
        selectedNode = created;
      }
    }
    if (!project) return;
    consumePendingCanvasInsert(result.nodeName, result.catalogPath);
    try {
      await openInDefaultEditor(project.root, result.scriptPath);
      showAppToast(`Created node '${result.nodeName}'; opened ${result.scriptPath}`);
    } catch (error) {
      showAppToast(
        `Created node '${result.nodeName}'. Could not open editor: ${
          error instanceof Error ? error.message : String(error)
        }`,
      );
    }
  }

  function startAutonomousBuild(result: {
    nodeName: string;
    session: { sessionId: string } | null;
  }): void {
    const session = result.session;
    if (!session) return;
    const connection = readOpenCodeConnection();
    if (!connection) {
      showAppToast(
        `Node ${result.nodeName} build could not start: OpenCode connection is not configured.`,
      );
      return;
    }
    const projectRoot = project?.root ?? null;
    buildStatus = { nodeName: result.nodeName, sessionId: session.sessionId };
    const finish = async (
      message: string,
    ): Promise<void> => {
      if (projectRoot && project?.root === projectRoot) {
        try {
          await refreshProjectPreservingView();
        } catch {
          // Keep the build notification even if rescanning fails.
        }
      }
      if (buildStatus?.sessionId === session.sessionId) {
        buildStatus = null;
      }
      showAppToast(message);
    };
    void waitOpenCodeSession(connection, session.sessionId)
      .then(async (waitResult) => {
        if (waitResult.ok) {
          await finish(`Node ${result.nodeName} built!`);
        } else {
          await finish(
            `Node ${result.nodeName} build failed: ${
              waitResult.message ??
              (waitResult.outcome
                ? `session ended with outcome '${waitResult.outcome}'`
                : "OpenCode session did not succeed.")
            }`,
          );
        }
      })
      .catch(async (error) => {
        await finish(
          `Node ${result.nodeName} build failed: ${
            error instanceof Error ? error.message : String(error)
          }`,
        );
      });
  }

  async function handleAgentNodeCreated(result: CreatedAgentNode): Promise<void> {
    try {
      await refreshProjectPreservingView();
    } catch (error) {
      showAppToast(
        `Created node '${result.nodeName}', but rescanning the project failed: ${
          error instanceof Error ? error.message : String(error)
        }`,
      );
      return;
    }
    selectedDirectory = result.directory;
    if (project && !selectedFile) {
      const created = project.nodes.find(
        (node) =>
          node.name === result.nodeName && node.catalogPath === result.catalogPath,
      );
      if (created) {
        selectedNode = created;
      }
    }
    consumePendingCanvasInsert(result.nodeName, result.catalogPath);
    if (result.sessionError) {
      showAppToast(
        `Created node files for '${result.nodeName}', but starting the OpenCode session failed: ${result.sessionError}`,
      );
    } else if (result.session) {
      if (result.autonomous) {
        startAutonomousBuild(result);
      } else {
        const fragmentNote = result.fragmentPath
          ? ` (fragment ${result.fragmentPath} will merge on first compilation)`
          : "";
        showAppToast(
          `Scaffolded node '${result.nodeName}'${fragmentNote} and opened OpenCode session "${result.session.title}"`,
        );
      }
    }
  }

  async function canLeaveCurrentProject(): Promise<boolean> {
    const dirtyGraphs = [
      ...new Set(
        openTabs
          .filter((tab) => tab.kind === "graph")
          .flatMap((tab) => dirtyGraphPathsForTab(tab.path)),
      ),
    ];
    const dirtyText = editorTabs.some(isTabDirty);
    if (dirtyGraphs.length === 0 && !dirtyText) return true;
    if (dirtyGraphs.length > 0 && dirtyText) {
      return promptConfirm(
        "You have unsaved graph and editor changes. Discard them?",
      );
    }
    if (dirtyGraphs.length > 0) {
      return promptConfirm(
        dirtyGraphs.length === 1
          ? `You have unsaved changes to '${dirtyGraphs[0]}'. Discard them?`
          : "You have unsaved graph changes. Discard them?",
      );
    }
    return promptConfirm("You have unsaved editor changes. Discard them?");
  }

  async function openNewProjectDialog(): Promise<void> {
    menuOpen = false;
    if (busy || !(await canLeaveCurrentProject())) return;
    projectError = null;
    newProjectDialog = true;
  }

  async function handleNewProjectCreated(root: string): Promise<void> {
    await loadProject(root);
  }

  async function openProject(): Promise<void> {
    menuOpen = false;
    if (busy || !(await canLeaveCurrentProject())) return;
    projectError = null;
    try {
      const selected = await open({
        directory: true,
        multiple: false,
        title: "Open Saber Project",
      });
      if (!selected || Array.isArray(selected)) return;
      await loadProject(selected as string);
    } catch (error) {
      projectError = `Cannot open project dialog: ${String(error)}`;
    }
  }

  async function openRecentProject(root: string): Promise<void> {
    menuOpen = false;
    if (busy || !(await canLeaveCurrentProject())) return;
    await loadProject(root);
  }

  function clearRecentProjects(): void {
    recentProjects = [];
    writeRecentProjects(recentProjects);
  }

  async function reloadProject(): Promise<void> {
    menuOpen = false;
    if (busy || !(await canLeaveCurrentProject())) return;
    if (project) await loadProject(project.root);
  }

  function toggleDirectory(key: string): void {
    collapsed = { ...collapsed, [key]: !collapsed[key] };
  }

  function confirmDiscardGraphChanges(path: string): Promise<boolean> {
    if (!isGraphDirty(path)) return Promise.resolve(true);
    return promptConfirm(`You have unsaved changes to '${path}'. Discard them?`);
  }

  function resolveConfirm(ok: boolean): void {
    const resolve = pendingConfirmResolve;
    pendingConfirmResolve = null;
    confirmMessage = null;
    resolve?.(ok);
  }

  function selectDirectory(directory: string): void {
    selectedDirectory = directory;
    contextMenu = null;
    settingsOpen = false;
  }

  async function selectNode(node: NodeDefinition): Promise<void> {
    settingsOpen = false;
    contextMenu = null;
    selectedNode = node;
    selectedFile = null;
    nodeTestsRunning = false;
    nodeTestsResult = null;
    nodeTestsError = null;
    nodeTestsFor = null;
    if (node.kind !== "builtin") selectedDirectory = node.directory;
  }

  async function selectFile(relativePath: string): Promise<void> {
    if (relativePath.endsWith(".excalidraw")) {
      if (selectedFile === relativePath) return;
      settingsOpen = false;
      contextMenu = null;
      selectedNode = null;
      selectedDirectory = parentDirectory(relativePath);
      if (focusExistingGraphEditor(relativePath)) return;
      openTabs = addOpenTab(openTabs, relativePath);
      selectedFile = relativePath;
      return;
    }
    if (selectedFile === relativePath) return;
    await openTextFile(relativePath);
  }

  function severityClass(node: NodeDefinition): string {
    const severity = getHighestSeverity(node.issues);
    return severity ? `severity-${severity}` : "";
  }

  function issueTooltip(node: NodeDefinition): string {
    return node.issues.map((issue) => `${issue.severity.toUpperCase()}: ${issue.message}`).join("\n");
  }

  function displayPath(path: string | null): string {
    return path && path.length > 0 ? path : "(project root)";
  }

  function formatPin(pin: { name: string; type: string }): string {
    return `${pin.name}: ${pin.type}`;
  }

  function fileIconName(name: string): string {
    if (name.endsWith(".excalidraw")) return "account_tree";
    if (name.endsWith(".saber")) return "menu_book";
    if (name.endsWith(".vars")) return "data_object";
    if (name.endsWith(".signals")) return "sensors";
    if (name.endsWith(".tests")) return "checklist";
    if (name.endsWith(".py") || name.endsWith(".rs") || name.endsWith(".ts") || name.endsWith(".js")) return "code";
    if (name.endsWith(".md")) return "article";
    if (name.endsWith(".json") || name.endsWith(".toml") || name.endsWith(".yaml") || name.endsWith(".yml")) return "data_object";
    if (name.endsWith(".proto")) return "schema";
    return "description";
  }
</script>

<svelte:window onclick={handleWindowClick} onkeydown={handleGlobalKeydown} />

<div class="app">
  <header class="menubar">
    <div class="brand">
      <Icon name="auto_awesome" size={18} />
      <span>Saber</span>
    </div>
    <div class="menu-wrap">
      <button class="menu-button" onclick={() => (menuOpen = !menuOpen)}>
        <Icon name="folder_open" size={16} />
        File
      </button>
      {#if menuOpen}
        <div class="menu-dropdown">
          <button onclick={() => void openNewProjectDialog()} disabled={busy}>
            <Icon name="create_new_folder" size={16} />
            New Project…
          </button>
          <button onclick={openProject} disabled={busy}>
            <Icon name="folder_open" size={16} />
            Open Project…
          </button>
          <div class="menu-divider"></div>
          <div class="menu-section-label">Recent Projects</div>
          {#if recentProjects.length === 0}
            <div class="menu-recent-empty">No recent projects</div>
          {:else}
            {#each recentProjects as root (root)}
              <button
                class="menu-recent-item"
                onclick={() => void openRecentProject(root)}
                title={root}
                disabled={busy}
              >
                <span class="menu-recent-name">{projectDisplayName(root)}</span>
                <span class="menu-recent-path">{root}</span>
              </button>
            {/each}
            <div class="menu-divider"></div>
            <button class="menu-clear-recent" onclick={clearRecentProjects}>
              <Icon name="delete_sweep" size={15} />
              Clear Recent Projects
            </button>
          {/if}
          <div class="menu-divider"></div>
          <button
            onclick={() => {
              if (selectedDirectory !== null) openNewGraphDialog(selectedDirectory);
            }}
            disabled={!project || selectedDirectory === null}
          >
            <Icon name="add_chart" size={16} />
            New Graph… <span class="menu-shortcut">G</span>
          </button>
          <button
            onclick={() => {
              if (selectedDirectory !== null) openCreateNodeDialog(selectedDirectory);
            }}
            disabled={!project || selectedDirectory === null}
          >
            <Icon name="add_box" size={16} />
            New Node… <span class="menu-shortcut">N</span>
          </button>
          <button onclick={openSettings}>
            <Icon name="settings" size={16} />
            Settings…
          </button>
          <button onclick={reloadProject} disabled={!project || busy}>
            <Icon name="refresh" size={16} />
            Reload Project
          </button>
        </div>
      {/if}
    </div>
    {#if project}
      <div class="project-path" title={project.root}>{project.root}</div>
      {#if projectIssueCount > 0}
        <span class="issue-count" title="Nodes or catalogs with issues">
          <Icon name="warning" size={13} />
          {projectIssueCount} issues
        </span>
      {/if}
    {/if}
    {#if busy}
      <span class="busy">Scanning…</span>
    {/if}
    <button
      class={`menubar-action-button ${terminalOpen ? "active" : ""}`}
      onclick={toggleTerminal}
      title="Toggle terminal (Ctrl+`)"
    >
      <Icon name="terminal" size={16} />
      Terminal
    </button>
    <button
      class={`menubar-action-button ${settingsOpen ? "active" : ""}`}
      onclick={() => (settingsOpen ? closeSettings() : openSettings())}
      title="Settings"
    >
      <Icon name="settings" size={16} />
      Settings
    </button>
    {#if backend?.ok}
      <span
        class="backend-pill"
        title={`${backend.interpreter ?? "python"}${backend.backendPath ? ` · ${backend.backendPath}` : ""}`}
      >
        {#if backend.pythonVersion}Python {backend.pythonVersion}{:else}Python ready{/if}
      </span>
    {:else if backend}
      <span class="backend-pill error" title={backend.message ?? "Python backend unavailable"}>
        backend unavailable
      </span>
    {/if}
  </header>
  {#if backend && !backend.ok}
    <div class="backend-banner" role="alert">
      <strong>Python backend unavailable.</strong>
      <span>{backend.message ?? "The Saber Foundry Python backend could not be found."}</span>
      <button onclick={() => void refreshBackendStatus()}>Retry</button>
    </div>
  {/if}

  <main class="workspace">
    <aside class="sidebar">
      {#if projectError}
        <div class="panel-error">{projectError}</div>
      {/if}

      {#if !project && !busy}
        <div class="empty-sidebar">
          <button class="primary-button" onclick={openProject}>
            <Icon name="folder_open" size={16} />
            Open Project
          </button>
          <button class="secondary-button" onclick={() => void openNewProjectDialog()}>
            <Icon name="create_new_folder" size={16} />
            New Project
          </button>
          <p>Choose a Saber project directory to scan its files and nodes, or create a new empty project folder.</p>
        </div>
      {/if}

      {#if project && tree}
        <div class="sidebar-actions">
          <span class="selected-directory" title={displayPath(selectedDirectory)}>
            New in: {displayPath(selectedDirectory)}
          </span>
          <div class="sidebar-action-buttons">
            <button
              class="small-action-button"
              onclick={() => {
                if (selectedDirectory !== null) openNewGraphDialog(selectedDirectory);
              }}
              disabled={selectedDirectory === null}
              title="Create a new empty graph in the selected directory (G)"
            >
              <Icon name="add_chart" size={14} />
              Graph
            </button>
            <button
              class="small-action-button"
              onclick={() => {
                if (selectedDirectory !== null) openCreateNodeDialog(selectedDirectory);
              }}
              disabled={selectedDirectory === null}
              title="Create a new base node in the selected directory (N)"
            >
              <Icon name="add_box" size={14} />
              Node
            </button>
          </div>
        </div>
        <div class="tree" role="tree">
          {#each rows as row (row.key)}
            {#if row.type === "directory"}
              <div
                class={`tree-row directory-row ${selectedDirectory === row.node.relativePath ? "selected" : ""}`}
                style={`padding-left:${10 + row.depth * 14}px`}
                role="treeitem"
                tabindex="-1"
                aria-selected={selectedDirectory === row.node.relativePath}
                aria-expanded={!row.collapsed}
                oncontextmenu={(event) => openDirectoryContextMenu(event, row.node.relativePath)}
              >
                <button
                  class="chevron-button"
                  onclick={() => toggleDirectory(row.node.relativePath || "__root__")}
                  aria-label={row.collapsed ? "Expand directory" : "Collapse directory"}
                >
                  <span class="chevron">
                    <Icon name={row.collapsed ? "chevron_right" : "expand_more"} size={16} />
                  </span>
                </button>
                <button
                  class="directory-select"
                  onclick={() => selectDirectory(row.node.relativePath)}
                  title={displayPath(row.node.relativePath || null)}
                >
                  <Icon
                    name={row.collapsed ? "folder" : "folder_open"}
                    size={16}
                    className="tree-icon folder"
                  />
                  <span class="row-label">{row.node.name}</span>
                </button>
              </div>
            {:else if row.type === "file"}
              <button
                class={`tree-row file-row ${selectedFile === row.file.relativePath ? "selected" : ""}`}
                style={`padding-left:${10 + row.depth * 14}px`}
                onclick={() => void selectFile(row.file.relativePath)}
                oncontextmenu={(event) => {
                  if (row.file.name.endsWith(".excalidraw")) {
                    openGraphFileContextMenu(event, row.file.relativePath);
                  }
                }}
                title={row.file.relativePath}
              >
                <Icon
                  name={fileIconName(row.file.name)}
                  size={16}
                  className="tree-icon"
                />
                <span class="row-label">{row.file.name}</span>
                {#if row.file.name === ".saber"}
                  <span class="file-badge">catalog</span>
                {:else if row.file.name === ".tests"}
                  <span class="file-badge">tests</span>
                {:else if row.file.name.endsWith(".excalidraw")}
                  <span class="file-badge graph">graph</span>
                {/if}
              </button>
            {:else if row.type === "label"}
              <div class="tree-label" style={`padding-left:${10 + row.depth * 14}px`}>{row.text}</div>
            {:else if row.type === "node"}
              <button
                class={`tree-row node-row ${severityClass(row.node)} ${selectedNode === row.node ? "selected" : ""}`}
                style={`padding-left:${10 + row.depth * 14}px`}
                onclick={() => void selectNode(row.node)}
                oncontextmenu={(event) => openNodeContextMenu(event, row.node)}
                title={row.node.issues.length ? issueTooltip(row.node) : `${row.node.name} (right-click for node actions)`}
              >
                <span class={`node-icon kind-${row.node.kind}`} aria-hidden="true">
                  <Icon
                    name={row.node.kind === "graph" ? "account_tree" : row.node.kind === "builtin" ? "extension" : "code"}
                    size={12}
                  />
                </span>
                <span class="row-label">{row.node.name}</span>
                {#if row.node.language}
                  <span class="language-badge">{row.node.language}</span>
                {/if}
                {#if row.node.fragmentPath}
                  <span class="language-badge" title={`Pending merge: ${row.node.fragmentPath}`}>pending</span>
                {/if}
                {#if getHighestSeverity(row.node.issues)}
                  <span class={`status-dot ${severityClass(row.node)}`}></span>
                {/if}
              </button>
            {:else if row.type === "issue"}
              <div
                class="tree-issue"
                style={`padding-left:${10 + row.depth * 14}px`}
                title={row.issue.message}
              >
                <Icon name="warning" size={13} />
                {row.issue.message}
              </div>
            {/if}
          {/each}
        </div>

        <div class="variables-panel">
          <div class="variables-header">
            <div class="tree-label">Variables</div>
            {#if graphVariablesActions}
              <button
                class="small-action-button"
                onclick={() => graphVariablesActions?.openDialog()}
                title="Manage graph variables (.vars)"
              >
                <Icon name="tune" size={13} />
                Manage
              </button>
            {/if}
          </div>
          {#if !selectedFile?.endsWith(".excalidraw")}
            <div class="variables-empty">Open a graph to view its variables.</div>
          {:else if !graphVariablesView}
            <div class="variables-empty">Loading variables…</div>
          {:else}
            {#if graphVariablesView.issues.length > 0}
              <div class="variables-issues">
                {graphVariablesView.issues.length} variable issue{graphVariablesView.issues.length === 1 ? "" : "s"}
              </div>
            {/if}
            <div class="variables-section">
              <div class="variables-section-title">Language specific</div>
              <div class="variables-subsection">
                <div class="variables-subsection-title">Python</div>
                {#if pythonVariables.length === 0}
                  <div class="variables-empty">None</div>
                {:else}
                  {#each pythonVariables as variable (variable.id)}
                    <button
                      class="tree-row variable-row"
                      onclick={() => graphVariablesActions?.openDialog()}
                      title={`${variable.name} (python, ${variable.type})`}
                    >
                      <span class="node-icon kind-variable" aria-hidden="true">
                        <Icon name="data_object" size={12} />
                      </span>
                      <span class="row-label">{variable.name}</span>
                      <span class="language-badge">{variable.type}</span>
                    </button>
                  {/each}
                {/if}
              </div>
              <div class="variables-subsection">
                <div class="variables-subsection-title">Rust</div>
                {#if rustVariables.length === 0}
                  <div class="variables-empty">None</div>
                {:else}
                  {#each rustVariables as variable (variable.id)}
                    <button
                      class="tree-row variable-row"
                      onclick={() => graphVariablesActions?.openDialog()}
                      title={`${variable.name} (rust, ${variable.declaredType ?? variable.type})`}
                    >
                      <span class="node-icon kind-variable" aria-hidden="true">
                        <Icon name="data_object" size={12} />
                      </span>
                      <span class="row-label">{variable.name}</span>
                      <span class="language-badge">{variable.declaredType ?? variable.type}</span>
                    </button>
                  {/each}
                {/if}
              </div>
            </div>
            <div class="variables-section">
              <div class="variables-section-title">Language agnostic</div>
              {#if agnosticVariables.length === 0}
                <div class="variables-empty">None</div>
              {:else}
                {#each agnosticVariables as variable (variable.id)}
                  <button
                    class="tree-row variable-row"
                    onclick={() => graphVariablesActions?.openDialog()}
                    title={`${variable.name} (${variable.type})`}
                  >
                    <span class="node-icon kind-variable" aria-hidden="true">V</span>
                    <span class="row-label">{variable.name}</span>
                    <span class="language-badge">{variable.type}</span>
                  </button>
                {/each}
              {/if}
            </div>
          {/if}
        </div>
      {/if}
    </aside>

    <div class="main-column">
    <section
      class={`main-pane ${selectedFile?.endsWith(".excalidraw") ? "graph-open" : ""} ${activeTab ? "editor-open" : ""} ${openTabs.length > 0 ? "has-tabs" : ""}`}
    >
      {#if openTabs.length > 0}
        <div class="editor-tabs" role="tablist" aria-label="Open files">
          {#each openTabs as tab (tab.path)}
            <div class={`editor-tab ${selectedFile === tab.path ? "active" : ""}`}>
              <button
                type="button"
                class="editor-tab-label"
                role="tab"
                aria-selected={selectedFile === tab.path}
                title={tab.path}
                onclick={() => activateTab(tab.path)}
              >
                {#if isOpenTabDirty(tab)}
                  <span class="editor-tab-dirty" aria-label="Unsaved changes"></span>
                {/if}
                <span class={`editor-tab-kind ${tab.kind}`} aria-hidden="true">
                  <Icon name={tab.kind === "graph" ? "account_tree" : "description"} size={12} />
                </span>
                {#if tab.kind === "graph" && (overlayStacks[tab.path]?.entries.length ?? 0) > 0}
                  <span class="editor-tab-overlay-badge" title="Nested graph overlay open">
                    <Icon name="subdirectory_arrow_right" size={14} />
                  </span>
                {/if}
                <span class="editor-tab-name">{tab.path.split("/").pop() ?? tab.path}</span>
                {#if parentDirectory(tab.path)}
                  <span class="editor-tab-dir">{parentDirectory(tab.path)}</span>
                {/if}
              </button>
              <button
                type="button"
                class="editor-tab-close"
                onclick={() => void closeTab(tab.path)}
                aria-label={`Close ${tab.path}`}
                title="Close tab"
              >
                <Icon name="close" size={14} />
              </button>
            </div>
          {/each}
        </div>
      {/if}
      {#if project}
        {#each graphTabs as tab (tab.path)}
          <div class={`graph-tab-panel ${selectedFile === tab.path ? "active" : ""}`}>
            <div class="graph-overlay-stage">
              <div class={`graph-editor-layer root ${overlayActiveIndexFor(tab.path) >= 0 ? "dimmed" : ""}`}>
                <GraphCanvas
                  {project}
                  {keybindings}
                  {edgeStyle}
                  graphPath={tab.path}
                  active={selectedFile === tab.path && overlayActiveIndexFor(tab.path) === -1}
                  onDirtyChange={(dirty) => setGraphTabDirty(tab.path, dirty)}
                  onUseAsGraphNode={openUseAsGraphNode}
                  onProjectChanged={refreshProjectPreservingView}
                  onCreateNodeRequested={openCreateNodeForCanvas}
                  onVariablesStateChange={handleVariablesStateChange}
                  onVariablesActions={handleVariablesActions}
                  onOpenNodeScriptInNewTab={openNodeScriptInNewTab}
                  onOpenNodeGraphInNewTab={openNodeGraphInNewTab}
                  onEditGraphInPlace={(graphPath, nodeId, nodeName) =>
                    void openGraphInPlace(tab.path, graphPath, nodeId, nodeName, tab.path)}
                  onPrepareRun={(graphPath) => prepareRunForGraph(tab.path, graphPath)}
                  onRunGraph={runGraphInTerminal}
                  onRegisterSaveAction={handleRegisterSaveAction}
                />
              </div>
              {#each overlayStateFor(tab.path).entries as entry, index (entry.graphPath)}
                <div
                  class={`graph-editor-layer overlay ${index === overlayActiveIndexFor(tab.path) ? "active" : ""} ${index < overlayActiveIndexFor(tab.path) ? "dimmed" : ""} ${index > overlayActiveIndexFor(tab.path) ? "hidden" : ""}`}
                  style={`inset:${overlayInset * (index + 1)}px;z-index:${index + 2};`}
                >
                  {#if index === overlayActiveIndexFor(tab.path)}
                    <div class="graph-overlay-header">
                      <div class="graph-overlay-breadcrumb">
                        <button
                          type="button"
                          class="graph-overlay-crumb"
                          onclick={() => setOverlayActive(tab.path, -1)}
                          title={tab.path}
                        >
                          {tab.path.split("/").pop() ?? tab.path}
                        </button>
                        {#each overlayStateFor(tab.path).entries.slice(0, index + 1) as crumb, crumbIndex (crumb.graphPath)}
                          <span class="graph-overlay-sep" aria-hidden="true">›</span>
                          <button
                            type="button"
                            class={`graph-overlay-crumb ${crumbIndex === index ? "current" : ""}`}
                            onclick={() => setOverlayActive(tab.path, crumbIndex)}
                            title={crumb.graphPath}
                          >
                            {crumb.nodeName}
                          </button>
                        {/each}
                      </div>
                      <div class="graph-overlay-actions">
                        <button
                          type="button"
                          class="secondary-button"
                          onclick={() => setOverlayActive(tab.path, index - 1)}
                        >
                          Back
                        </button>
                        <button
                          type="button"
                          class="secondary-button"
                          onclick={() => void closeOverlayLevel(tab.path, index)}
                        >
                          Close
                        </button>
                      </div>
                    </div>
                  {/if}
                  <GraphCanvas
                    {project}
                    {keybindings}
                    {edgeStyle}
                    graphPath={entry.graphPath}
                    active={selectedFile === tab.path && index === overlayActiveIndexFor(tab.path)}
                    onDirtyChange={(dirty) => setGraphTabDirty(entry.graphPath, dirty)}
                    onUseAsGraphNode={openUseAsGraphNode}
                    onProjectChanged={refreshProjectPreservingView}
                    onCreateNodeRequested={openCreateNodeForCanvas}
                    onVariablesStateChange={handleVariablesStateChange}
                    onVariablesActions={handleVariablesActions}
                    onOpenNodeScriptInNewTab={openNodeScriptInNewTab}
                    onOpenNodeGraphInNewTab={openNodeGraphInNewTab}
                    onEditGraphInPlace={(graphPath, nodeId, nodeName) =>
                      void openGraphInPlace(tab.path, graphPath, nodeId, nodeName, entry.graphPath)}
                    onPrepareRun={(graphPath) => prepareRunForGraph(tab.path, graphPath)}
                    onRunGraph={runGraphInTerminal}
                    onRegisterSaveAction={handleRegisterSaveAction}
                  />
                </div>
              {/each}
            </div>
          </div>
        {/each}
      {/if}
      {#if !(selectedFile && selectedFile.endsWith(".excalidraw") && project)}
      {#if selectedNode}
        <div class="details-card">
          <div class="details-heading">
            <h1>{selectedNode.name}</h1>
            <span class={`kind-pill kind-${selectedNode.kind}`}>{selectedNode.kind}</span>
            {#if getHighestSeverity(selectedNode.issues)}
              <span class={`severity-pill severity-${getHighestSeverity(selectedNode.issues)}`}>
                {getHighestSeverity(selectedNode.issues)}
              </span>
            {/if}
            {#if selectedNode.fragmentPath}
              <span class="pending-pill" title={`Pending merge: ${selectedNode.fragmentPath}`}>pending merge</span>
            {/if}
          </div>

          {#if selectedNode.kind !== "builtin"}
            <div class="node-actions">
              {#if selectedNode.kind === "script"}
                <button
                  type="button"
                  class="node-action-button primary"
                  onclick={() => selectedNode && openEditNodeDialog(selectedNode)}
                >
                  <Icon name="edit" size={14} />
                  Edit contract…
                </button>
                <button
                  type="button"
                  class="node-action-button"
                  onclick={() => selectedNode && void openNodeScript(selectedNode)}
                  disabled={!selectedNode.script}
                >
                  <Icon name="code" size={14} />
                  Open script
                </button>
              {:else if selectedNode.graph}
                <button
                  type="button"
                  class="node-action-button primary"
                  onclick={() => selectedNode?.graph && void selectFile(selectedNode.graph)}
                >
                  <Icon name="account_tree" size={14} />
                  Open graph
                </button>
              {/if}
              <button
                type="button"
                class="node-action-button"
                onclick={() => selectedNode && void openNodeTests(selectedNode)}
              >
                <Icon name="checklist" size={14} />
                Open tests
              </button>
              <button
                type="button"
                class="node-action-button"
                onclick={() => selectedNode && void openNodeContractFile(selectedNode)}
              >
                <Icon name="menu_book" size={14} />
                Open catalog
              </button>
              {#if selectedNode.kind === "script"}
                <button
                  type="button"
                  class="node-action-button"
                  onclick={() => selectedNode && void runSelectedNodeTests(selectedNode)}
                  disabled={nodeTestsRunning}
                >
                  <Icon name={nodeTestsRunning ? "progress_activity" : "science"} size={14} className={nodeTestsRunning ? "spin-icon" : ""} />
                  {nodeTestsRunning ? "Running tests…" : "Run tests"}
                </button>
              {/if}
            </div>
          {/if}

          <dl class="details-grid">
            {#if selectedNode.language}
              <dt>Language</dt>
              <dd>{selectedNode.language} {selectedNode.languageVersion ?? ""}</dd>
            {/if}
            {#if selectedNode.script}
              <dt>Script</dt>
              <dd class="mono">{selectedNode.script}</dd>
            {/if}
            {#if selectedNode.graph}
              <dt>Graph</dt>
              <dd class="mono">{selectedNode.graph}</dd>
            {/if}
            {#if selectedNode.catalogPath}
              <dt>Catalog</dt>
              <dd class="mono">{selectedNode.catalogPath}</dd>
            {/if}
            <dt>Exec</dt>
            <dd>{selectedNode.exec.in} in / {selectedNode.exec.out} out</dd>
            <dt>Inputs</dt>
            <dd>{selectedNode.inputs.length ? selectedNode.inputs.map(formatPin).join(", ") : "—"}</dd>
            <dt>Outputs</dt>
            <dd>{selectedNode.outputs.length ? selectedNode.outputs.map(formatPin).join(", ") : "—"}</dd>
            {#if selectedNode.error}
              <dt>Error output</dt>
              <dd>{formatPin(selectedNode.error)}</dd>
            {/if}
          </dl>

          {#if selectedNode.issues.length > 0}
            <div class="issues">
              <h2>Issues</h2>
              {#each selectedNode.issues as issue}
                <div class={`issue severity-${issue.severity}`}>
                  <span class="issue-severity">{issue.severity}</span>
                  <span class="issue-code">{issue.code}</span>
                  <span>{issue.message}</span>
                </div>
              {/each}
            </div>
          {/if}

          {#if selectedNode.kind === "script"}
            <div class="node-tests">
              <div class="node-tests-header">
                <h2>Tests</h2>
                {#if nodeTestsFor === selectedNode.name && nodeTestsResult}
                  <span class={`test-summary-pill ${nodeTestsResult.ok ? "passed" : "failed"}`}>
                    {nodeTestsResult.ok ? "passed" : "failed"}
                    {nodeTestsResult.durationMs} ms
                  </span>
                {/if}
              </div>
              {#if nodeTestsError}
                <div class="issue severity-error">
                  <span class="issue-severity">error</span>
                  <span>{nodeTestsError}</span>
                </div>
              {:else if nodeTestsFor === selectedNode.name && nodeTestsResult}
                {#if nodeTestsResult.report}
                  {#if nodeTestsResult.report.errors.length > 0}
                    {#each nodeTestsResult.report.errors as error}
                      <div class="issue severity-error">
                        <span class="issue-severity">error</span>
                        <span>{error}</span>
                      </div>
                    {/each}
                  {/if}
                  {#each nodeTestsResult.report.nodes as suite (suite.node)}
                    <div class="node-test-suite">
                      <div class="node-test-suite-header">
                        <span class="mono">{suite.node}</span>
                        <span class={`test-summary-pill ${suite.status}`}>
                          {suite.status}
                        </span>
                      </div>
                      {#if suite.message}
                        <div class="node-test-suite-message">{suite.message}</div>
                      {/if}
                      {#each suite.cases as testCase (`${suite.node}:${testCase.name}`)}
                        <div class={`node-test-case ${testCase.status}`}>
                          <span class="node-test-case-mark" aria-hidden="true">
                            {testCase.status === "passed" ? "✓" : "✗"}
                          </span>
                          <span class="node-test-case-name">{testCase.name}</span>
                          {#if testCase.status === "failed" && testCase.message}
                            <span class="node-test-case-message">{testCase.message}</span>
                          {/if}
                        </div>
                      {/each}
                    </div>
                  {/each}
                {:else if nodeTestsResult.message || nodeTestsResult.stderr || nodeTestsResult.stdout}
                  <pre class="node-test-output">{nodeTestsResult.message ?? ""}{nodeTestsResult.message ? "\n" : ""}{nodeTestsResult.stderr || nodeTestsResult.stdout}</pre>
                {:else}
                  <p class="details-muted">No test report was returned.</p>
                {/if}
              {:else if !nodeTestsRunning}
                <p class="details-muted">
                  Click <strong>Run tests</strong> to execute this node's test suite, or
                  <strong>Open tests</strong> to edit the test catalog directly.
                </p>
              {/if}
            </div>
          {/if}
        </div>
      {:else if activeTab}
        <CodeEditor
          path={activeTab.path}
          content={activeTab.content}
          dirty={isTabDirty(activeTab)}
          loading={activeTab.loading}
          saving={activeTab.saving}
          error={activeTab.error}
          onChange={(value) =>
            updateEditorTabContent(activeTab.path, value)}
          onSave={() => saveEditorTab(activeTab.path)}
          onReload={() => reloadEditorTab(activeTab.path)}
          onClose={() => void closeTab(activeTab.path)}
        />
      {:else if selectedFile}
        <div class="canvas-placeholder">
          <div class="placeholder-badge">File selected</div>
          <h1 class="mono">{selectedFile}</h1>
          <p>Only `.excalidraw` files open in the graph canvas.</p>
        </div>
      {:else if project}
        <div class="canvas-placeholder">
          <div class="placeholder-badge">Project loaded</div>
          <h1>{projectName}</h1>
          <p>{project.graphFiles.length} graph(s), {project.nodes.length} catalog node(s).</p>
          <p>Select a graph file to open it, or select a node to inspect it.</p>
        </div>
      {:else}
        <div class="canvas-placeholder">
          <div class="placeholder-badge">Saber IDE</div>
          <h1>Open a project to begin</h1>
          <p>The graph canvas and node search are the next build layers.</p>
          <button class="primary-button" onclick={openProject}>
            <Icon name="folder_open" size={16} />
            Open Project
          </button>
        </div>
      {/if}
      {/if}
      {#if settingsOpen}
        <div class="settings-overlay">
          <SettingsView
            bindings={keybindings}
            onBindingsChange={updateKeybindings}
            {edgeStyle}
            onEdgeStyleChange={updateEdgeStyle}
            {overlayInset}
            onOverlayInsetChange={updateOverlayInset}
            {theme}
            {themeMode}
            onThemeChange={updateTheme}
            onThemeModeChange={updateThemeMode}
            onClose={closeSettings}
            onNotify={showAppToast}
          />
        </div>
      {/if}
    </section>
    <TerminalPanel bind:this={terminalPanel} root={project?.root ?? null} bind:open={terminalOpen} />
    </div>
  </main>

  {#if contextMenu}
    <div
      class="context-menu"
      role="menu"
      tabindex="-1"
      style={`left:${contextMenu.x}px;top:${contextMenu.y}px;`}
    >
      {#if contextMenu.graphPath}
        <button
          role="menuitem"
          onclick={() => openUseAsGraphNodeFromTree(contextMenu!.graphPath!)}
        >
          <Icon name="account_tree" size={15} />
          Use as Graph Node…
        </button>
      {:else if contextMenu.node}
        {#if contextMenu.node.kind !== "builtin"}
          {#if contextMenu.node.kind === "script"}
            <button
              role="menuitem"
              onclick={() => openEditNodeDialog(contextMenu!.node!)}
            >
              <Icon name="edit" size={15} />
              Edit Contract…
            </button>
            <button
              role="menuitem"
              onclick={() => void openNodeScript(contextMenu!.node!)}
            >
              <Icon name="code" size={15} />
              Open Script in New Tab
            </button>
          {:else if contextMenu.node.graph}
            <button
              role="menuitem"
              onclick={() => {
                const graphPath = contextMenu!.node!.graph;
                contextMenu = null;
                if (graphPath) void selectFile(graphPath);
              }}
            >
              <Icon name="open_in_new" size={15} />
              Open Graph in New Tab
            </button>
          {/if}
          <button
            role="menuitem"
            onclick={() => void openNodeTests(contextMenu!.node!)}
          >
            <Icon name="checklist" size={15} />
            Open Tests
          </button>
          {#if contextMenu.node.kind === "script"}
            <button
              role="menuitem"
              onclick={() => void runNodeTestsFromTree(contextMenu!.node!)}
            >
              <Icon name="science" size={15} />
              Run Tests
            </button>
            <button
              role="menuitem"
              onclick={() => void openNodeContractFile(contextMenu!.node!)}
            >
              <Icon name="menu_book" size={15} />
              Open Catalog
            </button>
          {/if}
          <div class="menu-divider"></div>
        {/if}
        <button
          role="menuitem"
          onclick={() => void copyNodeName(contextMenu!.node!)}
        >
          <Icon name="content_copy" size={15} />
          Copy Node Name
        </button>
      {:else}
        <button role="menuitem" onclick={() => openCreateNodeDialog(contextMenu!.directory)}>
          <Icon name="add_box" size={15} />
          New Node…
        </button>
        <button role="menuitem" onclick={() => openNewGraphDialog(contextMenu!.directory)}>
          <Icon name="add_chart" size={15} />
          New Graph…
        </button>
      {/if}
    </div>
  {/if}

  {#if createDialog && project}
    <CreateNodeDialog
      {project}
      directory={createDialog.directory}
      onClose={() => {
        createDialog = null;
        pendingCanvasInsert = null;
      }}
      onCreated={handleNodeCreated}
      onAgentCreated={handleAgentNodeCreated}
      onOpenSettings={() => {
        createDialog = null;
        openSettings();
      }}
    />
  {/if}

  {#if newProjectDialog}
    <NewProjectDialog
      onClose={() => (newProjectDialog = false)}
      onCreated={handleNewProjectCreated}
    />
  {/if}

  {#if newGraphDialog && project}
    <NewGraphDialog
      {project}
      directory={newGraphDialog.directory}
      onClose={() => (newGraphDialog = null)}
      onCreated={handleGraphCreated}
    />
  {/if}

  {#if graphNodeDialog && project}
    <UseAsGraphNodeDialog
      {project}
      graphPath={graphNodeDialog.graphPath}
      onClose={() => (graphNodeDialog = null)}
      onCreated={handleGraphNodeCreated}
    />
  {/if}

  {#if editNodeDialog && project}
    <EditNodeDialog
      {project}
      definition={editNodeDialog.definition}
      onClose={() => (editNodeDialog = null)}
      onSaved={handleNodeContractSaved}
      onAgentStarted={handleNodeAgentStarted}
      onOpenSettings={() => {
        editNodeDialog = null;
        openSettings();
      }}
    />
  {/if}

  {#if runWarning}
    <div
      class="modal-backdrop"
      role="presentation"
      onclick={(event) => {
        if (event.target === event.currentTarget) resolveRunWarning(false);
      }}
    >
      <div class="modal-card confirm-card" role="alertdialog" aria-modal="true" aria-labelledby="run-warning-title">
        <header class="modal-header">
          <div>
            <h2 id="run-warning-title">Save Nested Graphs</h2>
          </div>
        </header>
        <div class="confirm-body">
          <p>{runWarning.message}</p>
          <label class="checkbox-label">
            <input type="checkbox" bind:checked={runWarning.dontShowAgain} />
            Don't show this warning again
          </label>
          <footer class="modal-actions">
            <button type="button" class="secondary-button" onclick={() => resolveRunWarning(false)}>
              <Icon name="close" size={15} />
              Cancel
            </button>
            <button type="button" class="primary-button" onclick={() => resolveRunWarning(true)}>
              <Icon name="save" size={15} />
              Save and Proceed
            </button>
          </footer>
        </div>
      </div>
    </div>
  {/if}

  {#if confirmMessage}
    <div
      class="modal-backdrop"
      role="presentation"
      onclick={(event) => {
        if (event.target === event.currentTarget) resolveConfirm(false);
      }}
    >
      <div class="modal-card confirm-card" role="alertdialog" aria-modal="true" aria-labelledby="confirm-title">
        <header class="modal-header">
          <div>
            <h2 id="confirm-title">Unsaved Changes</h2>
          </div>
        </header>
        <div class="confirm-body">
          <p>{confirmMessage}</p>
          <footer class="modal-actions">
            <button type="button" class="secondary-button" onclick={() => resolveConfirm(false)}>
              <Icon name="close" size={15} />
              Cancel
            </button>
            <button type="button" class="primary-button danger-button" onclick={() => resolveConfirm(true)}>
              <Icon name="delete" size={15} />
              Discard Changes
            </button>
          </footer>
        </div>
      </div>
    </div>
  {/if}

  {#if buildStatus || appToast}
    <div class="app-notifications" aria-live="polite">
      {#if buildStatus}
        <div class="build-status" role="status">
          <span class="build-spinner" aria-hidden="true"></span>
          <span>Building {buildStatus.nodeName}...</span>
        </div>
      {/if}
      {#if appToast}
        <div class="app-toast">{appToast}</div>
      {/if}
    </div>
  {/if}
</div>
