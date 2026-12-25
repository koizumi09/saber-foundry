<script lang="ts">
  import Icon from "./Icon.svelte";
  import VariableTypePicker from "./VariableTypePicker.svelte";
  import { onMount, untrack } from "svelte";
  import { detectPythonVersion, detectRustVersion } from "../lib/tauri";
  import {
    defaultLanguageVersion,
    isNodeLanguage,
    type NodeLanguage,
  } from "../lib/languages";
  import {
    editContractPath,
    nodeContractFromDefinition,
    validateEditAgentInput,
    validateEditNodeInput,
  } from "../lib/editNode";
  import {
    editNodeWithAgent,
    saveEditedNodeContract,
    type EditedNodeWithAgent,
    type SavedNodeContract,
  } from "../lib/editNodeService";
  import {
    isConnectionConfigured,
    readOpenCodeConnection,
  } from "../lib/opencodeSettings";
  import type { CreateBaseNodeInput, PinInput } from "../lib/scaffold";
  import type { NodeDefinition, OpenCodeConnection, ProjectModel } from "../lib/types";

  interface Props {
    project: ProjectModel;
    definition: NodeDefinition;
    onClose: () => void;
    onSaved: (result: SavedNodeContract) => Promise<void> | void;
    onAgentStarted?: (result: EditedNodeWithAgent) => Promise<void> | void;
    onOpenSettings?: () => void;
  }

  let {
    project,
    definition,
    onClose,
    onSaved,
    onAgentStarted,
    onOpenSettings,
  }: Props = $props();

  const initial = untrack(() => nodeContractFromDefinition(definition));

  let agentEnabled = $state(false);
  let contractExpanded = $state(false);
  let name = $state(untrack(() => definition.name));
  let language = $state<NodeLanguage>(
    isNodeLanguage(initial.language ?? "") ? (initial.language as NodeLanguage) : "python",
  );
  let languageVersion = $state(initial.languageVersion);
  let scriptFile = $state(initial.scriptFile);
  let execIn = $state(initial.execIn);
  let execOut = $state(initial.execOut);
  let inputs = $state<PinInput[]>(initial.inputs.map((pin) => ({ ...pin })));
  let outputs = $state<PinInput[]>(initial.outputs.map((pin) => ({ ...pin })));
  let errorEnabled = $state(initial.errorEnabled);
  let errorName = $state(initial.errorName);
  let errorType = $state(initial.errorType);
  let prompt = $state("");
  let autonomous = $state(false);
  let connection = $state<OpenCodeConnection | null>(null);
  let submitting = $state(false);
  let submitError = $state<string | null>(null);

  const errorPinsAvailable = $derived(execIn + execOut > 0);
  const connectionReady = $derived(isConnectionConfigured(connection));
  const contractPath = $derived(editContractPath(definition));
  const directoryLabel = $derived(definition.directory || "(project root)");
  const isFragment = $derived(Boolean(definition.fragmentPath));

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

  const manualValidation = $derived(
    validateEditNodeInput(project, definition, currentContract()),
  );
  const agentValidation = $derived(
    validateEditAgentInput(project, definition, {
      contract: currentContract(),
      prompt,
      autonomous,
    }),
  );
  const validation = $derived(agentEnabled ? agentValidation : manualValidation);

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
  }

  function updatePin(
    kind: "inputs" | "outputs",
    index: number,
    field: "name" | "type",
    value: string,
  ): void {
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
    if (agentEnabled && (!connectionReady || !connection || !onAgentStarted)) return;
    submitting = true;
    submitError = null;
    try {
      if (agentEnabled && connection && onAgentStarted) {
        const result = await editNodeWithAgent(
          project,
          definition,
          { contract: currentContract(), prompt, autonomous },
          connection,
        );
        await onAgentStarted(result);
      } else {
        const result = await saveEditedNodeContract(
          project,
          definition,
          currentContract(),
        );
        await onSaved(result);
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

{#snippet contractControls()}
  <div class="form-row two-col">
    <label class="field">
      <span>Node name</span>
      <input value={name} disabled spellcheck="false" autocomplete="off" />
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

  <div class="form-row two-col">
    <label class="field">
      <span>Script file</span>
      <input
        bind:value={scriptFile}
        placeholder={`${definition.name}.${language === "rust" ? "rs" : "py"}`}
        spellcheck="false"
        autocomplete="off"
      />
    </label>
    <label class="field">
      <span>Language version</span>
      <input bind:value={languageVersion} spellcheck={false} autocomplete="off" />
    </label>
  </div>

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
  <div class="modal-card" role="dialog" aria-modal="true" aria-labelledby="edit-node-title">
    <header class="modal-header">
      <div>
        <h2 id="edit-node-title">Edit Node Contract</h2>
        <div class="modal-subtitle mono">
          {definition.name} · {directoryLabel} · {contractPath}
          {#if isFragment} · pending fragment{/if}
        </div>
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
          aria-label="Edit node with Agent"
          checked={agentEnabled}
          disabled={submitting}
          onchange={handleAgentModeChange}
        />
        <span class="agent-mode-copy">
          <strong>Edit node with Agent</strong>
          <small>
            {#if agentEnabled}
              Describe the change; OpenCode can update this node's contract entry, script, and tests in one session.
            {:else}
              Turn on to edit the contract, script, and tests through an OpenCode agent prompt.
            {/if}
          </small>
        </span>
      </label>

      {#if agentEnabled}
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
              placeholder="Describe how the node contract or implementation should change. The IDE adds Saber's file, contract, test, and permission instructions."
              spellcheck="false"
            ></textarea>
          </label>

          <label class="checkbox-label agent-autonomous-toggle">
            <input type="checkbox" bind:checked={autonomous} />
            Edit autonomously (one-shot, no interactive questions)
          </label>

          <div class="agent-permission-note">
            {#if isFragment}
              The agent can edit this node's fragment <span class="mono">{contractPath}</span>,
              script, and sibling <span class="mono">.tests</span>. Shell and outside-project access
              are denied.
            {:else}
              The agent can edit <span class="mono">{contractPath}</span> (only this node's
              entry — sibling nodes are off-limits by instruction), its script, and sibling
              <span class="mono">.tests</span>. Shell and outside-project access are denied.
            {/if}
            The contract fields below are saved before the session starts.
          </div>
        </section>

        <details class="contract-fold" bind:open={contractExpanded}>
          <summary>Contract changes (optional)</summary>
          <div class="contract-fold-body">
            {@render contractControls()}
          </div>
        </details>
      {:else}
        {@render contractControls()}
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
          disabled={submitting || !validation.valid || (agentEnabled && (!connectionReady || !onAgentStarted))}
        >
          {#if submitting}
            {agentEnabled ? (autonomous ? "Saving & starting build…" : "Saving & starting session…") : "Saving…"}
          {:else}
            {agentEnabled
              ? autonomous
                ? "Save Contract & Build"
                : "Save Contract & Open Session"
              : "Save Contract"}
          {/if}
        </button>
      </footer>
    </form>
  </div>
</div>
