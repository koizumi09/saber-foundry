<script lang="ts">
  import { onDestroy, onMount } from "svelte";
  import { open } from "@tauri-apps/plugin-dialog";
  import {
    scanWorkspace,
    readTextFile,
    checkScriptCompiles,
    openInDefaultEditor,
    backendStatus,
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
  import CreateNodeDialog from "./components/CreateNodeDialog.svelte";
  import NewGraphDialog from "./components/NewGraphDialog.svelte";
  import SettingsView from "./components/SettingsView.svelte";
  import UseAsGraphNodeDialog from "./components/UseAsGraphNodeDialog.svelte";
  import type { CreatedBaseNode } from "./lib/scaffold";
  import type { CreatedAgentNode } from "./lib/agentNodeService";
  import { readOpenCodeConnection } from "./lib/opencodeSettings";
  import type { CreatedGraph } from "./lib/graphFile";
  import type { CreatedGraphNode } from "./lib/graphNode";
  import type { BackendStatus, NodeDefinition, ProjectModel } from "./lib/types";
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
  let graphDirty = $state(false);
  let createDialog = $state<{ directory: string } | null>(null);
  let pendingCanvasInsert = $state<{
    callback: (definition: NodeDefinition) => void;
  } | null>(null);
  let newGraphDialog = $state<{ directory: string } | null>(null);
  let settingsOpen = $state(false);
  let graphNodeDialog = $state<{ graphPath: string } | null>(null);
  let contextMenu = $state<{
    x: number;
    y: number;
    directory: string;
    graphPath?: string;
  } | null>(null);
  let confirmMessage = $state<string | null>(null);
  let pendingConfirmResolve: ((ok: boolean) => void) | null = null;
  let appToast = $state<string | null>(null);
  let appToastTimer: ReturnType<typeof setTimeout> | null = null;
  let buildStatus = $state<{ nodeName: string; sessionId: string } | null>(null);
  let recentProjects = $state<string[]>([]);
  let backend = $state<BackendStatus | null>(null);
  let keybindings = $state<Keybindings>(defaultKeybindings());
  let edgeStyle = $state<EdgeStyle>("curved");

  function updateKeybindings(next: Keybindings): void {
    keybindings = next;
    writeKeybindings(next);
  }

  function updateEdgeStyle(next: EdgeStyle): void {
    edgeStyle = next;
    writeEdgeStyle(next);
  }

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
      checkScriptCompiles: (language, relativePath) =>
        checkScriptCompiles(language, files.root, relativePath),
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
    graphNodeDialog = null;
    settingsOpen = false;
    contextMenu = null;
    graphDirty = false;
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
    void refreshBackendStatus();
  });

  onDestroy(() => {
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
    if (selectedFile === graphPath && graphDirty) {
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

  function handleWindowClick(): void {
    if (contextMenu) contextMenu = null;
  }

  function handleGlobalKeydown(event: KeyboardEvent): void {
    if (confirmMessage) {
      if (event.key === "Escape") {
        event.preventDefault();
        resolveConfirm(false);
      }
      return;
    }
    if (createDialog || newGraphDialog || graphNodeDialog) return;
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
    if (
      selectedFile &&
      selectedFile.endsWith(".excalidraw") &&
      !(await confirmDiscardGraphChanges())
    ) {
      showAppToast(`Created '${result.relativePath}'`);
      return;
    }
    graphDirty = false;
    selectedNode = null;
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
        graphDirty = false;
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

  function startAutonomousBuild(result: CreatedAgentNode): void {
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
        graphDirty = false;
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
    return (
      !selectedFile ||
      !selectedFile.endsWith(".excalidraw") ||
      (await confirmDiscardGraphChanges())
    );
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
    if (project) await loadProject(project.root);
  }

  function toggleDirectory(key: string): void {
    collapsed = { ...collapsed, [key]: !collapsed[key] };
  }

  function confirmDiscardGraphChanges(): Promise<boolean> {
    if (!graphDirty) return Promise.resolve(true);
    confirmMessage = "You have unsaved graph changes. Discard them?";
    return new Promise((resolve) => {
      pendingConfirmResolve = resolve;
    });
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
    if (selectedFile && selectedFile.endsWith(".excalidraw")) {
      if (!(await confirmDiscardGraphChanges())) return;
    }
    graphDirty = false;
    settingsOpen = false;
    selectedNode = node;
    selectedFile = null;
    if (node.kind !== "builtin") selectedDirectory = node.directory;
  }

  async function selectFile(relativePath: string): Promise<void> {
    if (selectedFile === relativePath) return;
    if (selectedFile && selectedFile.endsWith(".excalidraw")) {
      if (!(await confirmDiscardGraphChanges())) return;
    }
    graphDirty = false;
    settingsOpen = false;
    selectedFile = relativePath;
    selectedNode = null;
    selectedDirectory = parentDirectory(relativePath);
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
</script>

<svelte:window onclick={handleWindowClick} onkeydown={handleGlobalKeydown} />

<div class="app">
  <header class="menubar">
    <div class="brand">Saber</div>
    <div class="menu-wrap">
      <button class="menu-button" onclick={() => (menuOpen = !menuOpen)}>File</button>
      {#if menuOpen}
        <div class="menu-dropdown">
          <button onclick={openProject} disabled={busy}>Open Project…</button>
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
            New Graph… <span class="menu-shortcut">G</span>
          </button>
          <button
            onclick={() => {
              if (selectedDirectory !== null) openCreateNodeDialog(selectedDirectory);
            }}
            disabled={!project || selectedDirectory === null}
          >
            New Node… <span class="menu-shortcut">N</span>
          </button>
          <button onclick={openSettings}>Settings…</button>
          <button onclick={reloadProject} disabled={!project || busy}>Reload Project</button>
        </div>
      {/if}
    </div>
    {#if project}
      <div class="project-path" title={project.root}>{project.root}</div>
      {#if projectIssueCount > 0}
        <span class="issue-count" title="Nodes or catalogs with issues">{projectIssueCount} issues</span>
      {/if}
    {/if}
    {#if busy}
      <span class="busy">Scanning…</span>
    {/if}
    <button
      class={`menubar-action-button ${settingsOpen ? "active" : ""}`}
      onclick={() => (settingsOpen ? closeSettings() : openSettings())}
      title="OpenCode connection settings"
    >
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
          <button class="primary-button" onclick={openProject}>Open Project</button>
          <p>Choose a Saber project directory to scan its files and nodes.</p>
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
              + Graph
            </button>
            <button
              class="small-action-button"
              onclick={() => {
                if (selectedDirectory !== null) openCreateNodeDialog(selectedDirectory);
              }}
              disabled={selectedDirectory === null}
              title="Create a new base node in the selected directory (N)"
            >
              + Node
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
                  <span class="chevron">{row.collapsed ? "▸" : "▾"}</span>
                </button>
                <button
                  class="directory-select"
                  onclick={() => selectDirectory(row.node.relativePath)}
                  title={displayPath(row.node.relativePath || null)}
                >
                  <span class="folder-icon" aria-hidden="true"></span>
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
                <span class="file-icon" aria-hidden="true"></span>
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
                title={row.node.issues.length ? issueTooltip(row.node) : row.node.name}
              >
                <span class={`node-icon kind-${row.node.kind}`} aria-hidden="true">
                  {row.node.kind === "graph" ? "G" : "S"}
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
                ⚠ {row.issue.message}
              </div>
            {/if}
          {/each}
        </div>

        <div class="builtins">
          <div class="tree-label">Built-ins</div>
          {#each project.builtins as builtin (builtin.name)}
            <button
              class={`tree-row node-row builtin-row ${selectedNode === builtin ? "selected" : ""}`}
              onclick={() => void selectNode(builtin)}
              title={builtin.name}
            >
              <span class="node-icon kind-builtin" aria-hidden="true">B</span>
              <span class="row-label">{builtin.name}</span>
            </button>
          {/each}
        </div>
      {/if}
    </aside>

    <section class={`main-pane ${selectedFile?.endsWith(".excalidraw") ? "graph-open" : ""}`}>
      {#if selectedFile && selectedFile.endsWith(".excalidraw") && project}
        {#key selectedFile}
          <GraphCanvas
            {project}
            {keybindings}
            {edgeStyle}
            graphPath={selectedFile}
            onDirtyChange={(dirty) => (graphDirty = dirty)}
            onUseAsGraphNode={openUseAsGraphNode}
            onProjectChanged={refreshProjectPreservingView}
            onCreateNodeRequested={openCreateNodeForCanvas}
          />
        {/key}
      {:else if selectedNode}
        <div class="details-card">
          <div class="details-heading">
            <h1>{selectedNode.name}</h1>
            <span class={`kind-pill kind-${selectedNode.kind}`}>{selectedNode.kind}</span>
            {#if getHighestSeverity(selectedNode.issues)}
              <span class={`severity-pill severity-${getHighestSeverity(selectedNode.issues)}`}>
                {getHighestSeverity(selectedNode.issues)}
              </span>
            {/if}
          </div>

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
        </div>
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
          <button class="primary-button" onclick={openProject}>Open Project</button>
        </div>
      {/if}
      {#if settingsOpen}
        <div class="settings-overlay">
          <SettingsView
            bindings={keybindings}
            onBindingsChange={updateKeybindings}
            {edgeStyle}
            onEdgeStyleChange={updateEdgeStyle}
            onClose={closeSettings}
            onNotify={showAppToast}
          />
        </div>
      {/if}
    </section>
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
          Use as Graph Node…
        </button>
      {:else}
        <button role="menuitem" onclick={() => openCreateNodeDialog(contextMenu!.directory)}>
          New Node…
        </button>
        <button role="menuitem" onclick={() => openNewGraphDialog(contextMenu!.directory)}>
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
              Cancel
            </button>
            <button type="button" class="primary-button danger-button" onclick={() => resolveConfirm(true)}>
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
