<script lang="ts">
  import { onMount, tick } from "svelte";
  import {
    DEFAULT_QUEUE_CAPACITY,
    DEFAULT_QUEUE_ON_FULL,
    validateGraphVariableCapacity,
    validateGraphVariableName,
    type GraphVariableDef,
    type GraphVariableIssue,
    type QueueOnFull,
  } from "../lib/graphVars";

  interface Props {
    variables: GraphVariableDef[];
    issues: GraphVariableIssue[];
    referenceCounts: Record<string, number>;
    onRename: (id: string, name: string) => Promise<void>;
    onUpdate: (
      id: string,
      patch: Partial<Pick<GraphVariableDef, "capacity" | "onFull">>,
    ) => Promise<void>;
    onCreate: (name: string, capacity: number, onFull: QueueOnFull) => Promise<void>;
    onDelete: (id: string) => Promise<void>;
    onClose: () => void;
  }

  let {
    variables,
    issues,
    referenceCounts,
    onRename,
    onUpdate,
    onCreate,
    onDelete,
    onClose,
  }: Props = $props();

  let newName = $state("");
  let newCapacity = $state(DEFAULT_QUEUE_CAPACITY);
  let newOnFull = $state<QueueOnFull>(DEFAULT_QUEUE_ON_FULL);
  let errorMessage = $state<string | null>(null);
  let busy = $state(false);
  let nameInput = $state<HTMLInputElement | null>(null);

  const createError = $derived.by(() => {
    const nameError = validateGraphVariableName(variables, newName);
    if (nameError) return newName.trim() ? nameError : null;
    return validateGraphVariableCapacity(Number(newCapacity));
  });

  onMount(() => {
    void tick().then(() => nameInput?.focus());
  });

  async function runAction(action: () => Promise<void>): Promise<void> {
    if (busy) return;
    busy = true;
    errorMessage = null;
    try {
      await action();
    } catch (error) {
      errorMessage = error instanceof Error ? error.message : String(error);
    } finally {
      busy = false;
    }
  }

  async function handleRename(variable: GraphVariableDef, value: string): Promise<void> {
    const trimmed = value.trim();
    if (trimmed === variable.name) return;
    const validation = validateGraphVariableName(variables, trimmed, variable.id);
    if (validation) {
      errorMessage = validation;
      return;
    }
    await runAction(() => onRename(variable.id, trimmed));
  }

  async function handleCapacity(variable: GraphVariableDef, value: string): Promise<void> {
    const capacity = Number(value);
    if (capacity === variable.capacity) return;
    const validation = validateGraphVariableCapacity(capacity);
    if (validation) {
      errorMessage = validation;
      return;
    }
    await runAction(() => onUpdate(variable.id, { capacity }));
  }

  async function handleOnFull(variable: GraphVariableDef, value: string): Promise<void> {
    const onFull: QueueOnFull = value === "wait" ? "wait" : "error";
    if (onFull === variable.onFull) return;
    await runAction(() => onUpdate(variable.id, { onFull }));
  }

  async function handleDelete(variable: GraphVariableDef): Promise<void> {
    const refs = referenceCounts[variable.name] ?? 0;
    if (refs > 0) {
      errorMessage = `Cannot delete '${variable.name}': still referenced by ${refs} var node${refs === 1 ? "" : "s"}. Reassign or remove those nodes first.`;
      return;
    }
    await runAction(() => onDelete(variable.id));
  }

  async function handleCreate(event: SubmitEvent): Promise<void> {
    event.preventDefault();
    if (createError || !newName.trim()) return;
    await runAction(async () => {
      await onCreate(newName.trim(), Number(newCapacity), newOnFull);
      newName = "";
      newCapacity = DEFAULT_QUEUE_CAPACITY;
      newOnFull = DEFAULT_QUEUE_ON_FULL;
    });
  }

  function varRefs(variable: GraphVariableDef): number {
    return referenceCounts[variable.name] ?? 0;
  }

  function handleKeydown(event: KeyboardEvent): void {
    if (event.key === "Escape" && !busy) {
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
    if (event.target === event.currentTarget && !busy) onClose();
  }}
>
  <div
    class="modal-card graph-vars-card"
    role="dialog"
    aria-modal="true"
    aria-labelledby="graph-vars-title"
  >
    <header class="modal-header">
      <div>
        <h2 id="graph-vars-title">Graph Variables</h2>
        <div class="modal-subtitle">Sidecar declarations for this graph (.vars)</div>
      </div>
      <button class="modal-close" onclick={onClose} disabled={busy} aria-label="Close">
        ×
      </button>
    </header>

    <div class="vars-dialog-body">
      {#if issues.length > 0}
        <div class="vars-issues" role="alert">
          {#each issues as issue, index (`${issue.code}:${index}`)}
            <div class="vars-issue">
              <code>{issue.code}</code>
              <span>{issue.message}</span>
            </div>
          {/each}
        </div>
      {/if}

      {#if variables.length === 0}
        <p class="vars-empty">
          No graph variables declared. Create a queue variable below; deleting the last
          variable removes the .vars file.
        </p>
      {:else}
        <div class="vars-table" role="table" aria-label="Graph variables">
          <div class="vars-row vars-head" role="row">
            <span>Name</span>
            <span>Type</span>
            <span>Capacity</span>
            <span>On full</span>
            <span>Refs</span>
            <span></span>
          </div>
          {#each variables as variable (variable.id)}
            <div class="vars-row" role="row">
              <input
                class="details-pin-input"
                value={variable.name}
                aria-label={`Variable name ${variable.name}`}
                spellcheck="false"
                autocomplete="off"
                disabled={busy}
                onchange={(event) => void handleRename(variable, (event.currentTarget as HTMLInputElement).value)}
              />
              <span class="vars-type">{variable.type}</span>
              <input
                class="details-pin-input vars-capacity"
                type="number"
                min="1"
                value={variable.capacity}
                aria-label={`Queue capacity ${variable.name}`}
                disabled={busy}
                onchange={(event) => void handleCapacity(variable, (event.currentTarget as HTMLInputElement).value)}
              />
              <select
                class="details-pin-input"
                value={variable.onFull}
                aria-label={`On full ${variable.name}`}
                disabled={busy}
                onchange={(event) => void handleOnFull(variable, (event.currentTarget as HTMLSelectElement).value)}
              >
                <option value="error">error</option>
                <option value="wait">wait</option>
              </select>
              <span class="vars-refs" title={varRefs(variable) > 0 ? "Referenced by var nodes" : "Unreferenced"}>{varRefs(variable)}</span>
              <button
                type="button"
                class="details-pin-remove"
                disabled={busy || varRefs(variable) > 0}
                title={varRefs(variable) > 0 ? "Cannot delete a referenced variable" : "Delete variable"}
                aria-label={`Delete variable ${variable.name}`}
                onclick={() => void handleDelete(variable)}
              >
                ×
              </button>
            </div>
          {/each}
        </div>
      {/if}

      <form class="vars-create-form" onsubmit={handleCreate}>
        <div class="vars-create-title">Add queue variable</div>
        <div class="vars-create-row">
          <input
            bind:this={nameInput}
            class="details-pin-input"
            placeholder="variable name"
            aria-label="New graph variable name"
            bind:value={newName}
            spellcheck="false"
            autocomplete="off"
            disabled={busy}
          />
          <input
            class="details-pin-input vars-capacity"
            type="number"
            min="1"
            aria-label="New queue capacity"
            bind:value={newCapacity}
            disabled={busy}
          />
          <select
            class="details-pin-input"
            aria-label="New queue on full"
            bind:value={newOnFull}
            disabled={busy}
          >
            <option value="error">on full: error</option>
            <option value="wait">on full: wait</option>
          </select>
          <button
            type="submit"
            class="primary-button"
            disabled={busy || !newName.trim() || createError !== null}
          >
            Add
          </button>
        </div>
        {#if newName.trim() && createError}
          <div class="vars-form-error">{createError}</div>
        {/if}
      </form>

      {#if errorMessage}
        <div class="vars-form-error" role="alert">{errorMessage}</div>
      {/if}
    </div>

    <footer class="modal-actions vars-footer">
      <button type="button" class="secondary-button" onclick={onClose} disabled={busy}>
        Done
      </button>
    </footer>
  </div>
</div>

<style>
  .graph-vars-card {
    width: min(760px, 94vw);
    max-height: 86vh;
    display: flex;
    flex-direction: column;
  }
  .vars-dialog-body {
    padding: 16px 20px;
    overflow-y: auto;
    display: flex;
    flex-direction: column;
    gap: 14px;
  }
  .vars-issues {
    border: 1px solid rgba(239, 68, 68, 0.45);
    background: rgba(239, 68, 68, 0.08);
    border-radius: 8px;
    padding: 10px 12px;
    display: flex;
    flex-direction: column;
    gap: 6px;
  }
  .vars-issue {
    display: flex;
    gap: 8px;
    font-size: 12px;
    color: #b91c1c;
  }
  .vars-issue code {
    font-weight: 600;
  }
  .vars-empty {
    margin: 0;
    font-size: 13px;
    color: #64748b;
  }
  .vars-table {
    display: flex;
    flex-direction: column;
    gap: 6px;
  }
  .vars-row {
    display: grid;
    grid-template-columns: minmax(130px, 1.4fr) 64px 84px 108px 44px 32px;
    gap: 8px;
    align-items: center;
  }
  .vars-head {
    font-size: 11px;
    text-transform: uppercase;
    letter-spacing: 0.04em;
    color: #64748b;
    padding: 0 2px;
  }
  .vars-type,
  .vars-refs {
    font-size: 12px;
    color: #475569;
    padding-left: 4px;
  }
  .vars-capacity {
    width: 100%;
  }
  .vars-create-form {
    border-top: 1px solid #e2e8f0;
    padding-top: 12px;
    display: flex;
    flex-direction: column;
    gap: 8px;
  }
  .vars-create-title {
    font-size: 12px;
    font-weight: 600;
    color: #334155;
  }
  .vars-create-row {
    display: grid;
    grid-template-columns: minmax(140px, 1.4fr) 84px 140px auto;
    gap: 8px;
    align-items: center;
  }
  .vars-form-error {
    font-size: 12px;
    color: #b91c1c;
  }
  .vars-footer {
    padding: 12px 20px;
    border-top: 1px solid #e2e8f0;
  }
</style>
