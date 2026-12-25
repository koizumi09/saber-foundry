<script lang="ts">
  import Icon from "./Icon.svelte";
  import { onMount, tick } from "svelte";
  import {
    defaultGraphFileName,
    validateNewGraphInput,
    type CreatedGraph,
  } from "../lib/graphFile";
  import { createGraphFile } from "../lib/graphFileService";
  import type { ProjectModel } from "../lib/types";

  interface Props {
    project: ProjectModel;
    directory: string;
    onClose: () => void;
    onCreated: (result: CreatedGraph) => Promise<void> | void;
  }

  let { project, directory, onClose, onCreated }: Props = $props();

  let name = $state("");
  let fileName = $state("");
  let fileNameTouched = $state(false);
  let submitting = $state(false);
  let submitError = $state<string | null>(null);
  let nameInput = $state<HTMLInputElement | null>(null);

  const validation = $derived(
    validateNewGraphInput(project, directory, { name, fileName }),
  );
  const directoryLabel = $derived(directory || "(project root)");

  onMount(() => {
    void tick().then(() => nameInput?.focus());
  });

  function handleNameInput(event: Event): void {
    name = (event.currentTarget as HTMLInputElement).value;
    if (!fileNameTouched) fileName = defaultGraphFileName(name);
  }

  function handleFileNameInput(event: Event): void {
    fileName = (event.currentTarget as HTMLInputElement).value;
    fileNameTouched = true;
  }

  async function handleSubmit(event: SubmitEvent): Promise<void> {
    event.preventDefault();
    if (submitting || !validation.valid) return;
    submitting = true;
    submitError = null;
    try {
      const result = await createGraphFile(project, directory, { name, fileName });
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
  <div class="modal-card" role="dialog" aria-modal="true" aria-labelledby="new-graph-title">
    <header class="modal-header">
      <div>
        <h2 id="new-graph-title">New Graph</h2>
        <div class="modal-subtitle mono">{directoryLabel}</div>
      </div>
      <button class="modal-close" onclick={onClose} disabled={submitting} aria-label="Close">
        <Icon name="close" size={20} />
      </button>
    </header>

    <form class="modal-form" onsubmit={handleSubmit}>
      <div class="form-row two-col">
        <label class="field">
          <span>Graph name</span>
          <input
            bind:this={nameInput}
            value={name}
            oninput={handleNameInput}
            placeholder="flow"
            spellcheck={false}
            autocomplete="off"
          />
        </label>
        <label class="field">
          <span>File name</span>
          <input
            value={fileName}
            oninput={handleFileNameInput}
            placeholder="flow.excalidraw"
            spellcheck={false}
            autocomplete="off"
          />
        </label>
      </div>

      <p class="field-hint">Creates a new empty Excalidraw graph in this directory.</p>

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
          {submitting ? "Creating…" : "Create Graph"}
        </button>
      </footer>
    </form>
  </div>
</div>
