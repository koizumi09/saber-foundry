<script lang="ts">
  import { onDestroy } from "svelte";
  import { open } from "@tauri-apps/plugin-dialog";
  import {
    scanWorkspace,
    readTextFile,
    checkScriptCompiles,
    openInDefaultEditor,
  } from "./lib/tauri";
  import { getHighestSeverity, loadProjectModel, parentDirectory } from "./lib/catalog";
  import { buildFileTree, flattenTree } from "./lib/tree";
  import GraphCanvas from "./components/GraphCanvas.svelte";
  import CreateNodeDialog from "./components/CreateNodeDialog.svelte";
  import type { CreatedBaseNode } from "./lib/scaffold";
  import type { NodeDefinition, ProjectModel } from "./lib/types";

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
  let contextMenu = $state<{ x: number; y: number; directory: string } | null>(null);
  let appToast = $state<string | null>(null);
  let appToastTimer: ReturnType<typeof setTimeout> | null = null;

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
    contextMenu = null;
    graphDirty = false;
    collapsed = {};
    try {
      project = await fetchProjectModel(root);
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

  onDestroy(() => {
    if (appToastTimer) clearTimeout(appToastTimer);
  });

  function openCreateNodeDialog(directory: string): void {
    menuOpen = false;
    contextMenu = null;
    selectedDirectory = directory;
    createDialog = { directory };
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

  function handleWindowClick(): void {
    if (contextMenu) contextMenu = null;
  }

  function handleGlobalKeydown(event: KeyboardEvent): void {
    if (createDialog) return;
    if (event.key === "Escape") {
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
    if (event.ctrlKey || event.metaKey || event.altKey) return;
    if (event.key.toLowerCase() === "n" && project && selectedDirectory !== null) {
      event.preventDefault();
      openCreateNodeDialog(selectedDirectory);
    }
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

  async function openProject(): Promise<void> {
    menuOpen = false;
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

  async function reloadProject(): Promise<void> {
    menuOpen = false;
    if (project) await loadProject(project.root);
  }

  function toggleDirectory(key: string): void {
    collapsed = { ...collapsed, [key]: !collapsed[key] };
  }

  function confirmDiscardGraphChanges(): boolean {
    if (!graphDirty) return true;
    return window.confirm("You have unsaved graph changes. Discard them?");
  }

  function selectDirectory(directory: string): void {
    selectedDirectory = directory;
    contextMenu = null;
  }

  function selectNode(node: NodeDefinition): void {
    if (selectedFile && selectedFile.endsWith(".excalidraw")) {
      if (!confirmDiscardGraphChanges()) return;
    }
    graphDirty = false;
    selectedNode = node;
    selectedFile = null;
    if (node.kind !== "builtin") selectedDirectory = node.directory;
  }

  function selectFile(relativePath: string): void {
    if (selectedFile === relativePath) return;
    if (selectedFile && selectedFile.endsWith(".excalidraw")) {
      if (!confirmDiscardGraphChanges()) return;
    }
    graphDirty = false;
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
          <button onclick={openProject}>Open Project…</button>
          <button
            onclick={() => {
              if (selectedDirectory !== null) openCreateNodeDialog(selectedDirectory);
            }}
            disabled={!project || selectedDirectory === null}
          >
            New Node… <span class="menu-shortcut">N</span>
          </button>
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
  </header>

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
            New node in: {displayPath(selectedDirectory)}
          </span>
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
                onclick={() => selectFile(row.file.relativePath)}
                title={row.file.relativePath}
              >
                <span class="file-icon" aria-hidden="true"></span>
                <span class="row-label">{row.file.name}</span>
                {#if row.file.name === ".saber"}
                  <span class="file-badge">catalog</span>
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
                onclick={() => selectNode(row.node)}
                title={row.node.issues.length ? issueTooltip(row.node) : row.node.name}
              >
                <span class={`node-icon kind-${row.node.kind}`} aria-hidden="true">
                  {row.node.kind === "graph" ? "G" : "S"}
                </span>
                <span class="row-label">{row.node.name}</span>
                {#if row.node.language}
                  <span class="language-badge">{row.node.language}</span>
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
              onclick={() => selectNode(builtin)}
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
            graphPath={selectedFile}
            onDirtyChange={(dirty) => (graphDirty = dirty)}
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
    </section>
  </main>

  {#if contextMenu}
    <div
      class="context-menu"
      role="menu"
      tabindex="-1"
      style={`left:${contextMenu.x}px;top:${contextMenu.y}px;`}
    >
      <button role="menuitem" onclick={() => openCreateNodeDialog(contextMenu!.directory)}>
        New Node…
      </button>
    </div>
  {/if}

  {#if createDialog && project}
    <CreateNodeDialog
      {project}
      directory={createDialog.directory}
      onClose={() => (createDialog = null)}
      onCreated={handleNodeCreated}
    />
  {/if}

  {#if appToast}
    <div class="app-toast">{appToast}</div>
  {/if}
</div>
