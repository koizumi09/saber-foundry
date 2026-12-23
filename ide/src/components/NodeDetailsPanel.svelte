<script lang="ts">
  import type { CanvasDiagnostic, CanvasNode, CanvasPin } from "../lib/canvas/types";

  interface Props {
    canvas: CanvasNode | null;
    diagnostics: CanvasDiagnostic[];
    docstring: string | null;
    docstringLoading: boolean;
    onClose: () => void;
    onAddStartInput: () => void;
    onUpdateStartInput: (pinId: string, field: "name" | "type", value: string) => void;
    onRemoveStartInput: (pinId: string) => void;
    onAddReturnOutput: () => void;
    onUpdateReturnOutput: (pinId: string, field: "name" | "type", value: string) => void;
    onRemoveReturnOutput: (pinId: string) => void;
  }

  let {
    canvas,
    diagnostics,
    docstring,
    docstringLoading,
    onClose,
    onAddStartInput,
    onUpdateStartInput,
    onRemoveStartInput,
    onAddReturnOutput,
    onUpdateReturnOutput,
    onRemoveReturnOutput,
  }: Props = $props();

  const BUILTIN_DESCRIPTIONS: Record<string, string> = {
    start: "Graph entry point. Data output pins on start declare graph inputs (used as graph-node inputs or CLI arguments).",
    branch: "Routes execution using a boolean condition. Exec output 0 is the true path; 1 is the false path.",
    return: "Returns the inner graph's values. Only valid inside a graph that is used as a graph node.",
    literal: "Pure source node. Emits a Python literal from its inline text value, falling back to a raw string.",
  };

  const definition = $derived(canvas?.definition ?? null);
  const isStart = $derived(canvas?.title === "start");
  const isReturn = $derived(canvas?.title === "return");
  const builtinDescription = $derived(
    canvas && definition?.kind === "builtin" ? BUILTIN_DESCRIPTIONS[canvas.title] ?? "" : "",
  );

  function sortedPins(pins: CanvasPin[], kind: CanvasPin["kind"], side: CanvasPin["side"]): CanvasPin[] {
    return pins
      .filter((pin) => pin.kind === kind && pin.side === side)
      .sort((a, b) => a.ordinal - b.ordinal);
  }

  const execInputs = $derived(canvas ? sortedPins(canvas.pins, "exec", "input") : []);
  const execOutputs = $derived(canvas ? sortedPins(canvas.pins, "exec", "output") : []);
  const dataInputs = $derived(canvas ? sortedPins(canvas.pins, "data", "input") : []);
  const dataOutputs = $derived(canvas ? sortedPins(canvas.pins, "data", "output") : []);

  function pinName(pin: CanvasPin): string {
    return pin.label?.trim() || `pin_${pin.ordinal}`;
  }
</script>

<aside class="node-details-panel" aria-label="Node details">
  <header class="details-panel-header">
    <div class="details-panel-heading">
      <span class="details-panel-kicker">Node Details</span>
      {#if canvas}
        <h2 class="details-panel-title">{canvas.title || canvas.id}</h2>
      {/if}
    </div>
    <button class="details-panel-close" onclick={onClose} aria-label="Hide node details">
      ×
    </button>
  </header>

  {#if !canvas}
    <div class="details-panel-empty">
      Select a node on the canvas to inspect its docstring, interface, and diagnostics.
    </div>
  {:else}
    <div class="details-panel-content">
      <div class="details-kind-row">
        <span class={`kind-pill kind-${canvas.kind}`}>{canvas.kind}</span>
        {#if definition?.kind === "graph"}
          <span class="details-meta-pill">
            {definition.exec.in === 0 ? "pure" : "control"}
          </span>
        {/if}
        {#if definition?.language}
          <span class="details-meta-pill">
            {definition.language}{definition.languageVersion ? ` ${definition.languageVersion}` : ""}
          </span>
        {/if}
      </div>

      {#if definition?.script}
        <div class="details-source mono" title={definition.script}>{definition.script}</div>
      {/if}
      {#if definition?.graph}
        <div class="details-source mono" title={definition.graph}>{definition.graph}</div>
      {/if}

      <section class="details-section">
        <h3>Description</h3>
        {#if definition?.kind === "builtin"}
          <p class="details-text">{builtinDescription || "Built-in node."}</p>
        {:else if definition?.kind === "script" && definition.language === "python"}
          {#if docstringLoading}
            <p class="details-muted">Loading docstring…</p>
          {:else if docstring}
            <pre class="details-docstring">{docstring}</pre>
          {:else}
            <p class="details-muted">No docstring.</p>
          {/if}
        {:else if definition?.kind === "graph"}
          <p class="details-text">
            Graph node backed by <span class="mono">{definition.graph}</span>. Converted graphs
            will use their start and return pins as the node interface.
          </p>
        {:else}
          <p class="details-muted">No description available.</p>
        {/if}
      </section>

      <section class="details-section">
        <h3>Interface</h3>
        <div class="details-exec-summary">
          <span>Exec inputs: {execInputs.length}</span>
          <span>Exec outputs: {execOutputs.length}</span>
        </div>

        {#if isStart}
          <div class="details-subheader">
            <span>Graph inputs</span>
            <button class="details-add-button" onclick={onAddStartInput}>+ Add input</button>
          </div>
          {#if dataOutputs.length === 0}
            <p class="details-muted">
              No graph inputs declared. Add a pin to create an input.
            </p>
          {:else}
            <div class="details-pin-editor">
              {#each dataOutputs as pin (pin.id)}
                <div class="details-pin-edit-row">
                  <input
                    class="details-pin-input"
                    value={pin.label ?? ""}
                    placeholder="name"
                    spellcheck="false"
                    autocomplete="off"
                    aria-label={`Graph input ${pin.ordinal + 1} name`}
                    oninput={(event) =>
                      onUpdateStartInput(
                        pin.id,
                        "name",
                        (event.currentTarget as HTMLInputElement).value,
                      )}
                  />
                  <input
                    class="details-pin-input type"
                    value={pin.type ?? ""}
                    placeholder="type"
                    spellcheck="false"
                    autocomplete="off"
                    aria-label={`Graph input ${pin.ordinal + 1} type`}
                    oninput={(event) =>
                      onUpdateStartInput(
                        pin.id,
                        "type",
                        (event.currentTarget as HTMLInputElement).value,
                      )}
                  />
                  <button
                    class="details-pin-remove"
                    onclick={() => onRemoveStartInput(pin.id)}
                    aria-label={`Remove graph input ${pin.label ?? pin.id}`}
                  >
                    ×
                  </button>
                </div>
              {/each}
            </div>
          {/if}
        {:else if isReturn}
          <div class="details-subheader">
            <span>Graph outputs</span>
            <button class="details-add-button" onclick={onAddReturnOutput}>+ Add output</button>
          </div>
          {#if dataInputs.length === 0}
            <p class="details-muted">
              No graph outputs declared. Add a pin to return a value.
            </p>
          {:else}
            <div class="details-pin-editor">
              {#each dataInputs as pin (pin.id)}
                <div class="details-pin-edit-row">
                  <input
                    class="details-pin-input"
                    value={pin.label ?? ""}
                    placeholder="name"
                    spellcheck="false"
                    autocomplete="off"
                    aria-label={`Graph output ${pin.ordinal + 1} name`}
                    oninput={(event) =>
                      onUpdateReturnOutput(
                        pin.id,
                        "name",
                        (event.currentTarget as HTMLInputElement).value,
                      )}
                  />
                  <input
                    class="details-pin-input type"
                    value={pin.type ?? ""}
                    placeholder="type"
                    spellcheck="false"
                    autocomplete="off"
                    aria-label={`Graph output ${pin.ordinal + 1} type`}
                    oninput={(event) =>
                      onUpdateReturnOutput(
                        pin.id,
                        "type",
                        (event.currentTarget as HTMLInputElement).value,
                      )}
                  />
                  <button
                    class="details-pin-remove"
                    onclick={() => onRemoveReturnOutput(pin.id)}
                    aria-label={`Remove graph output ${pin.label ?? pin.id}`}
                  >
                    ×
                  </button>
                </div>
              {/each}
            </div>
          {/if}
        {:else}
          <div class="details-subheader"><span>Inputs</span></div>
          {#if dataInputs.length === 0}
            <p class="details-muted">No data inputs.</p>
          {:else}
            <div class="details-pin-list">
              {#each dataInputs as pin (pin.id)}
                <div class="details-pin-row">
                  <span class="details-pin-name">{pinName(pin)}</span>
                  <span class="details-pin-type mono">{pin.type ?? "?"}</span>
                  {#if pin.isError}<span class="details-error-badge">error</span>{/if}
                </div>
              {/each}
            </div>
          {/if}

          <div class="details-subheader"><span>Outputs</span></div>
          {#if dataOutputs.length === 0}
            <p class="details-muted">No data outputs.</p>
          {:else}
            <div class="details-pin-list">
              {#each dataOutputs as pin (pin.id)}
                <div class="details-pin-row">
                  <span class="details-pin-name">{pinName(pin)}</span>
                  <span class="details-pin-type mono">{pin.type ?? "?"}</span>
                  {#if pin.isError}<span class="details-error-badge">error</span>{/if}
                </div>
              {/each}
            </div>
          {/if}
        {/if}
      </section>

      {#if diagnostics.length > 0}
        <section class="details-section">
          <h3>Diagnostics</h3>
          <div class="details-issues">
            {#each diagnostics as diagnostic, index (`${diagnostic.severity}:${diagnostic.code}:${diagnostic.elementId ?? ""}:${index}`)}
              <div class={`details-issue-row severity-${diagnostic.severity}`}>
                <span class="details-issue-severity">{diagnostic.severity}</span>
                <code>{diagnostic.code}</code>
                <span>{diagnostic.message}</span>
              </div>
            {/each}
          </div>
        </section>
      {/if}
    </div>
  {/if}
</aside>
