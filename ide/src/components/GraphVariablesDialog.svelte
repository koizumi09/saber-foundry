<script lang="ts">
  import Icon from "./Icon.svelte";
  import VariableTypePicker from "./VariableTypePicker.svelte";
  import { onMount, tick } from "svelte";
  import { formatPythonLiteral, parsePythonLiteral } from "../lib/variableInput";
  import {
    DEFAULT_QUEUE_CAPACITY,
    DEFAULT_QUEUE_ON_FULL,
    buildGraphVariable,
    inferPythonValueType,
    parseRustVariableType,
    validateGraphVariableCapacity,
    validateGraphVariableName,
    type GraphVariableDef,
    type GraphVariableIssue,
    type GraphVariablePatch,
    type NewGraphVariableInput,
    type QueueOnFull,
  } from "../lib/graphVars";

  interface Props {
    variables: GraphVariableDef[];
    issues: GraphVariableIssue[];
    referenceCounts: Record<string, number>;
    onRename: (id: string, name: string) => Promise<void>;
    onUpdate: (id: string, patch: GraphVariablePatch) => Promise<void>;
    onCreate: (input: NewGraphVariableInput) => Promise<void>;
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

  type NewCategory = "agnostic" | "python" | "rust";

  let newCategory = $state<NewCategory>("agnostic");
  let newName = $state("");
  let newType = $state("int");
  let newInitialValue = $state("0");
  let newCapacity = $state(DEFAULT_QUEUE_CAPACITY);
  let newOnFull = $state<QueueOnFull>(DEFAULT_QUEUE_ON_FULL);
  let errorMessage = $state<string | null>(null);
  let busy = $state(false);
  let nameInput = $state<HTMLInputElement | null>(null);

  const pythonGroups = $derived(variables.filter((variable) => variable.language === "python"));
  const rustGroups = $derived(variables.filter((variable) => variable.language === "rust"));
  const agnosticGroups = $derived(variables.filter((variable) => variable.language === null));

  const newIsQueue = $derived(newCategory === "agnostic" && newType.trim() === "queue");
  const parsedNewInitialValue = $derived.by((): { ok: true; value: unknown } | { ok: false; error: string } => {
    if (newIsQueue) return { ok: true, value: null };
    const text = newInitialValue.trim();
    if (!text) return { ok: true, value: undefined };
    if (newCategory === "python") {
      const parsed = parsePythonLiteral(text);
      return parsed.ok
        ? parsed
        : { ok: false, error: `Initial value must be a valid Python literal: ${parsed.error}` };
    }
    try {
      return { ok: true, value: JSON.parse(text) };
    } catch (error) {
      return {
        ok: false,
        error: `Initial value must be valid JSON: ${error instanceof Error ? error.message : String(error)}`,
      };
    }
  });

  const inferredPythonType = $derived.by(() => {
    if (newCategory !== "python") return "";
    if (!parsedNewInitialValue.ok) return "";
    return inferPythonValueType(parsedNewInitialValue.value ?? null);
  });

  const rustTypePreview = $derived.by(() => {
    if (newCategory !== "rust") return "";
    try {
      return parseRustVariableType(newType);
    } catch {
      return "";
    }
  });

  const createError = $derived.by(() => {
    const nameError = validateGraphVariableName(variables, newName);
    if (nameError) return newName.trim() ? nameError : null;
    if (!parsedNewInitialValue.ok) return parsedNewInitialValue.error;
    if (newIsQueue) {
      return validateGraphVariableCapacity(Number(newCapacity));
    }
    try {
      buildGraphVariable(
        {
          name: newName,
          scope: newCategory === "agnostic" ? "agnostic" : "language",
          language: newCategory === "agnostic" ? null : newCategory,
          type: newCategory === "python" ? undefined : newType,
          initialValue: parsedNewInitialValue.value,
          capacity: Number(newCapacity),
          onFull: newOnFull,
        },
        "preview",
      );
      return null;
    } catch (error) {
      return error instanceof Error ? error.message : String(error);
    }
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

  function handleCategoryChange(value: NewCategory): void {
    newCategory = value;
    if (value === "rust") {
      newType = "i32";
      newInitialValue = "0";
    } else if (value === "python") {
      newType = "";
      newInitialValue = "None";
    } else {
      newType = "int";
      newInitialValue = "0";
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

  async function handleInitialValue(variable: GraphVariableDef, value: string): Promise<void> {
    let parsed: unknown;
    if (variable.language === "python") {
      if (!value.trim()) {
        parsed = null;
      } else {
        const result = parsePythonLiteral(value);
        if (!result.ok) {
          errorMessage = `Initial value must be a valid Python literal: ${result.error}`;
          return;
        }
        parsed = result.value;
      }
    } else {
      try {
        parsed = value.trim() ? JSON.parse(value) : null;
      } catch (error) {
        errorMessage = `Initial value must be valid JSON: ${error instanceof Error ? error.message : String(error)}`;
        return;
      }
    }
    if (JSON.stringify(parsed) === JSON.stringify(variable.initialValue ?? null)) return;
    await runAction(() => onUpdate(variable.id, { initialValue: parsed }));
  }

  async function handleType(variable: GraphVariableDef, value: string): Promise<void> {
    const trimmed = value.trim();
    if (!trimmed) {
      errorMessage = "Variable type is required.";
      return;
    }
    if (variable.language === "rust") {
      if (trimmed === variable.declaredType) return;
      await runAction(() => onUpdate(variable.id, { declaredType: trimmed }));
    } else {
      if (trimmed === variable.type) return;
      await runAction(() => onUpdate(variable.id, { type: trimmed }));
    }
  }

  async function handleDelete(variable: GraphVariableDef): Promise<void> {
    const refs = referenceCounts[variable.name] ?? 0;
    if (refs > 0) {
      errorMessage = `Cannot delete '${variable.name}': still referenced by ${refs} variable node${refs === 1 ? "" : "s"}. Reassign or remove those nodes first.`;
      return;
    }
    await runAction(() => onDelete(variable.id));
  }

  async function handleCreate(event: SubmitEvent): Promise<void> {
    event.preventDefault();
    if (createError || !newName.trim()) return;
    await runAction(async () => {
      await onCreate({
        name: newName.trim(),
        scope: newCategory === "agnostic" ? "agnostic" : "language",
        language: newCategory === "agnostic" ? null : newCategory,
        type: newCategory === "python" ? undefined : newType,
        initialValue: parsedNewInitialValue.ok ? parsedNewInitialValue.value : undefined,
        capacity: Number(newCapacity),
        onFull: newOnFull,
      });
      newName = "";
      if (newCategory === "agnostic") {
        newType = "int";
        newInitialValue = "0";
      } else if (newCategory === "rust") {
        newType = "i32";
        newInitialValue = "0";
      } else {
        newInitialValue = "None";
      }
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
        <div class="modal-subtitle">
          Shared mutable state for this graph activation (.vars)
        </div>
      </div>
      <button class="modal-close" onclick={onClose} disabled={busy} aria-label="Close">
        <Icon name="close" size={20} />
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
          No graph variables declared. Create a language-specific or language-agnostic
          variable below; deleting the last variable removes the .vars file.
        </p>
      {:else}
        {#each [
          { title: "Language specific — Python", items: pythonGroups },
          { title: "Language specific — Rust", items: rustGroups },
          { title: "Language agnostic", items: agnosticGroups },
        ] as group (group.title)}
          {#if group.items.length > 0}
            <div class="vars-group">
              <div class="vars-group-title">{group.title}</div>
              <div class="vars-table" role="table" aria-label={group.title}>
                <div class="vars-row vars-head" role="row">
                  <span>Name</span>
                  <span>Type</span>
                  <span>Initial value / queue</span>
                  <span>Refs</span>
                  <span></span>
                </div>
                {#each group.items as variable (variable.id)}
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
                    {#if variable.kind === "queue"}
                      <span class="vars-type">queue</span>
                      <div class="vars-queue-settings">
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
                      </div>
                    {:else if variable.language === "python"}
                      <span class="vars-type" title="Inferred from the initial value">
                        {variable.type} (inferred)
                      </span>
                      <input
                        class="details-pin-input"
                        value={formatPythonLiteral(variable.initialValue ?? null)}
                        aria-label={`Initial value ${variable.name}`}
                        spellcheck="false"
                        autocomplete="off"
                        disabled={busy}
                        onchange={(event) => void handleInitialValue(variable, (event.currentTarget as HTMLInputElement).value)}
                      />
                    {:else if variable.language === "rust"}
                      <VariableTypePicker
                        mode="rust"
                        value={variable.declaredType ?? variable.type}
                        ariaLabel={`Rust type ${variable.name}`}
                        disabled={busy}
                        onChange={(value) => void handleType(variable, value)}
                      />
                      <input
                        class="details-pin-input"
                        value={JSON.stringify(variable.initialValue ?? null)}
                        aria-label={`Initial value ${variable.name}`}
                        spellcheck="false"
                        autocomplete="off"
                        disabled={busy}
                        onchange={(event) => void handleInitialValue(variable, (event.currentTarget as HTMLInputElement).value)}
                      />
                    {:else}
                      <VariableTypePicker
                        mode="canonical"
                        value={variable.type}
                        ariaLabel={`Variable type ${variable.name}`}
                        disabled={busy}
                        onChange={(value) => void handleType(variable, value)}
                      />
                      <input
                        class="details-pin-input"
                        value={JSON.stringify(variable.initialValue ?? null)}
                        aria-label={`Initial value ${variable.name}`}
                        spellcheck="false"
                        autocomplete="off"
                        disabled={busy}
                        onchange={(event) => void handleInitialValue(variable, (event.currentTarget as HTMLInputElement).value)}
                      />
                    {/if}
                    <span class="vars-refs" title={varRefs(variable) > 0 ? "Referenced by variable nodes" : "Unreferenced"}>{varRefs(variable)}</span>
                    <button
                      type="button"
                      class="details-pin-remove"
                      disabled={busy || varRefs(variable) > 0}
                      title={varRefs(variable) > 0 ? "Cannot delete a referenced variable" : "Delete variable"}
                      aria-label={`Delete variable ${variable.name}`}
                      onclick={() => void handleDelete(variable)}
                    >
                      <Icon name="delete" size={14} />
                    </button>
                  </div>
                {/each}
              </div>
            </div>
          {/if}
        {/each}
      {/if}

      <form class="vars-create-form" onsubmit={handleCreate}>
        <div class="vars-create-title">Add graph variable</div>
        <div class="vars-create-row">
          <select
            class="details-pin-input"
            aria-label="New variable category"
            bind:value={newCategory}
            onchange={(event) => handleCategoryChange((event.currentTarget as HTMLSelectElement).value as NewCategory)}
            disabled={busy}
          >
            <option value="agnostic">Language agnostic</option>
            <option value="python">Language specific — Python</option>
            <option value="rust">Language specific — Rust</option>
          </select>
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
        </div>
        <div class="vars-create-row">
          {#if newCategory !== "python"}
            <VariableTypePicker
              mode={newCategory === "rust" ? "rust" : "canonical"}
              value={newType}
              ariaLabel="New variable type"
              disabled={busy}
              onChange={(value) => {
                newType = value;
              }}
            />
          {:else}
            <span class="vars-type" aria-label="Inferred Python type">
              type: {inferredPythonType || "—"} (inferred from value)
            </span>
          {/if}
          {#if newIsQueue}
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
          {:else}
            <input
              class="details-pin-input"
              placeholder={newCategory === "python"
                ? "initial value (Python literal, e.g. 0, 'hi', [1, 2], None)"
                : 'initial value (JSON, e.g. 0, "hi", [1,2])'}
              aria-label="New variable initial value"
              bind:value={newInitialValue}
              spellcheck="false"
              autocomplete="off"
              disabled={busy}
            />
          {/if}
          <button
            type="submit"
            class="primary-button"
            disabled={busy || !newName.trim() || createError !== null}
          >
            Add
          </button>
        </div>
        {#if newCategory === "rust" && rustTypePreview}
          <div class="vars-type-preview">canonical type: {rustTypePreview}</div>
        {/if}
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
    width: min(860px, 94vw);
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
    border: 1px solid color-mix(in srgb, var(--danger) 45%, transparent);
    background: color-mix(in srgb, var(--danger) 8%, transparent);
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
    color: var(--danger-text);
  }
  .vars-issue code {
    font-weight: 600;
  }
  .vars-empty {
    margin: 0;
    font-size: 13px;
    color: var(--text-subtle);
  }
  .vars-group {
    display: flex;
    flex-direction: column;
    gap: 6px;
  }
  .vars-group-title {
    font-size: 11px;
    font-weight: 700;
    letter-spacing: 0.05em;
    text-transform: uppercase;
    color: var(--text-subtle);
  }
  .vars-table {
    display: flex;
    flex-direction: column;
    gap: 6px;
  }
  .vars-row {
    display: grid;
    grid-template-columns: minmax(110px, 1.2fr) minmax(90px, 1fr) minmax(150px, 1.6fr) 40px 32px;
    gap: 8px;
    align-items: center;
  }
  .vars-head {
    font-size: 11px;
    text-transform: uppercase;
    letter-spacing: 0.04em;
    color: var(--text-subtle);
    padding: 0 2px;
  }
  .vars-queue-settings {
    display: grid;
    grid-template-columns: 78px minmax(0, 1fr);
    gap: 6px;
  }
  .vars-type,
  .vars-refs {
    font-size: 12px;
    color: var(--text-secondary);
  }
  .vars-type-preview {
    font-size: 11px;
    color: var(--text-secondary);
  }
  .vars-create-form {
    border-top: 1px solid var(--border-panel);
    padding-top: 12px;
    display: flex;
    flex-direction: column;
    gap: 8px;
  }
  .vars-create-title {
    font-size: 11px;
    font-weight: 700;
    letter-spacing: 0.05em;
    text-transform: uppercase;
    color: var(--text-subtle);
  }
  .vars-create-row {
    display: flex;
    gap: 8px;
    align-items: center;
  }
  .vars-create-row > input,
  .vars-create-row > select,
  .vars-create-row > :global(.variable-type-picker) {
    flex: 1;
    min-width: 0;
  }

  .vars-row > :global(.variable-type-picker) {
    width: 100%;
  }
  .vars-form-error {
    color: var(--danger-text-2);
    font-size: 12px;
  }
  .vars-footer {
    padding: 12px 20px;
  }
</style>
