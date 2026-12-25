<script lang="ts">
  import Icon from "./Icon.svelte";
  import VariableTypePicker from "./VariableTypePicker.svelte";
  import { onMount, tick } from "svelte";
  import { detectPythonVersion, detectRustVersion } from "../lib/tauri";
  import {
    defaultScriptFileName,
    validateBaseNodeInput,
    type CreateBaseNodeInput,
    type CreatedBaseNode,
    type PinInput,
  } from "../lib/scaffold";
  import { createBaseNodeFiles } from "../lib/scaffoldService";
  import {
    validateAgentNodeInput,
    type AgentNodeInput,
  } from "../lib/agentNode";
  import { createAgentNode, type CreatedAgentNode } from "../lib/agentNodeService";
  import {
    isConnectionConfigured,
    readOpenCodeConnection,
  } from "../lib/opencodeSettings";
  import {
    defaultLanguageVersion,
    isNodeLanguage,
    scriptExtension,
    type NodeLanguage,
  } from "../lib/languages";
  import type { OpenCodeConnection, ProjectModel } from "../lib/types";

  interface Props {
    project: ProjectModel;
    directory: string;
    onClose: () => void;
    onCreated: (result: CreatedBaseNode) => Promise<void> | void;
    onAgentCreated?: (result: CreatedAgentNode) => Promise<void> | void;
    onOpenSettings?: () => void;
  }

  let {
    project,
    directory,
    onClose,
    onCreated,
    onAgentCreated,
    onOpenSettings,
  }: Props = $props();

  let agentEnabled = $state(true);
  let contractExpanded = $state(false);
  let name = $state("");
  let scriptFile = $state("");
  let scriptTouched = $state(false);
  let language = $state<NodeLanguage>("python");
  let languageVersion = $state(defaultLanguageVersion("python"));
  let execIn = $state(1);
  let execOut = $state(1);
  let inputs = $state<PinInput[]>([{ name: "x", type: "int" }]);
  let outputs = $state<PinInput[]>([{ name: "result", type: "int" }]);
  let errorEnabled = $state(false);
  let errorName = $state("error");
  let errorType = $state("string");
  let prompt = $state("");
  let autonomous = $state(false);
  let connection = $state<OpenCodeConnection | null>(null);
  let submitting = $state(false);
  let submitError = $state<string | null>(null);
  let nameInput = $state<HTMLInputElement | null>(null);

  const errorPinsAvailable = $derived(execIn + execOut > 0);
  const connectionReady = $derived(isConnectionConfigured(connection));
  const extension = $derived(scriptExtension(language));
  const scriptPlaceholder = $derived(defaultScriptFileName("add_one", language));
  const mode = $derived(
    !agentEnabled ? "manual" : contractExpanded ? "expanded" : "simple",
  );

  function currentContract(): CreateBaseNodeInput {
    return {
      name,
      language,
      scriptFile,
      languageVersion,
      execIn,
      execOut,
      inputs: inputs.map((pin) => ({ ...pin })),
      outputs: outputs.map((pin) => ({ ...pin })),
      errorEnabled: errorEnabled && errorPinsAvailable,
      errorName,
      errorType,
    };
  }

  function currentAgentInput(): AgentNodeInput {
    if (mode === "simple") {
      return {
        mode: "simple",
        name,
        language,
        languageVersion,
        prompt,
        autonomous,
      };
    }
    return {
      mode: "expanded",
      contract: currentContract(),
      prompt,
      autonomous,
    };
  }

  const manualValidation = $derived(validateBaseNodeInput(project, directory, currentContract()));
  const agentValidation = $derived(validateAgentNodeInput(project, directory, currentAgentInput()));
  const validation = $derived(agentEnabled ? agentValidation : manualValidation);
  const directoryLabel = $derived(directory || "(project root)");

  function detectVersion(next: NodeLanguage): void {
    const detector = next === "rust" ? detectRustVersion : detectPythonVersion;
    void detector()
      .then((version) => {
        if (version && language === next) languageVersion = version;
      })
      .catch(() => undefined);
  }

  onMount(() => {
    connection = readOpenCodeConnection();
    detectVersion(language);
    void tick().then(() => nameInput?.focus());
  });

  function handleAgentModeChange(event: Event): void {
    agentEnabled = (event.currentTarget as HTMLInputElement).checked;
    if (!agentEnabled) contractExpanded = false;
  }

  function handleLanguageChange(event: Event): void {
    const value = (event.currentTarget as HTMLSelectElement).value;
    if (!isNodeLanguage(value)) return;
    language = value;
    languageVersion = defaultLanguageVersion(value);
    detectVersion(value);
    if (!scriptTouched) {
      scriptFile = defaultScriptFileName(name, value);
    } else if (scriptFile) {
      scriptFile = scriptFile.replace(/\.(py|rs)$/i, scriptExtension(value));
    }
  }

  function handleNameInput(event: Event): void {
    const value = (event.currentTarget as HTMLInputElement).value;
    name = value;
    if (!scriptTouched) {
      scriptFile = defaultScriptFileName(value, language);
    }
  }

  function handleScriptInput(event: Event): void {
    scriptFile = (event.currentTarget as HTMLInputElement).value;
    scriptTouched = true;
  }

  function updatePin(kind: "inputs" | "outputs", index: number, field: "name" | "type", value: string): void {
    if (kind === "inputs") {
      inputs = inputs.map((pin, pinIndex) =>
        pinIndex === index ? { ...pin, [field]: value } : pin,
      );
    } else {
      outputs = outputs.map((pin, pinIndex) =>
        pinIndex === index ? { ...pin, [field]: value } : pin,
      );
    }
  }

  function addPin(kind: "inputs" | "outputs"): void {
    const row: PinInput = { name: "", type: "int" };
    if (kind === "inputs") inputs = [...inputs, row];
    else outputs = [...outputs, row];
  }

  function removePin(kind: "inputs" | "outputs", index: number): void {
    if (kind === "inputs") inputs = inputs.filter((_, pinIndex) => pinIndex !== index);
    else outputs = outputs.filter((_, pinIndex) => pinIndex !== index);
  }

  function handleExecIn(event: Event): void {
    execIn = (event.currentTarget as HTMLInputElement).checked ? 1 : 0;
    if (execIn + execOut === 0) errorEnabled = false;
  }

  function handleExecOut(event: Event): void {
    execOut = (event.currentTarget as HTMLInputElement).checked ? 1 : 0;
    if (execIn + execOut === 0) errorEnabled = false;
  }

  async function handleSubmit(event: SubmitEvent): Promise<void> {
    event.preventDefault();
    if (submitting || !validation.valid) return;
    if (agentEnabled && (!connectionReady || !connection || !onAgentCreated)) return;
    submitting = true;
    submitError = null;
    try {
      if (agentEnabled && connection && onAgentCreated) {
        const result = await createAgentNode(
          project,
          directory,
          currentAgentInput(),
          connection,
        );
        await onAgentCreated(result);
      } else {
        const result = await createBaseNodeFiles(project, directory, currentContract());
        await onCreated(result);
      }
      onClose();
    } catch (error) {
      submitError = error instanceof Error ? error.message : String(error);
    } finally {
      submitting = false;
    }
  }

  function handleKeydown(event: KeyboardEvent): void {
    if (event.key === "Escape" && !submitting) {
      event.preventDefault();
      onClose();
    }
  }
</script>

{#snippet contractControls(includeIdentity: boolean)}
  {#if includeIdentity}
    <div class="form-row two-col">
      <label class="field">
        <span>Node name</span>
        <input
          bind:this={nameInput}
          value={name}
          oninput={handleNameInput}
          placeholder="add_one"
          spellcheck="false"
          autocomplete="off"
        />
      </label>
      <label class="field">
        <span>Language</span>
        <select
          class="language-select"
          value={language}
          onchange={handleLanguageChange}
          disabled={submitting}
          aria-label="Node language"
        >
          <option value="python">Python</option>
          <option value="rust">Rust</option>
        </select>
      </label>
    </div>
  {/if}

  <div class="form-row two-col">
    <label class="field">
      <span>Script file</span>
      <input
        value={scriptFile}
        oninput={handleScriptInput}
        placeholder={scriptPlaceholder}
        spellcheck="false"
        autocomplete="off"
      />
    </label>
    <label class="field">
      <span>Language version</span>
      <input bind:value={languageVersion} spellcheck={false} autocomplete="off" />
    </label>
  </div>

  {#if language === "rust"}
    <p class="field-hint">
      Rust scripts are synchronous functions named after the node. Pin types use bool,
      int, float, string, bytes, any, list&lt;T&gt;, and map&lt;string, T&gt;.
    </p>
  {/if}

  <fieldset class="field-group">
    <legend>Exec pins</legend>
    <div class="toggle-row">
      <label class="checkbox-label">
        <input type="checkbox" checked={execIn === 1} onchange={handleExecIn} />
        Exec input
      </label>
      <label class="checkbox-label">
        <input type="checkbox" checked={execOut === 1} onchange={handleExecOut} />
        Exec output
      </label>
    </div>
  </fieldset>

  <fieldset class="field-group">
    <legend>Inputs</legend>
    <div class="pin-rows">
      {#each inputs as pin, index (`input-${index}`)}
        <div class="pin-row">
          <input
            value={pin.name}
            oninput={(event) =>
              updatePin("inputs", index, "name", (event.currentTarget as HTMLInputElement).value)}
            placeholder="name"
            aria-label={`Input ${index + 1} name`}
          />
          <VariableTypePicker
            mode="canonical"
            value={pin.type}
            allowResource={false}
            ariaLabel={`Input ${index + 1} type`}
            disabled={submitting}
            onChange={(value) => updatePin("inputs", index, "type", value)}
          />
          <button
            type="button"
            class="row-remove"
            onclick={() => removePin("inputs", index)}
            aria-label={`Remove input ${index + 1}`}
          >
            <Icon name="close" size={14} />
          </button>
        </div>
      {/each}
    </div>
    <button type="button" class="add-row-button" onclick={() => addPin("inputs")}>
      + Add input
    </button>
  </fieldset>

  <fieldset class="field-group">
    <legend>Outputs</legend>
    <div class="pin-rows">
      {#each outputs as pin, index (`output-${index}`)}
        <div class="pin-row">
          <input
            value={pin.name}
            oninput={(event) =>
              updatePin("outputs", index, "name", (event.currentTarget as HTMLInputElement).value)}
            placeholder="name"
            aria-label={`Output ${index + 1} name`}
          />
          <VariableTypePicker
            mode="canonical"
            value={pin.type}
            allowResource={false}
            ariaLabel={`Output ${index + 1} type`}
            disabled={submitting}
            onChange={(value) => updatePin("outputs", index, "type", value)}
          />
          <button
            type="button"
            class="row-remove"
            onclick={() => removePin("outputs", index)}
            aria-label={`Remove output ${index + 1}`}
          >
            <Icon name="close" size={14} />
          </button>
        </div>
      {/each}
    </div>
    <button type="button" class="add-row-button" onclick={() => addPin("outputs")}>
      + Add output
    </button>
  </fieldset>

  <fieldset class="field-group">
    <legend>Error pins</legend>
    <label class="checkbox-label">
      <input
        type="checkbox"
        checked={errorEnabled && errorPinsAvailable}
        disabled={!errorPinsAvailable}
        onchange={(event) => (errorEnabled = (event.currentTarget as HTMLInputElement).checked)}
      />
      Add error exec + data output pins
    </label>
    {#if !errorPinsAvailable}
      <p class="field-hint">Error pins require at least one normal exec pin.</p>
    {/if}
    {#if errorEnabled && errorPinsAvailable}
      <div class="form-row two-col error-inputs">
        <label class="field">
          <span>Error name</span>
          <input bind:value={errorName} spellcheck={false} />
        </label>
        <label class="field">
          <span>Error type</span>
          <input bind:value={errorType} spellcheck={false} />
        </label>
      </div>
    {/if}
  </fieldset>
{/snippet}

<svelte:window onkeydown={handleKeydown} />

<div
  class="modal-backdrop"
  role="presentation"
  onclick={(event) => {
    if (event.target === event.currentTarget && !submitting) onClose();
  }}
>
  <div class="modal-card" role="dialog" aria-modal="true" aria-labelledby="new-node-title">
    <header class="modal-header">
      <div>
        <h2 id="new-node-title">New Node</h2>
        <div class="modal-subtitle mono">{directoryLabel}</div>
      </div>
      <button class="modal-close" onclick={onClose} disabled={submitting} aria-label="Close">
        <Icon name="close" size={20} />
      </button>
    </header>

    <form class="modal-form" onsubmit={handleSubmit}>
      <label class="agent-mode-toggle">
        <input
          class="toggle-switch"
          type="checkbox"
          role="switch"
          aria-label="Build node with Agent"
          checked={agentEnabled}
          disabled={submitting}
          onchange={handleAgentModeChange}
        />
        <span class="agent-mode-copy">
          <strong>Build node with Agent</strong>
          <small>
            {#if agentEnabled}
              {mode === "simple"
                ? "Describe the node; OpenCode fills the scaffolded contract, script, and tests."
                : "OpenCode implements the script and tests for the contract below."}
            {:else}
              Turn off to define the node contract manually and create an empty node.
            {/if}
          </small>
        </span>
      </label>

      {#if agentEnabled}
        <div class="form-row two-col">
          <label class="field">
            <span>Node name</span>
            <input
              bind:this={nameInput}
              value={name}
              oninput={handleNameInput}
              placeholder="add_one"
              spellcheck="false"
              autocomplete="off"
            />
          </label>
          <label class="field">
            <span>Language</span>
            <select
              class="language-select"
              value={language}
              onchange={handleLanguageChange}
              disabled={submitting}
              aria-label="Node language"
            >
              <option value="python">Python</option>
              <option value="rust">Rust</option>
            </select>
          </label>
        </div>

        <section class="agent-section" aria-label="OpenCode agent handoff">
          {#if !connectionReady}
            <div class="form-warnings">
              <div class="form-warning">
                No OpenCode connection is configured. Connect OpenCode in Settings first.
                {#if onOpenSettings}
                  <button type="button" class="inline-link-button" onclick={onOpenSettings}>
                    Open Settings
                  </button>
                {/if}
              </div>
            </div>
          {:else}
            <div class="agent-connection-row">
              <span class="settings-status-pill ok">OpenCode configured</span>
              <span class="details-muted mono">{connection?.executable}</span>
            </div>
          {/if}

          <label class="field prompt-field">
            <span>Prompt</span>
            <textarea
              bind:value={prompt}
              rows="5"
              placeholder="Describe what this node should do. The IDE adds Saber's file, contract, test, and permission instructions."
              spellcheck="false"
            ></textarea>
          </label>

          <label class="checkbox-label agent-autonomous-toggle">
            <input type="checkbox" bind:checked={autonomous} />
            Build autonomously (one-shot, no interactive questions)
          </label>

          <div class="agent-permission-note">
            {#if mode === "simple"}
              The agent can edit only the scaffolded <span class="mono">{name.trim() || "<node>"}.saber</span>,
              script, and sibling <span class="mono">.tests</span>. The existing
              <span class="mono">.saber</span> catalog is read-only; your fragment is merged on first
              compilation. Shell and outside-project access are denied.
            {:else}
              The agent can edit only <span class="mono">{scriptFile || `<script>${extension}`}</span>
              and the sibling <span class="mono">.tests</span>. Shell and outside-project access are
              denied. <span class="mono">.saber</span> is populated automatically from this contract
              and is protected.
            {/if}
          </div>
        </section>

        <details class="contract-fold" bind:open={contractExpanded}>
          <summary>Define node contract manually</summary>
          <div class="contract-fold-body">
            {@render contractControls(false)}
          </div>
        </details>
      {:else}
        {@render contractControls(true)}
      {/if}

      {#if !validation.valid}
        <div class="form-errors">
          {#each validation.errors as error, index (`${index}:${error}`)}
            <div class="form-error">{error}</div>
          {/each}
        </div>
      {/if}

      {#if submitError}
        <div class="form-submit-error">{submitError}</div>
      {/if}

      <footer class="modal-actions">
        <button type="button" class="secondary-button" onclick={onClose} disabled={submitting}>
          Cancel
        </button>
        <button
          type="submit"
          class="primary-button"
          disabled={submitting || !validation.valid || (agentEnabled && (!connectionReady || !onAgentCreated))}
        >
          {#if submitting}
            {agentEnabled ? (autonomous ? "Starting build…" : "Starting session…") : "Creating…"}
          {:else}
            {agentEnabled
              ? autonomous
                ? "Create Node & Build"
                : "Create Node & Open Session"
              : "Create Node"}
          {/if}
        </button>
      </footer>
    </form>
  </div>
</div>
