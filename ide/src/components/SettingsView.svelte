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

  interface Props {
    onClose: () => void;
    onNotify?: (message: string) => void;
  }

  let { onClose, onNotify }: Props = $props();

  let executable = $state("opencode");
  let serverUrl = $state("");
  let password = $state("");
  let hasSavedConnection = $state(false);
  let testing = $state(false);
  let status = $state<"idle" | "connected" | "error">("idle");
  let statusMessage = $state<string | null>(null);
  let connectedStatus = $state<OpenCodeConnectionStatus | null>(null);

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
      <h1>Connections</h1>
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
</div>
