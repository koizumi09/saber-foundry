<script lang="ts">
  import Icon from "./Icon.svelte";
  import { onMount, tick } from "svelte";
  import { basename } from "../lib/catalog";
  import { importExcalidrawGraph } from "../lib/canvas/excalidraw";
  import {
    extractGraphNodeInterface,
    graphNodeCatalogDirectory,
    validateGraphNodeInput,
    type CreatedGraphNode,
    type GraphNodeMode,
  } from "../lib/graphNode";
  import { createGraphNodeEntry } from "../lib/graphNodeService";
  import { catalogPathForDirectory, type PinInput } from "../lib/scaffold";
  import { readTextFile } from "../lib/tauri";
  import type { ProjectModel } from "../lib/types";

  interface Props {
    project: ProjectModel;
    graphPath: string;
    onClose: () => void;
    onCreated: (result: CreatedGraphNode) => Promise<void> | void;
  }

  let { project, graphPath, onClose, onCreated }: Props = $props();

  let name = $state("");
  let mode = $state<GraphNodeMode>("control");
  let inputs = $state<PinInput[]>([]);
  let outputs = $state<PinInput[]>([]);
  let errorEnabled = $state(false);
  let errorName = $state("error");
  let errorType = $state("string");
  let warnings = $state<string[]>([]);
  let loading = $state(true);
  let loadError = $state<string | null>(null);
  let submitting = $state(false);
  let submitError = $state<string | null>(null);
  let nameInput = $state<HTMLInputElement | null>(null);

  const catalogPath = $derived(
    catalogPathForDirectory(graphNodeCatalogDirectory(graphPath)),
  );
  const effectiveErrorEnabled = $derived(errorEnabled && mode === "control");
  const validation = $derived(
    validateGraphNodeInput(project, graphPath, {
      name,
      mode,
      inputs,
      outputs,
      errorEnabled: effectiveErrorEnabled,
      errorName,
      errorType,
    }),
  );

  onMount(() => {
    name = basename(graphPath).replace(/\.excalidraw$/, "") || "graph";
    void loadGraphInterface();
  });

  async function loadGraphInterface(): Promise<void> {
    loading = true;
    loadError = null;
    try {
      const text = await readTextFile(project.root, graphPath);
      const raw = JSON.parse(text) as unknown;
      const imported = importExcalidrawGraph(raw, project);
      const parsed = extractGraphNodeInterface(imported.graph);
      inputs = parsed.inputs.length > 0 ? parsed.inputs : [];
      outputs = parsed.outputs.length > 0 ? parsed.outputs : [];
      warnings = [...parsed.warnings];
      if (imported.diagnostics.some((diagnostic) => diagnostic.severity === "error")) {
        warnings.push("The graph currently has diagnostics; check its start/return pins.");
      }
    } catch (error) {
      loadError = error instanceof Error ? error.message : String(error);
    } finally {
      loading = false;
      await tick();
      nameInput?.focus();
    }
  }

  function currentInput() {
    return {
      name,
      mode,
      inputs: inputs.map((pin) => ({ ...pin })),
      outputs: outputs.map((pin) => ({ ...pin })),
      errorEnabled: effectiveErrorEnabled,
      errorName,
      errorType,
    };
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
    const row: PinInput = { name: "", type: "" };
    if (kind === "inputs") inputs = [...inputs, row];
    else outputs = [...outputs, row];
  }

  function removePin(kind: "inputs" | "outputs", index: number): void {
    if (kind === "inputs") inputs = inputs.filter((_, pinIndex) => pinIndex !== index);
    else outputs = outputs.filter((_, pinIndex) => pinIndex !== index);
  }

  async function handleSubmit(event: SubmitEvent): Promise<void> {
    event.preventDefault();
    if (submitting || loading || loadError || !validation.valid) return;
    submitting = true;
    submitError = null;
    try {
      const result = await createGraphNodeEntry(project, graphPath, currentInput());
      await onCreated(result);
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

<svelte:window onkeydown={handleKeydown} />

<div
  class="modal-backdrop"
  role="presentation"
  onclick={(event) => {
    if (event.target === event.currentTarget && !submitting) onClose();
  }}
>
  <div class="modal-card" role="dialog" aria-modal="true" aria-labelledby="use-graph-node-title">
    <header class="modal-header">
      <div>
        <h2 id="use-graph-node-title">Use Graph as Node</h2>
        <div class="modal-subtitle mono">{graphPath}</div>
      </div>
      <button class="modal-close" onclick={onClose} disabled={submitting} aria-label="Close">
        <Icon name="close" size={20} />
      </button>
    </header>

    {#if loading}
      <div class="modal-form">
        <p class="field-hint">Reading graph interface…</p>
      </div>
    {:else if loadError}
      <div class="modal-form">
        <div class="form-submit-error">Could not read graph: {loadError}</div>
        <footer class="modal-actions">
          <button type="button" class="secondary-button" onclick={onClose}>Close</button>
        </footer>
      </div>
    {:else}
      <form class="modal-form" onsubmit={handleSubmit}>
        <div class="form-row two-col">
          <label class="field">
            <span>Node name</span>
            <input
              bind:this={nameInput}
              value={name}
              oninput={(event) => (name = (event.currentTarget as HTMLInputElement).value)}
              placeholder="my_graph_node"
              spellcheck="false"
              autocomplete="off"
            />
          </label>
          <div class="field">
            <span>Graph file</span>
            <div class="static-value mono" title={graphPath}>{graphPath}</div>
          </div>
        </div>

        <div class="form-row">
          <div class="field" style="width:100%">
            <span>Catalog entry</span>
            <div class="static-value mono">{catalogPath}</div>
          </div>
        </div>

        <fieldset class="field-group">
          <legend>Mode</legend>
          <div class="toggle-row">
            <label class="checkbox-label">
              <input
                type="radio"
                name="graph-node-mode"
                value="pure"
                checked={mode === "pure"}
                onchange={() => (mode = "pure")}
              />
              Pure (exec 0/0)
            </label>
            <label class="checkbox-label">
              <input
                type="radio"
                name="graph-node-mode"
                value="control"
                checked={mode === "control"}
                onchange={() => (mode = "control")}
              />
              Control (exec 1/1)
            </label>
          </div>
          {#if mode === "pure"}
            <p class="field-hint">Pure graph nodes require at least one output and cannot have error pins.</p>
          {/if}
        </fieldset>

        {#if warnings.length > 0}
          <div class="form-warnings">
            {#each warnings as warning, index (`${index}:${warning}`)}
              <div class="form-warning">{warning}</div>
            {/each}
          </div>
        {/if}

        <fieldset class="field-group">
          <legend>Inputs (from start node)</legend>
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
                <input
                  value={pin.type}
                  oninput={(event) =>
                    updatePin("inputs", index, "type", (event.currentTarget as HTMLInputElement).value)}
                  placeholder="type"
                  aria-label={`Input ${index + 1} type`}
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
          <legend>Outputs (from return node)</legend>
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
                <input
                  value={pin.type}
                  oninput={(event) =>
                    updatePin("outputs", index, "type", (event.currentTarget as HTMLInputElement).value)}
                  placeholder="type"
                  aria-label={`Output ${index + 1} type`}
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
              checked={effectiveErrorEnabled}
              disabled={mode !== "control"}
              onchange={(event) => (errorEnabled = (event.currentTarget as HTMLInputElement).checked)}
            />
            Add error exec + data output pins
          </label>
          {#if mode !== "control"}
            <p class="field-hint">Error pins are only available for control graph nodes.</p>
          {/if}
          {#if effectiveErrorEnabled}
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
          <button type="submit" class="primary-button" disabled={submitting || !validation.valid}>
            {submitting ? "Creating…" : "Use Graph as Node"}
          </button>
        </footer>
      </form>
    {/if}
  </div>
</div>
