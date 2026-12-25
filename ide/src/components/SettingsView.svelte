<script lang="ts">
  import { onMount } from "svelte";
  import { testOpenCodeConnection } from "../lib/tauri";
  import {
    clearOpenCodeConnection,
    defaultOpenCodeConnection,
    readOpenCodeConnection,
    writeOpenCodeConnection,
  } from "../lib/opencodeSettings";
  import type { OpenCodeConnection, OpenCodeConnectionStatus } from "../lib/types";
  import type { EdgeStyle } from "../lib/canvas/edgeStyle";
  import {
    MAX_OVERLAY_INSET,
    MIN_OVERLAY_INSET,
    normalizeOverlayInset,
  } from "../lib/canvas/overlaySettings";
  import {
    KEYBINDING_ACTIONS,
    bindingFromEvent,
    defaultKeybindings,
    normalizeBinding,
    validateBinding,
    type Keybindings,
  } from "../lib/keybindings";

  interface Props {
    bindings: Keybindings;
    onBindingsChange: (bindings: Keybindings) => void;
    edgeStyle: EdgeStyle;
    onEdgeStyleChange: (style: EdgeStyle) => void;
    overlayInset: number;
    onOverlayInsetChange: (value: number) => void;
    onClose: () => void;
    onNotify?: (message: string) => void;
  }

  let {
    bindings,
    onBindingsChange,
    edgeStyle,
    onEdgeStyleChange,
    overlayInset,
    onOverlayInsetChange,
    onClose,
    onNotify,
  }: Props = $props();

  let executable = $state("opencode");
  let serverUrl = $state("");
  let password = $state("");
  let hasSavedConnection = $state(false);
  let testing = $state(false);
  let status = $state<"idle" | "connected" | "error">("idle");
  let statusMessage = $state<string | null>(null);
  let connectedStatus = $state<OpenCodeConnectionStatus | null>(null);
  let recordingAction = $state<string | null>(null);
  let bindingError = $state<string | null>(null);

  function startRecording(actionId: string): void {
    recordingAction = actionId;
    bindingError = null;
  }

  function restoreDefaultBindings(): void {
    recordingAction = null;
    bindingError = null;
    onBindingsChange(defaultKeybindings());
    onNotify?.("Restored default keyboard shortcuts");
  }

  function handleBindingKeydown(event: KeyboardEvent): void {
    if (!recordingAction) return;
    event.preventDefault();
    event.stopPropagation();
    if (event.key === "Escape") {
      recordingAction = null;
      bindingError = null;
      return;
    }
    const binding = bindingFromEvent(event);
    if (!binding) return;
    const normalized = normalizeBinding(binding);
    const error = validateBinding(bindings, recordingAction, normalized);
    if (error) {
      bindingError = error;
      return;
    }
    onBindingsChange({ ...bindings, [recordingAction]: normalized });
    recordingAction = null;
    bindingError = null;
  }

  function currentConnection(): OpenCodeConnection {
    return {
      executable: executable.trim() || "opencode",
      serverUrl: serverUrl.trim(),
      password,
    };
  }

  async function connect(connection: OpenCodeConnection, save: boolean): Promise<void> {
    testing = true;
    status = "idle";
    statusMessage = null;
    connectedStatus = null;
    try {
      const result = await testOpenCodeConnection(connection);
      if (result.ok) {
        if (save) {
          writeOpenCodeConnection(connection);
          hasSavedConnection = true;
        }
        status = "connected";
        connectedStatus = result;
        statusMessage = null;
        onNotify?.(
          `Connected to OpenCode${result.version ? ` ${result.version}` : ""}`,
        );
      } else {
        status = "error";
        statusMessage = result.message ?? "Connection test failed.";
      }
    } catch (error) {
      status = "error";
      statusMessage = error instanceof Error ? error.message : String(error);
    } finally {
      testing = false;
    }
  }

  function disconnect(): void {
    clearOpenCodeConnection();
    hasSavedConnection = false;
    status = "idle";
    statusMessage = null;
    connectedStatus = null;
    const defaults = defaultOpenCodeConnection();
    executable = defaults.executable;
    serverUrl = defaults.serverUrl;
    password = defaults.password;
    onNotify?.("Disconnected OpenCode");
  }

  onMount(() => {
    const saved = readOpenCodeConnection();
    if (!saved) return;
    executable = saved.executable;
    serverUrl = saved.serverUrl;
    password = saved.password;
    hasSavedConnection = true;
    void connect(saved, false);
  });
</script>

<div class="settings-view" role="region" aria-label="Settings">
  <header class="settings-header">
    <div>
      <span class="details-panel-kicker">Settings</span>
      <h1>Settings</h1>
    </div>
    <button class="modal-close" onclick={onClose} aria-label="Close settings">×</button>
  </header>

  <section class="settings-card">
    <div class="settings-card-header">
      <div>
        <h2>OpenCode</h2>
        <p class="settings-description">
          Connect a local OpenCode background service or an explicit OpenCode server. The IDE
          uses this connection only to create agent sessions; credentials stay in this app,
          not in your project.
        </p>
      </div>
      <span
        class={`settings-status-pill ${status === "connected" ? "ok" : status === "error" ? "error" : ""}`}
      >
        {#if testing}
          testing…
        {:else if status === "connected"}
          connected
        {:else if status === "error"}
          error
        {:else if hasSavedConnection}
          saved
        {:else}
          not connected
        {/if}
      </span>
    </div>

    <form
      class="settings-form"
      onsubmit={(event) => {
        event.preventDefault();
        if (!testing) void connect(currentConnection(), true);
      }}
    >
      <label class="field">
        <span>OpenCode executable</span>
        <input
          bind:value={executable}
          placeholder="opencode"
          spellcheck="false"
          autocomplete="off"
        />
        <small class="field-hint">
          CLI used for `opencode api` calls. Leave blank to use `opencode` from PATH.
        </small>
      </label>

      <label class="field">
        <span>Server URL (optional)</span>
        <input
          bind:value={serverUrl}
          placeholder="http://127.0.0.1:49374"
          spellcheck="false"
          autocomplete="off"
        />
        <small class="field-hint">
          Leave blank to use the local OpenCode background service discovered by the CLI.
        </small>
      </label>

      <label class="field">
        <span>Password (optional)</span>
        <input
          type="password"
          bind:value={password}
          placeholder="OPENCODE_PASSWORD for an explicit server"
          autocomplete="off"
        />
        <small class="field-hint">Sent to the CLI as `OPENCODE_PASSWORD` when connecting to a server URL.</small>
      </label>

      {#if statusMessage}
        <div class="form-submit-error">{statusMessage}</div>
      {/if}

      {#if status === "connected" && connectedStatus}
        <div class="settings-connected">
          <span>Connected</span>
          {#if connectedStatus.version}
            <span class="mono">OpenCode {connectedStatus.version}</span>
          {/if}
          {#if connectedStatus.serverUrl}
            <span class="mono">{connectedStatus.serverUrl}</span>
          {/if}
        </div>
      {/if}

      <div class="settings-actions">
        <button type="submit" class="primary-button" disabled={testing}>
          {testing ? "Connecting…" : hasSavedConnection ? "Reconnect" : "Connect"}
        </button>
        <button
          type="button"
          class="secondary-button"
          onclick={disconnect}
          disabled={testing || (!hasSavedConnection && status === "idle")}
        >
          Disconnect
        </button>
      </div>
    </form>

    <div class="settings-note">
      <strong>Agent session permissions</strong>
      <ul>
        <li>Read-only access to project files</li>
        <li>Edit access only to the node script and its sibling <span class="mono">.tests</span></li>
        <li>No shell access and no access outside the project directory</li>
        <li><span class="mono">.saber</span> is written by the IDE from the node contract, not by the agent</li>
      </ul>
    </div>
  </section>

  <section class="settings-card">
    <div class="settings-card-header">
      <div>
        <h2>Canvas</h2>
        <p class="settings-description">
          Choose how new connections are drawn between nodes. Individual wires can still be
          switched between curved and orthogonal from the wire toolbar.
        </p>
      </div>
    </div>
    <div class="settings-choice-group" role="group" aria-label="Default connection type">
      <button
        type="button"
        class={`settings-choice ${edgeStyle === "curved" ? "active" : ""}`}
        aria-pressed={edgeStyle === "curved"}
        onclick={() => onEdgeStyleChange("curved")}
      >
        <strong>Curved</strong>
        <small>Smooth bezier connections</small>
      </button>
      <button
        type="button"
        class={`settings-choice ${edgeStyle === "orthogonal" ? "active" : ""}`}
        aria-pressed={edgeStyle === "orthogonal"}
        onclick={() => onEdgeStyleChange("orthogonal")}
      >
        <strong>Orthogonal</strong>
        <small>Elbowed connections with right-angle segments</small>
      </button>
    </div>
    <label class="field settings-overlay-inset">
      <span>Graph overlay inset (px)</span>
      <input
        type="number"
        min={MIN_OVERLAY_INSET}
        max={MAX_OVERLAY_INSET}
        step="1"
        value={overlayInset}
        aria-label="Graph overlay inset"
        onchange={(event) =>
          onOverlayInsetChange(
            normalizeOverlayInset((event.currentTarget as HTMLInputElement).value),
          )}
      />
      <small class="field-hint">
        Space around nested graph overlays so the dimmed parent graph stays visible.
      </small>
    </label>
  </section>

  <section class="settings-card">
    <div class="settings-card-header">
      <div>
        <h2>Keyboard Shortcuts</h2>
        <p class="settings-description">
          Click a shortcut, then press the new key combination. Standard editing shortcuts
          (Save, Undo, Run, Tab cycling) stay fixed.
        </p>
      </div>
      <button type="button" class="secondary-button" onclick={restoreDefaultBindings}>
        Restore defaults
      </button>
    </div>
    <div class="settings-shortcuts">
      {#each KEYBINDING_ACTIONS as action (action.id)}
        <div class="settings-shortcut-row">
          <div class="settings-shortcut-copy">
            <span>{action.label}</span>
            <small>{action.group} · {action.scope === "global" ? "global" : "graph"}</small>
          </div>
          <button
            type="button"
            class={`shortcut-binding ${recordingAction === action.id ? "recording" : ""}`}
            onclick={() => startRecording(action.id)}
            aria-label={`Change shortcut for ${action.label}`}
          >
            {recordingAction === action.id ? "Press keys…" : bindings[action.id]}
          </button>
        </div>
      {/each}
    </div>
    {#if bindingError}
      <div class="form-submit-error">{bindingError}</div>
    {/if}
  </section>
</div>

<svelte:window onkeydowncapture={handleBindingKeydown} />
