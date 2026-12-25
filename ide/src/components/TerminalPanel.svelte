<script lang="ts">
  import { onDestroy, onMount, tick } from "svelte";
  import { Terminal, type IDisposable, type ITheme } from "@xterm/xterm";
  import { FitAddon } from "@xterm/addon-fit";
  import "@xterm/xterm/css/xterm.css";
  import Icon from "./Icon.svelte";
  import {
    listenTerminalExit,
    listenTerminalOutput,
    terminalClose,
    terminalOpen,
    terminalResize,
    terminalWrite,
  } from "../lib/tauri";
  import {
    graphRunCommand,
    nextActiveTabAfterClose,
    terminalTitleForGraph,
    type TerminalExitPayload,
    type TerminalOutputPayload,
  } from "../lib/terminal";

  interface Props {
    root: string | null;
    open?: boolean;
  }

  let { root, open = $bindable(false) }: Props = $props();

  type TerminalRole = "shell" | "run";

  interface TerminalTab {
    id: string;
    title: string;
    root: string;
    cwd: string;
    shell: string;
    role: TerminalRole;
    exited: boolean;
    exitCode: number | null;
  }

  interface TerminalRuntime {
    term: Terminal;
    fitAddon: FitAddon;
    attached: boolean;
    ready: boolean;
    exited: boolean;
    pendingCommands: string[];
    subscriptions: IDisposable[];
    resizeObserver: ResizeObserver | null;
  }

  const DEFAULT_HEIGHT = 260;
  const MIN_HEIGHT = 120;
  const MIN_COLS = 20;
  const MIN_ROWS = 4;

  let tabs = $state<TerminalTab[]>([]);
  let activeId = $state<string | null>(null);
  let height = $state(DEFAULT_HEIGHT);
  let shellCount = 0;
  let runCount = 0;
  let resizeStart: { y: number; height: number } | null = null;

  const containers: Record<string, HTMLDivElement> = {};
  const runtimes = new Map<string, TerminalRuntime>();
  const bufferedOutput = new Map<string, string[]>();
  const unlisteners: Array<() => void> = [];
  let listenersPromise: Promise<void> | null = null;

  const terminalTheme: ITheme = {
    background: "#0f1115",
    foreground: "#d7dce5",
    cursor: "#7dd3fc",
    cursorAccent: "#0f1115",
    selectionBackground: "#264f78",
    black: "#1e222a",
    red: "#f87171",
    green: "#86efac",
    yellow: "#fbbf24",
    blue: "#60a5fa",
    magenta: "#c084fc",
    cyan: "#67e8f9",
    white: "#d7dce5",
    brightBlack: "#6b7280",
    brightRed: "#fca5a5",
    brightGreen: "#bbf7d0",
    brightYellow: "#fde68a",
    brightBlue: "#93c5fd",
    brightMagenta: "#d8b4fe",
    brightCyan: "#a5f3fc",
    brightWhite: "#f8fafc",
  };

  function terminalContainer(id: string) {
    return (node: HTMLDivElement) => {
      containers[id] = node;
      return () => {
        if (containers[id] === node) delete containers[id];
      };
    };
  }

  function ensureListeners(): Promise<void> {
    if (!listenersPromise) {
      listenersPromise = Promise.all([
        listenTerminalOutput(handleOutput),
        listenTerminalExit(handleExit),
      ])
        .then((registered) => {
          unlisteners.push(...registered);
        })
        .catch((error) => {
          listenersPromise = null;
          throw error;
        });
    }
    return listenersPromise;
  }

  function errorMessage(error: unknown): string {
    return error instanceof Error ? error.message : String(error);
  }

  function writeNotice(runtime: TerminalRuntime, text: string): void {
    runtime.term.write(`\r\n\x1b[2m${text}\x1b[0m\r\n`);
  }

  function flushPendingCommands(id: string, runtime: TerminalRuntime): void {
    if (!runtime.ready || runtime.exited || runtime.pendingCommands.length === 0) return;
    if (!runtime.attached) return;
    const commands = runtime.pendingCommands.splice(0);
    for (const command of commands) {
      void terminalWrite(id, `${command}\r`).catch((error) => {
        runtime.term.write(
          `\r\n\x1b[31m[failed to send command: ${errorMessage(error)}]\x1b[0m\r\n`,
        );
      });
    }
  }

  function receiveOutput(id: string, runtime: TerminalRuntime, data: string): void {
    runtime.term.write(data);
    if (!runtime.ready) {
      runtime.ready = true;
      flushPendingCommands(id, runtime);
    }
  }

  function handleOutput(payload: TerminalOutputPayload): void {
    if (!payload || typeof payload.sessionId !== "string") return;
    const runtime = runtimes.get(payload.sessionId);
    if (!runtime || !runtime.attached) {
      const pending = bufferedOutput.get(payload.sessionId) ?? [];
      pending.push(payload.data);
      bufferedOutput.set(payload.sessionId, pending);
      return;
    }
    receiveOutput(payload.sessionId, runtime, payload.data);
  }

  function handleExit(payload: TerminalExitPayload): void {
    if (!payload || typeof payload.sessionId !== "string") return;
    const id = payload.sessionId;
    tabs = tabs.map((tab) =>
      tab.id === id ? { ...tab, exited: true, exitCode: payload.exitCode } : tab,
    );
    const runtime = runtimes.get(id);
    if (!runtime || runtime.exited) return;
    runtime.exited = true;
    runtime.ready = false;
    runtime.pendingCommands = [];
    if (runtime.attached) {
      writeNotice(
        runtime,
        `[Process exited with code ${payload.exitCode ?? "unknown"}]`,
      );
    }
  }

  function fitTerminal(id: string | null): void {
    if (!id || !open) return;
    const runtime = runtimes.get(id);
    const container = containers[id];
    if (!runtime || !runtime.attached || !container) return;
    if (container.clientWidth < 20 || container.clientHeight < 20) return;
    try {
      runtime.fitAddon.fit();
    } catch {
      // The panel can be hidden or mid-layout; a later resize will retry.
    }
  }

  function attachTerminal(id: string): void {
    const runtime = runtimes.get(id);
    const container = containers[id];
    if (!runtime || runtime.attached || !container) return;
    runtime.term.open(container);
    runtime.attached = true;
    runtime.subscriptions.push(
      runtime.term.onData((data) => {
        if (runtime.exited) return;
        void terminalWrite(id, data).catch((error) => {
          if (!runtime.exited) {
            writeNotice(runtime, `[terminal input failed: ${errorMessage(error)}]`);
          }
        });
      }),
    );
    runtime.subscriptions.push(
      runtime.term.onResize(({ cols, rows }) => {
        if (runtime.exited || cols < MIN_COLS || rows < MIN_ROWS) return;
        void terminalResize(id, cols, rows).catch(() => {
          // The session may have exited while the resize was in flight.
        });
      }),
    );
    if (typeof ResizeObserver !== "undefined") {
      runtime.resizeObserver = new ResizeObserver(() => {
        if (activeId === id) fitTerminal(id);
      });
      runtime.resizeObserver.observe(container);
    }
    fitTerminal(id);
    const buffered = bufferedOutput.get(id);
    bufferedOutput.delete(id);
    if (buffered) {
      for (const chunk of buffered) receiveOutput(id, runtime, chunk);
    }
    if (runtime.exited) {
      writeNotice(
        runtime,
        `[Process exited with code ${
          tabs.find((tab) => tab.id === id)?.exitCode ?? "unknown"
        }]`,
      );
    }
  }

  async function createSession(
    cwd: string,
    role: TerminalRole,
    title?: string,
  ): Promise<string> {
    await ensureListeners();
    const opened = await terminalOpen(cwd, 100, 30);
    const term = new Terminal({
      cursorBlink: true,
      fontFamily: '"JetBrains Mono", "Fira Code", ui-monospace, monospace',
      fontSize: 13,
      lineHeight: 1.2,
      scrollback: 5000,
      theme: terminalTheme,
    });
    const fitAddon = new FitAddon();
    term.loadAddon(fitAddon);
    const runtime: TerminalRuntime = {
      term,
      fitAddon,
      attached: false,
      ready: false,
      exited: false,
      pendingCommands: [],
      subscriptions: [],
      resizeObserver: null,
    };
    runtimes.set(opened.sessionId, runtime);
    let displayTitle = title ?? "";
    if (!displayTitle) {
      if (role === "run") {
        runCount += 1;
        displayTitle = `Run ${runCount}`;
      } else {
        shellCount += 1;
        displayTitle = shellCount === 1 ? "Terminal" : `Terminal ${shellCount}`;
      }
    }
    tabs = [
      ...tabs,
      {
        id: opened.sessionId,
        title: displayTitle,
        root: cwd,
        cwd: opened.cwd,
        shell: opened.shell,
        role,
        exited: false,
        exitCode: null,
      },
    ];
    activeId = opened.sessionId;
    open = true;
    await tick();
    attachTerminal(opened.sessionId);
    fitTerminal(opened.sessionId);
    runtime.term.focus();
    return opened.sessionId;
  }

  async function newShell(): Promise<void> {
    if (!root) return;
    try {
      await createSession(root, "shell");
    } catch (error) {
      console.error("Could not open terminal", error);
    }
  }

  function activateSession(id: string): void {
    activeId = id;
    void tick().then(() => {
      fitTerminal(id);
      runtimes.get(id)?.term.focus();
    });
  }

  async function closeSession(id: string): Promise<void> {
    const nextActive = nextActiveTabAfterClose(tabs, id, activeId);
    tabs = tabs.filter((tab) => tab.id !== id);
    bufferedOutput.delete(id);
    if (activeId === id) activeId = nextActive;
    const runtime = runtimes.get(id);
    runtimes.delete(id);
    delete containers[id];
    if (runtime) {
      runtime.resizeObserver?.disconnect();
      for (const subscription of runtime.subscriptions) subscription.dispose();
      runtime.term.dispose();
    }
    try {
      await terminalClose(id);
    } catch {
      // The session may already have exited and been cleaned up.
    }
    await tick();
    if (nextActive) {
      fitTerminal(nextActive);
      runtimes.get(nextActive)?.term.focus();
    }
  }

  /** Open a fresh run terminal and visibly execute the graph command. */
  export async function runGraph(graphRoot: string, graphPath: string): Promise<void> {
    open = true;
    const id = await createSession(
      graphRoot,
      "run",
      terminalTitleForGraph(graphPath),
    );
    const runtime = runtimes.get(id);
    if (!runtime) throw new Error("terminal session was not created");
    runtime.pendingCommands.push(graphRunCommand(graphPath));
    flushPendingCommands(id, runtime);
  }

  export function show(): void {
    open = true;
  }

  export function hide(): void {
    open = false;
  }

  export function toggle(): void {
    open = !open;
  }

  /** Open a fresh shell in the current project. */
  export async function openShell(): Promise<void> {
    await newShell();
  }

  function startResize(event: PointerEvent): void {
    event.preventDefault();
    resizeStart = { y: event.clientY, height };
    window.addEventListener("pointermove", handleResizeMove);
    window.addEventListener("pointerup", stopResize, { once: true });
  }

  function handleResizeMove(event: PointerEvent): void {
    if (!resizeStart) return;
    const maxHeight = Math.max(MIN_HEIGHT, window.innerHeight - 180);
    height = Math.min(
      maxHeight,
      Math.max(MIN_HEIGHT, resizeStart.height + resizeStart.y - event.clientY),
    );
  }

  function stopResize(): void {
    resizeStart = null;
    window.removeEventListener("pointermove", handleResizeMove);
    fitTerminal(activeId);
  }

  $effect(() => {
    if (!open) return;
    const id = activeId;
    if (!id) return;
    void tick().then(() => fitTerminal(id));
  });

  onMount(() => {
    void ensureListeners().catch(() => {
      // A project terminal will retry when the user opens one.
    });
  });

  onDestroy(() => {
    window.removeEventListener("pointermove", handleResizeMove);
    for (const unlisten of unlisteners) unlisten();
    for (const [id, runtime] of runtimes) {
      runtime.resizeObserver?.disconnect();
      for (const subscription of runtime.subscriptions) subscription.dispose();
      runtime.term.dispose();
      void terminalClose(id).catch(() => {});
    }
    runtimes.clear();
  });
</script>

<div
  class={`terminal-panel ${open ? "" : "collapsed"}`}
  style={`height:${height}px`}
  aria-hidden={!open}
>
  <div
    class="terminal-resize-handle"
    role="separator"
    aria-orientation="horizontal"
    aria-label="Resize terminal panel"
    onpointerdown={startResize}
  ></div>
  <div class="terminal-header">
    <div class="terminal-tabs" role="tablist" aria-label="Terminals">
      {#each tabs as tab (tab.id)}
        <div class={`terminal-tab ${activeId === tab.id ? "active" : ""}`}>
          <button
            type="button"
            class="terminal-tab-label"
            role="tab"
            aria-selected={activeId === tab.id}
            title={`${tab.title} — ${tab.cwd}`}
            onclick={() => activateSession(tab.id)}
          >
            <Icon name={tab.role === "run" ? "play_arrow" : "terminal"} size={13} />
            <span class="terminal-tab-title">{tab.title}</span>
            {#if tab.exited}
              <span class="terminal-tab-exited">exited</span>
            {/if}
          </button>
          <button
            type="button"
            class="terminal-tab-close"
            aria-label={`Close ${tab.title}`}
            title="Close terminal"
            onclick={() => void closeSession(tab.id)}
          >
            <Icon name="close" size={13} />
          </button>
        </div>
      {/each}
      <button
        type="button"
        class="terminal-icon-button"
        aria-label="New terminal"
        title="New terminal in project"
        disabled={!root}
        onclick={() => void newShell()}
      >
        <Icon name="add" size={16} />
      </button>
    </div>
    <div class="terminal-actions">
      <button
        type="button"
        class="terminal-icon-button"
        aria-label="Hide terminal"
        title="Hide terminal"
        onclick={hide}
      >
        <Icon name="close" size={16} />
      </button>
    </div>
  </div>
  <div class="terminal-body">
    {#if tabs.length === 0}
      <div class="terminal-empty">
        <Icon name="terminal" size={20} />
        <span>No terminal sessions.</span>
        <button
          type="button"
          class="secondary-button"
          disabled={!root}
          onclick={() => void newShell()}
        >
          New Terminal
        </button>
      </div>
    {/if}
    {#each tabs as tab (tab.id)}
      <div
        class={`terminal-instance ${activeId === tab.id ? "active" : ""}`}
        {@attach terminalContainer(tab.id)}
      ></div>
    {/each}
  </div>
</div>

<style>
  .terminal-panel {
    position: relative;
    flex: none;
    display: flex;
    flex-direction: column;
    min-height: 120px;
    background: #0f1115;
    border-top: 1px solid var(--border-strong);
    color: var(--text);
    font-size: 12px;
  }

  .terminal-panel.collapsed {
    display: none;
  }

  .terminal-resize-handle {
    position: absolute;
    z-index: 3;
    top: -3px;
    left: 0;
    right: 0;
    height: 6px;
    cursor: ns-resize;
    touch-action: none;
  }

  .terminal-resize-handle:hover,
  .terminal-resize-handle:active {
    background: color-mix(in srgb, var(--accent) 55%, transparent);
  }

  .terminal-header {
    flex: none;
    display: flex;
    align-items: center;
    justify-content: space-between;
    gap: 8px;
    height: 32px;
    padding: 0 6px 0 4px;
    background: var(--bg-tab-bar);
    border-bottom: 1px solid var(--border);
  }

  .terminal-tabs {
    display: flex;
    align-items: stretch;
    gap: 2px;
    min-width: 0;
    height: 100%;
    overflow-x: auto;
  }

  .terminal-tab {
    display: inline-flex;
    align-items: stretch;
    flex: none;
    max-width: 220px;
    border-bottom: 2px solid transparent;
    color: var(--text-muted);
  }

  .terminal-tab.active {
    color: var(--text-strong);
    border-bottom-color: var(--accent);
    background: color-mix(in srgb, #0f1115 55%, transparent);
  }

  .terminal-tab-label {
    display: inline-flex;
    align-items: center;
    gap: 6px;
    min-width: 0;
    padding: 0 4px 0 9px;
    font-size: 11px;
  }

  .terminal-tab-label:hover {
    color: var(--text);
  }

  .terminal-tab-title {
    overflow: hidden;
    text-overflow: ellipsis;
    white-space: nowrap;
  }

  .terminal-tab-exited {
    flex: none;
    padding: 1px 5px;
    border-radius: 999px;
    background: var(--danger-bg);
    color: var(--danger-text);
    font-size: 9px;
    font-weight: 700;
    text-transform: uppercase;
    letter-spacing: 0.04em;
  }

  .terminal-tab-close,
  .terminal-icon-button {
    display: inline-flex;
    align-items: center;
    justify-content: center;
    flex: none;
    width: 24px;
    height: 24px;
    border-radius: 4px;
    color: var(--text-muted);
  }

  .terminal-tab-close {
    align-self: center;
    margin-right: 3px;
    width: 20px;
    height: 20px;
  }

  .terminal-tab-close:hover,
  .terminal-icon-button:hover:not(:disabled) {
    background: var(--bg-hover);
    color: var(--text);
  }

  .terminal-tabs > .terminal-icon-button {
    align-self: center;
    margin-left: 2px;
  }

  .terminal-actions {
    display: flex;
    align-items: center;
    flex: none;
  }

  .terminal-body {
    position: relative;
    flex: 1;
    min-height: 0;
    overflow: hidden;
    background: #0f1115;
  }

  .terminal-instance {
    position: absolute;
    inset: 0;
    display: none;
    padding: 6px 4px 4px 8px;
  }

  .terminal-instance.active {
    display: block;
  }

  .terminal-instance :global(.xterm) {
    height: 100%;
  }

  .terminal-instance :global(.xterm-viewport) {
    background-color: transparent !important;
  }

  .terminal-empty {
    display: flex;
    align-items: center;
    justify-content: center;
    gap: 10px;
    height: 100%;
    color: #9ca3af;
    font-size: 12px;
  }
</style>
