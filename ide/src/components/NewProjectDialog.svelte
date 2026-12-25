<script lang="ts">
  import Icon from "./Icon.svelte";
  import { onMount, tick } from "svelte";
  import { open } from "@tauri-apps/plugin-dialog";
  import { createProjectDirectory } from "../lib/tauri";
  import { joinProjectPath, validateNewProjectInput } from "../lib/newProject";

  interface Props {
    onClose: () => void;
    onCreated: (root: string) => Promise<void> | void;
  }

  let { onClose, onCreated }: Props = $props();

  let parent = $state("");
  let name = $state("");
  let submitting = $state(false);
  let submitError = $state<string | null>(null);
  let parentInput = $state<HTMLInputElement | null>(null);

  const validation = $derived(validateNewProjectInput({ parent, name }));
  const preview = $derived(joinProjectPath(parent, name));

  onMount(() => {
    void tick().then(() => parentInput?.focus());
  });

  async function chooseLocation(): Promise<void> {
    if (submitting) return;
    submitError = null;
    try {
      const selected = await open({
        directory: true,
        multiple: false,
        title: "Choose Project Location",
      });
      if (!selected || Array.isArray(selected)) return;
      parent = selected as string;
    } catch (error) {
      submitError = `Cannot open project location dialog: ${String(error)}`;
    }
  }

  async function handleSubmit(event: SubmitEvent): Promise<void> {
    event.preventDefault();
    if (submitting || !validation.valid) return;
    submitting = true;
    submitError = null;
    try {
      const root = await createProjectDirectory(parent.trim(), name.trim());
      await onCreated(root);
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
  <div class="modal-card" role="dialog" aria-modal="true" aria-labelledby="new-project-title">
    <header class="modal-header">
      <div>
        <h2 id="new-project-title">New Project</h2>
        <div class="modal-subtitle">Create an empty project folder</div>
      </div>
      <button class="modal-close" onclick={onClose} disabled={submitting} aria-label="Close">
        <Icon name="close" size={20} />
      </button>
    </header>

    <form class="modal-form" onsubmit={handleSubmit}>
      <div class="project-form-fields">
      <label class="field">
        <span>Project location</span>
        <div class="project-location-row">
          <input
            bind:this={parentInput}
            value={parent}
            oninput={(event) => (parent = (event.currentTarget as HTMLInputElement).value)}
            placeholder="/path/to/parent"
            spellcheck="false"
            autocomplete="off"
            aria-label="Project location"
          />
          <button
            type="button"
            class="secondary-button"
            onclick={() => void chooseLocation()}
            disabled={submitting}
          >
            Browse…
          </button>
        </div>
      </label>

      <label class="field">
        <span>Project folder name</span>
        <input
          value={name}
          oninput={(event) => (name = (event.currentTarget as HTMLInputElement).value)}
          placeholder="my-project"
          spellcheck="false"
          autocomplete="off"
          aria-label="Project folder name"
        />
      </label>

      </div>
      <p class="field-hint">
        Creates a new empty directory and opens it as the working directory for the
        project.
      </p>
      {#if parent.trim() && name.trim()}
        <div class="modal-subtitle mono">{preview}</div>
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
        <button type="submit" class="primary-button" disabled={submitting || !validation.valid}>
          {submitting ? "Creating…" : "Create Project"}
        </button>
      </footer>
    </form>
  </div>
</div>

<style>
  .project-form-fields {
    display: flex;
    flex-direction: column;
    gap: 12px;
  }
  .project-location-row {
    display: grid;
    grid-template-columns: minmax(0, 1fr) auto;
    gap: 8px;
  }
</style>
