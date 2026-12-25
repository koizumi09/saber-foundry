<script lang="ts">
  import Icon from "./Icon.svelte";
  import type { CanvasDiagnostic, CanvasNode, CanvasPin } from "../lib/canvas/types";
  import { dynamicExecSideForBuiltin, MIN_VARIABLE_EXEC_PINS } from "../lib/canvas/layout";
  import type { GraphVariableDef } from "../lib/graphVars";
  import type { GraphSignalDef } from "../lib/graphSignals";
  import {
    defaultValueForType,
    formatTestValue,
    parseTestValueWithError,
  } from "../lib/testValues";
  import type {
    NodeTestSuite,
    TestCase,
    TestSuiteReport,
  } from "../lib/types";

  interface DraftCase {
    id: string;
    name: string;
    mode: "outputs" | "raises" | "error";
    inputTexts: Record<string, string>;
    outputTexts: Record<string, string>;
    raisesType: string;
    raisesMessage: string;
    errorMessage: string;
  }

  interface Props {
    canvas: CanvasNode | null;
    diagnostics: CanvasDiagnostic[];
    onFocusDiagnostic: (diagnostic: CanvasDiagnostic) => void;
    docstring: string | null;
    docstringLoading: boolean;
    testSuite: NodeTestSuite | null;
    testReport: TestSuiteReport | null;
    testRunning: boolean;
    onRunTests: () => void;
    onSaveTests: (cases: TestCase[]) => Promise<void>;
    onClose: () => void;
    onAddStartInput: () => void;
    onUpdateStartInput: (pinId: string, field: "name" | "type", value: string) => void;
    onRemoveStartInput: (pinId: string) => void;
    onAddReturnOutput: () => void;
    onUpdateReturnOutput: (pinId: string, field: "name" | "type", value: string) => void;
    onRemoveReturnOutput: (pinId: string) => void;
    onAddExecPin: (side: "input" | "output") => void;
    onRemoveExecPin: (pinId: string) => void;
    onUpdateEventName: (value: string) => void;
    onUpdateEventMode: (mode: "sequence" | "parallel") => void;
    graphVariables: GraphVariableDef[];
    graphSignals: GraphSignalDef[];
    onUpdateVariableName: (value: string) => void;
    onOpenVariables: () => void;
    onEditGraphInPlace: () => void;
    onUpdateSignalId: (value: string) => void;
    onUpdateExposeReference: (value: boolean) => void;
    onUpdateCallableFrozen: (value: boolean) => void;
    onAddDataOutputPin: () => void;
    onRemoveDataOutputPin: (pinId: string) => void;
    onUpdateDataOutputPinLabel: (pinId: string, label: string) => void;
  }

  let {
    canvas,
    diagnostics,
    onFocusDiagnostic,
    docstring,
    docstringLoading,
    testSuite,
    testReport,
    testRunning,
    onRunTests,
    onSaveTests,
    onClose,
    onAddStartInput,
    onUpdateStartInput,
    onRemoveStartInput,
    onAddReturnOutput,
    onUpdateReturnOutput,
    onRemoveReturnOutput,
    onAddExecPin,
    onRemoveExecPin,
    onUpdateEventName,
    onUpdateEventMode,
    graphVariables,
    graphSignals,
    onUpdateVariableName,
    onOpenVariables,
    onEditGraphInPlace,
    onUpdateSignalId,
    onUpdateExposeReference,
    onUpdateCallableFrozen,
    onAddDataOutputPin,
    onRemoveDataOutputPin,
    onUpdateDataOutputPinLabel,
  }: Props = $props();

  const BUILTIN_DESCRIPTIONS: Record<string, string> = {
    start: "Graph entry point. Data output pins on start declare graph inputs (used as graph-node inputs or CLI arguments).",
    branch: "Routes execution using a boolean condition. Exec output 0 is the true path; 1 is the false path.",
    return: "Returns graph outputs. Return input pins label the output values and are exposed as graph-node outputs or CLI outputs.",
    literal: "Pure source node. Emits a Python literal from its inline text value, falling back to a raw string.",
    fork: "Parallel splitter. Launches all exec output branches concurrently; add or remove exec outputs in the panel and merge with a matching join.",
    join: "Parallel barrier. Waits for one token from every exec input branch, then emits one token to continue on the parent path.",
    sequence: "Sequential splitter. Runs each exec output branch in order to completion before starting the next. Add or remove exec outputs in the panel.",
    emit: "Event portal emitter. Broadcasts control and its payload to every listener configured for the same event, using sequential or parallel listener dispatch, then continues.",
    listen: "Event portal listener. Starts an independent activation each time a matching emit event fires, exposing the forwarded payload.",
    var: "Graph variable reference. Returns the live queue handle or current value of a variable declared in the graph's .vars sidecar.",
    var_set: "Sets a language-agnostic or language-specific value variable and outputs the updated value. Queue variables are mutated with queue nodes instead.",
    queue_add: "Adds a callable job to a queue and returns its job handle. Full/closed queues route to the error exec output with the reason on the error data output; onFull=wait suspends until space.",
    queue_pop: "Pops the first queued callable job. Empty queues route to the error exec output with the reason on the error data output.",
    queue_close: "Closes a queue. Existing jobs drain before activation exits; new adds go to error.",
    queue_wait: "Suspends the activation until the queue has work or is closed, then emits atomic state, length, and revision outputs.",
    activation: "Queue activation gate: run when non-empty, wait when empty, exit when closed and drained. Emits atomic state, length, and revision outputs.",
    callable_runner: "Runs one popped callable job and resolves its completion job handle.",
    await: "Waits for one job to finish. Success exposes the structured result; failure routes to the error exec output.",
    break_tuple: "Pure node that unpacks a structured result into ordered output pins.",
  };

  const definition = $derived(canvas?.definition ?? null);
  const isStart = $derived(canvas?.title === "start");
  const isReturn = $derived(canvas?.title === "return");
  const dynamicExecSide = $derived(canvas ? dynamicExecSideForBuiltin(canvas.title) : null);
  const isEventNode = $derived(canvas?.title === "emit" || canvas?.title === "listen");
  const isVarNode = $derived(canvas?.title === "var");
  const isVarSetNode = $derived(canvas?.title === "var_set");
  const isVariableNode = $derived(isVarNode || isVarSetNode);
  const isBreakTuple = $derived(canvas?.title === "break_tuple");
  const isCallableNode = $derived(
    !!definition && definition.kind !== "builtin" && !!canvas,
  );
  const dynamicExecPins = $derived(
    canvas && dynamicExecSide
      ? sortedPins(canvas.pins, "exec", dynamicExecSide)
      : [],
  );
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

  let draftKey = "";
  let draftCases = $state<DraftCase[]>([]);
  let testsDirty = $state(false);
  let testsError = $state<string | null>(null);
  let savingTests = $state(false);
  let draftCounter = 0;

  function nextDraftId(): string {
    draftCounter += 1;
    return `draft-${draftCounter}`;
  }

  function orderedKeys(base: string[], extra: string[]): string[] {
    return [...base, ...extra.filter((key) => !base.includes(key))];
  }

  function toDraft(testCase: TestCase, index: number, def: NonNullable<typeof definition>): DraftCase {
    const inputKeys = orderedKeys(def.inputs.map((pin) => pin.name), Object.keys(testCase.inputs));
    const inputTexts: Record<string, string> = {};
    for (const key of inputKeys) {
      inputTexts[key] = key in testCase.inputs ? formatTestValue(testCase.inputs[key]) : "";
    }
    const outputKeys = orderedKeys(def.outputs.map((pin) => pin.name), Object.keys(testCase.outputs ?? {}));
    const outputTexts: Record<string, string> = {};
    for (const key of outputKeys) {
      outputTexts[key] = key in (testCase.outputs ?? {})
        ? formatTestValue(testCase.outputs![key])
        : defaultValueForType(def.outputs.find((pin) => pin.name === key)?.type);
    }
    return {
      id: nextDraftId(),
      name: testCase.name || `Case ${index + 1}`,
      mode: testCase.error ? "error" : testCase.raises ? "raises" : "outputs",
      inputTexts,
      outputTexts,
      raisesType: testCase.raises?.type ?? "ValueError",
      raisesMessage: testCase.raises?.messageContains ?? "",
      errorMessage: testCase.error?.messageContains ?? "",
    };
  }

  function makeDraft(def: NonNullable<typeof definition>, index: number): DraftCase {
    const inputTexts: Record<string, string> = {};
    for (const pin of def.inputs) inputTexts[pin.name] = defaultValueForType(pin.type);
    const outputTexts: Record<string, string> = {};
    for (const pin of def.outputs) outputTexts[pin.name] = defaultValueForType(pin.type);
    return {
      id: nextDraftId(),
      name: `Case ${index + 1}`,
      mode: "outputs",
      inputTexts,
      outputTexts,
      raisesType: "ValueError",
      raisesMessage: "",
      errorMessage: "",
    };
  }

  $effect(() => {
    const key = definition
      ? `${definition.catalogPath ?? "builtin"}::${definition.name}`
      : "";
    const suite = testSuite;
    if (key === draftKey) return;
    draftKey = key;
    const def = definition;
    draftCases =
      suite && def && def.kind !== "builtin"
        ? suite.cases.map((testCase, index) => toDraft(testCase, index, def))
        : [];
    testsDirty = false;
    testsError = null;
  });

  const testInputKeys = $derived.by(() => {
    if (!definition) return [];
    const extras = draftCases.flatMap((draft) => Object.keys(draft.inputTexts));
    return orderedKeys(definition.inputs.map((pin) => pin.name), extras);
  });

  const testOutputKeys = $derived.by(() => {
    if (!definition) return [];
    const extras = draftCases.flatMap((draft) => Object.keys(draft.outputTexts));
    return orderedKeys(definition.outputs.map((pin) => pin.name), extras);
  });

  function updateDraft(index: number, updater: (draft: DraftCase) => DraftCase): void {
    draftCases = draftCases.map((draft, draftIndex) =>
      draftIndex === index ? updater(draft) : draft,
    );
    testsDirty = true;
    testsError = null;
  }

  function updateInputText(index: number, pin: string, value: string): void {
    updateDraft(index, (draft) => ({
      ...draft,
      inputTexts: { ...draft.inputTexts, [pin]: value },
    }));
  }

  function updateOutputText(index: number, pin: string, value: string): void {
    updateDraft(index, (draft) => ({
      ...draft,
      outputTexts: { ...draft.outputTexts, [pin]: value },
    }));
  }

  function addDraftCase(): void {
    if (!definition || definition.kind === "builtin") return;
    draftCases = [...draftCases, makeDraft(definition, draftCases.length)];
    testsDirty = true;
    testsError = null;
  }

  function removeDraftCase(index: number): void {
    draftCases = draftCases.filter((_, draftIndex) => draftIndex !== index);
    testsDirty = true;
    testsError = null;
  }

  function parseDraftMap(
    texts: Record<string, string>,
    keys: string[],
    context: string,
  ): Record<string, unknown> {
    const values: Record<string, unknown> = {};
    for (const key of keys) {
      const parsed = parseTestValueWithError(texts[key] ?? "");
      if (!parsed.ok) throw new Error(`${context} '${key}': ${parsed.error}`);
      values[key] = parsed.value;
    }
    return values;
  }

  function draftToCase(draft: DraftCase): TestCase {
    if (!definition) throw new Error("No node definition selected.");
    const name = draft.name.trim();
    if (!name) throw new Error("Every test case needs a name.");
    const inputs = parseDraftMap(
      draft.inputTexts,
      testInputKeys,
      `Test '${name}' input`,
    );
    if (draft.mode === "outputs") {
      const outputs = parseDraftMap(
        draft.outputTexts,
        testOutputKeys,
        `Test '${name}' output`,
      );
      return { name, inputs, outputs };
    }
    if (draft.mode === "raises") {
      const type = draft.raisesType.trim();
      const messageContains = draft.raisesMessage.trim();
      if (!type && !messageContains) {
        throw new Error(`Test '${name}' needs an exception type or message substring.`);
      }
      return {
        name,
        inputs,
        raises: {
          ...(type ? { type } : {}),
          ...(messageContains ? { messageContains } : {}),
        },
      };
    }
    if (!definition.error) {
      throw new Error(`Test '${name}' uses error mode, but '${definition.name}' has no error pin.`);
    }
    const messageContains = draft.errorMessage.trim();
    return {
      name,
      inputs,
      error: { ...(messageContains ? { messageContains } : {}) },
    };
  }

  async function handleSaveTests(): Promise<boolean> {
    if (!definition || definition.kind === "builtin") return false;
    let cases: TestCase[];
    try {
      cases = draftCases.map((draft) => draftToCase(draft));
      const names = new Set<string>();
      for (const testCase of cases) {
        if (names.has(testCase.name)) {
          throw new Error(`Duplicate test case name '${testCase.name}'.`);
        }
        names.add(testCase.name);
      }
    } catch (error) {
      testsError = error instanceof Error ? error.message : String(error);
      return false;
    }
    savingTests = true;
    testsError = null;
    try {
      await onSaveTests(cases);
      testsDirty = false;
      return true;
    } catch (error) {
      testsError = error instanceof Error ? error.message : String(error);
      return false;
    } finally {
      savingTests = false;
    }
  }

  async function handleRunTests(): Promise<void> {
    if (testRunning || savingTests) return;
    if (testsDirty) {
      const saved = await handleSaveTests();
      if (!saved) return;
    }
    onRunTests();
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
      <Icon name="close" size={18} />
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
        {#if definition?.fragmentPath}
          <span class="details-meta-pill" title={definition.fragmentPath}>pending merge</span>
        {/if}
      </div>

      {#if definition?.fragmentPath}
        <div class="details-source mono" title={definition.fragmentPath}>
          fragment: {definition.fragmentPath}
        </div>
      {/if}
      {#if definition?.script}
        <div class="details-source mono" title={definition.script}>{definition.script}</div>
      {/if}
      {#if definition?.graph}
        <div class="details-source mono" title={definition.graph}>{definition.graph}</div>
      {/if}
      {#if definition?.kind === "graph" && definition.graph}
        <button
          type="button"
          class="secondary-button details-edit-graph-button"
          onclick={onEditGraphInPlace}
        >
          <Icon name="open_in_full" size={14} />
          Edit graph in place
        </button>
      {/if}

      <section class="details-section">
        <h3>Description</h3>
        {#if definition?.kind === "builtin"}
          <p class="details-text">{builtinDescription || "Built-in node."}</p>
        {:else if definition?.kind === "script" && (definition.language === "python" || definition.language === "rust")}
          {#if docstringLoading}
            <p class="details-muted">Loading docstring…</p>
          {:else if docstring}
            <pre class="details-docstring">{docstring}</pre>
          {:else}
            <p class="details-muted">No docstring or doc comment.</p>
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

        {#if isEventNode && canvas}
          <div class="details-event-config">
            {#if graphSignals.length > 0}
              <label class="details-field">
                <span>Signal</span>
                <select
                  class="details-pin-input"
                  value={canvas.signalId ?? ""}
                  aria-label="Signal"
                  onchange={(event) =>
                    onUpdateSignalId((event.currentTarget as HTMLSelectElement).value)}
                >
                  <option value="">— legacy event name —</option>
                  {#each graphSignals as signal (signal.id)}
                    <option value={signal.id}>
                      {signal.name} ({signal.outputs.length} output{signal.outputs.length === 1 ? "" : "s"})
                    </option>
                  {/each}
                </select>
              </label>
            {/if}
            {#if !canvas.signalId}
              <label class="details-field">
                <span>Legacy event name</span>
                <input
                  class="details-pin-input"
                  value={canvas.eventName ?? ""}
                  placeholder="event_name"
                  spellcheck="false"
                  autocomplete="off"
                  aria-label="Event name"
                  oninput={(event) =>
                    onUpdateEventName((event.currentTarget as HTMLInputElement).value)}
                />
              </label>
            {/if}
            {#if canvas.title === "emit"}
              <label class="details-field">
                <span>Listener dispatch</span>
                <select
                  class="details-pin-input"
                  value={canvas.eventMode ?? "sequence"}
                  aria-label="Event listener dispatch mode"
                  onchange={(event) =>
                    onUpdateEventMode(
                      (event.currentTarget as HTMLSelectElement).value as
                        | "sequence"
                        | "parallel",
                    )}
                >
                  <option value="sequence">Sequential</option>
                  <option value="parallel">Parallel</option>
                </select>
              </label>
            {/if}
          </div>
        {/if}

        {#if isVariableNode && canvas}
          <div class="details-event-config">
            <label class="details-field">
              <span>Graph variable</span>
              <select
                class="details-pin-input"
                value={canvas.variableName ?? ""}
                aria-label="Graph variable"
                onchange={(event) =>
                  onUpdateVariableName((event.currentTarget as HTMLSelectElement).value)}
              >
                <option value="">— select variable —</option>
                {#each graphVariables as variable (variable.id)}
                  <option value={variable.name}>
                    {#if variable.kind === "queue"}
                      {variable.name} (queue, cap {variable.capacity}, on full: {variable.onFull})
                    {:else if variable.language === "python"}
                      {variable.name} (python, {variable.type})
                    {:else if variable.language === "rust"}
                      {variable.name} (rust, {variable.declaredType ?? variable.type} → {variable.type})
                    {:else}
                      {variable.name} ({variable.type})
                    {/if}
                  </option>
                {/each}
              </select>
            </label>
            {#if isVarSetNode}
              <p class="details-muted">
                Sets the selected value variable when this exec node runs.
              </p>
            {/if}
            {#if graphVariables.length === 0}
              <p class="details-muted">The graph has no variables yet.</p>
            {/if}
            <button
              type="button"
              class="secondary-button"
              onclick={onOpenVariables}
            >
              <Icon name="tune" size={14} />
              Manage graph variables…
            </button>
          </div>
        {/if}

        {#if isCallableNode && canvas}
          <div class="details-event-config">
            <label class="checkbox-label">
              <input
                type="checkbox"
                checked={canvas.exposeReference === true}
                onchange={(event) =>
                  onUpdateExposeReference((event.currentTarget as HTMLInputElement).checked)}
              />
              Expose callable reference
            </label>
            {#if canvas.exposeReference}
              <label class="checkbox-label">
                <input
                  type="checkbox"
                  checked={canvas.callableFrozen !== false}
                  onchange={(event) =>
                    onUpdateCallableFrozen((event.currentTarget as HTMLInputElement).checked)}
                />
                Frozen inputs (snapshot at enqueue time)
              </label>
            {/if}
          </div>
        {/if}

        {#if isBreakTuple && canvas}
          <div class="details-subheader">
            <span>Tuple outputs</span>
            <button class="details-add-button" onclick={onAddDataOutputPin}>
              <Icon name="add" size={13} />
              Add output
            </button>
          </div>
          <div class="details-pin-editor">
            {#each dataOutputs as pin (pin.id)}
              <div class="details-exec-pin-row">
                <input
                  class="details-pin-input"
                  value={pin.label ?? `item${pin.ordinal}`}
                  spellcheck="false"
                  autocomplete="off"
                  aria-label={`Tuple output label ${pin.ordinal + 1}`}
                  onchange={(event) =>
                    onUpdateDataOutputPinLabel(
                      pin.id,
                      (event.currentTarget as HTMLInputElement).value,
                    )}
                />
                <button
                  class="details-pin-remove"
                  disabled={dataOutputs.length <= 1}
                  onclick={() => onRemoveDataOutputPin(pin.id)}
                  aria-label={`Remove tuple output ${pin.label ?? `item${pin.ordinal}`}`}
                >
                  <Icon name="close" size={14} />
                </button>
              </div>
            {/each}
          </div>
        {/if}

        {#if dynamicExecSide && canvas}
          <div class="details-subheader">
            <span>Exec {dynamicExecSide}s</span>
            <button
              class="details-add-button"
              onclick={() => onAddExecPin(dynamicExecSide)}
              aria-label={`Add exec ${dynamicExecSide} pin`}
            >
              + Add {dynamicExecSide}
            </button>
          </div>
          <div class="details-pin-editor">
            {#each dynamicExecPins as pin (pin.id)}
              <div class="details-exec-pin-row">
                <span>{dynamicExecSide === "input" ? "Input" : "Output"} {pin.ordinal + 1}</span>
                <button
                  class="details-pin-remove"
                  disabled={dynamicExecPins.length <= MIN_VARIABLE_EXEC_PINS}
                  onclick={() => onRemoveExecPin(pin.id)}
                  aria-label={`Remove exec ${dynamicExecSide} ${pin.ordinal + 1}`}
                >
                  <Icon name="close" size={14} />
                </button>
              </div>
            {/each}
          </div>
        {/if}

        {#if isStart}
          <div class="details-subheader">
            <span>Graph inputs</span>
            <button class="details-add-button" onclick={onAddStartInput}>
              <Icon name="add" size={13} />
              Add input
            </button>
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
                    <Icon name="close" size={14} />
                  </button>
                </div>
              {/each}
            </div>
          {/if}
        {:else if isReturn}
          <div class="details-subheader">
            <span>Graph outputs</span>
            <button class="details-add-button" onclick={onAddReturnOutput}>
              <Icon name="add" size={13} />
              Add output
            </button>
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
                    <Icon name="close" size={14} />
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

      <section class="details-section">
        <h3>Tests</h3>
        {#if !definition || definition.kind === "builtin"}
          <p class="details-muted">Built-in nodes do not have a test suite.</p>
        {:else}
          <div class="tests-toolbar">
            <button class="details-add-button" onclick={addDraftCase} disabled={savingTests}>
              <Icon name="add" size={13} />
              Add case
            </button>
            <button
              class="details-add-button"
              onclick={() => void handleSaveTests()}
              disabled={!testsDirty || savingTests}
            >
              <Icon name="save" size={13} />
              {savingTests ? "Saving…" : "Save tests"}
            </button>
            <button
              class="tests-run-button"
              onclick={() => void handleRunTests()}
              disabled={testRunning || savingTests}
            >
              <Icon name={testRunning ? "progress_activity" : "science"} size={13} className={testRunning ? "spin-icon" : ""} />
              {testRunning ? "Running…" : "Run tests"}
            </button>
          </div>
          {#if testSuite?.testsPath}
            <div class="details-source mono" title={testSuite.testsPath}>{testSuite.testsPath}</div>
          {/if}
          {#if testSuite?.issues.length}
            <div class="details-issues">
              {#each testSuite.issues as issue, index (`${issue.code}:${index}`)}
                <div class={`details-issue-row severity-${issue.severity}`}>
                  <span class="details-issue-severity">{issue.severity}</span>
                  <code>{issue.code}</code>
                  <span>{issue.message}</span>
                </div>
              {/each}
            </div>
          {/if}
          {#if testsError}
            <div class="details-test-error">{testsError}</div>
          {/if}
          {#if draftCases.length === 0}
            <p class="details-muted">
              No tests yet. Add a case to specify inputs and expected outputs or failures.
            </p>
          {:else}
            {#each draftCases as draft, index (draft.id)}
              <div class="test-case-card">
                <div class="test-case-header">
                  <input
                    class="details-pin-input"
                    value={draft.name}
                    placeholder="Case name"
                    spellcheck="false"
                    autocomplete="off"
                    aria-label={`Test ${index + 1} name`}
                    oninput={(event) =>
                      updateDraft(index, (current) => ({
                        ...current,
                        name: (event.currentTarget as HTMLInputElement).value,
                      }))}
                  />
                  <select
                    class="test-mode-select"
                    value={draft.mode}
                    aria-label={`Test ${index + 1} expectation mode`}
                    onchange={(event) =>
                      updateDraft(index, (current) => ({
                        ...current,
                        mode: (event.currentTarget as HTMLSelectElement).value as DraftCase["mode"],
                      }))}
                  >
                    <option value="outputs">Returns outputs</option>
                    <option value="raises">Raises exception</option>
                    <option value="error" disabled={!definition.error}>Error pin failure</option>
                  </select>
                  <button
                    class="details-pin-remove"
                    onclick={() => removeDraftCase(index)}
                    aria-label={`Remove test ${draft.name}`}
                  >
                    <Icon name="close" size={14} />
                  </button>
                </div>

                {#each testInputKeys as pinName (pinName)}
                  <label class="test-field-row">
                    <span class="test-field-label">
                      {pinName}
                      {#if definition.inputs.find((pin) => pin.name === pinName)}
                        <span class="mono">
                          {definition.inputs.find((pin) => pin.name === pinName)?.type}
                        </span>
                      {/if}
                    </span>
                    <input
                      class="details-pin-input mono"
                      value={draft.inputTexts[pinName] ?? ""}
                      placeholder="value"
                      spellcheck="false"
                      autocomplete="off"
                      aria-label={`Test ${index + 1} input ${pinName}`}
                      oninput={(event) =>
                        updateInputText(
                          index,
                          pinName,
                          (event.currentTarget as HTMLInputElement).value,
                        )}
                    />
                  </label>
                {/each}

                {#if draft.mode === "outputs"}
                  {#each testOutputKeys as pinName (pinName)}
                    <label class="test-field-row">
                      <span class="test-field-label">
                        {pinName}
                        {#if definition.outputs.find((pin) => pin.name === pinName)}
                          <span class="mono">
                            {definition.outputs.find((pin) => pin.name === pinName)?.type}
                          </span>
                        {/if}
                      </span>
                      <input
                        class="details-pin-input mono"
                        value={draft.outputTexts[pinName] ?? ""}
                        placeholder="expected"
                        spellcheck="false"
                        autocomplete="off"
                        aria-label={`Test ${index + 1} expected output ${pinName}`}
                        oninput={(event) =>
                          updateOutputText(
                            index,
                            pinName,
                            (event.currentTarget as HTMLInputElement).value,
                          )}
                      />
                    </label>
                  {/each}
                {:else if draft.mode === "raises"}
                  <label class="test-field-row">
                    <span class="test-field-label">Exception type</span>
                    <input
                      class="details-pin-input mono"
                      value={draft.raisesType}
                      placeholder="ValueError"
                      spellcheck="false"
                      autocomplete="off"
                      aria-label={`Test ${index + 1} exception type`}
                      oninput={(event) =>
                        updateDraft(index, (current) => ({
                          ...current,
                          raisesType: (event.currentTarget as HTMLInputElement).value,
                        }))}
                    />
                  </label>
                  <label class="test-field-row">
                    <span class="test-field-label">Message contains</span>
                    <input
                      class="details-pin-input mono"
                      value={draft.raisesMessage}
                      placeholder="optional substring"
                      spellcheck="false"
                      autocomplete="off"
                      aria-label={`Test ${index + 1} exception message substring`}
                      oninput={(event) =>
                        updateDraft(index, (current) => ({
                          ...current,
                          raisesMessage: (event.currentTarget as HTMLInputElement).value,
                        }))}
                    />
                  </label>
                {:else}
                  <label class="test-field-row">
                    <span class="test-field-label">Error message contains</span>
                    <input
                      class="details-pin-input mono"
                      value={draft.errorMessage}
                      placeholder="optional substring"
                      spellcheck="false"
                      autocomplete="off"
                      aria-label={`Test ${index + 1} error message substring`}
                      oninput={(event) =>
                        updateDraft(index, (current) => ({
                          ...current,
                          errorMessage: (event.currentTarget as HTMLInputElement).value,
                        }))}
                    />
                  </label>
                {/if}
              </div>
            {/each}
          {/if}

          {#if testReport}
            <div class="test-report">
              <div class="test-report-header">
                <span class={`run-status ${testReport.status === "passed" ? "ok" : "error"}`}>
                  {testReport.status === "passed" ? "PASS" : "FAIL"}
                </span>
                <span>{testReport.cases.filter((item) => item.status === "passed").length}/{testReport.cases.length} cases</span>
                <span class="run-meta">{testReport.durationMs.toFixed(1)} ms</span>
              </div>
              {#if testReport.message}
                <div class="test-report-case failed">{testReport.message}</div>
              {/if}
              {#each testReport.cases as caseResult (caseResult.name)}
                <div class={`test-report-case ${caseResult.status === "failed" ? "failed" : ""}`}>
                  <span>{caseResult.status === "passed" ? "✓" : "✗"}</span>
                  <div>
                    <div>{caseResult.name}</div>
                    {#if caseResult.message}
                      <div class="test-report-case-message">{caseResult.message}</div>
                    {/if}
                  </div>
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
              <button
                type="button"
                class={`details-issue-row severity-${diagnostic.severity} location-target`}
                onclick={() => onFocusDiagnostic(diagnostic)}
                title="Center the graph element that raised this diagnostic"
              >
                <span class="details-issue-severity">{diagnostic.severity}</span>
                <code>{diagnostic.code}</code>
                <span>{diagnostic.message}</span>
              </button>
            {/each}
          </div>
        </section>
      {/if}
    </div>
  {/if}
</aside>
