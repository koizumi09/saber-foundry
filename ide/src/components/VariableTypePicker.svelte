<script lang="ts">
  import {
    containerSyntax,
    defaultChildTypeNode,
    defaultRootTypeNode,
    filterTypeOptions,
    formatTypeTree,
    isContainerTypeNode,
    nodeAtPath,
    parseTypeTree,
    replaceNodeAtPath,
    typeOptionsFor,
    type TypeNode,
    type TypeOption,
    type VariableTypePickerMode,
  } from "../lib/variableTypes";

  interface Props {
    mode: VariableTypePickerMode;
    value: string;
    onChange: (value: string) => void;
    ariaLabel: string;
    disabled?: boolean;
    allowResource?: boolean;
  }

  let {
    mode,
    value,
    onChange,
    ariaLabel,
    disabled = false,
    allowResource = true,
  }: Props = $props();

  let rootEl = $state<HTMLDivElement | null>(null);
  let openPath = $state<string | null>(null);
  let query = $state("");

  const tree = $derived(parseTypeTree(mode, value));
  const fallbackTree = $derived<TypeNode>(
    tree ?? {
      name: value.trim() || defaultRootTypeNode(mode).name,
      args: [],
    },
  );
  const containerNames = $derived(
    new Set(
      typeOptionsFor(mode, true)
        .map((option) => option.value)
        .filter((name) => mode === "canonical"
          ? name === "list" || name === "map"
          : name === "Vec" || name === "HashMap" || name === "BTreeMap"),
    ),
  );

  function closeMenu(): void {
    openPath = null;
    query = "";
  }

  function toggleMenu(path: string): void {
    if (disabled) return;
    if (openPath === path) {
      closeMenu();
    } else {
      openPath = path;
      query = "";
    }
  }

  function optionsFor(allowResource: boolean): TypeOption[] {
    return filterTypeOptions(typeOptionsFor(mode, allowResource), query);
  }

  function chooseOption(path: string, option: TypeOption): void {
    const baseTree = tree ?? fallbackTree;
    const current = nodeAtPath(baseTree, path);
    const isContainer = containerNames.has(option.value);
    let replacement: TypeNode;
    if (isContainer) {
      const child =
        current && isContainerTypeNode(current, mode) && current.args[0]
          ? current.args[0]
          : defaultChildTypeNode(mode);
      replacement = { name: option.value, args: [child] };
    } else {
      replacement = { name: option.value, args: [] };
    }
    const next = replaceNodeAtPath(baseTree, path, replacement);
    onChange(formatTypeTree(mode, next));
    closeMenu();
  }

  function handleWindowClick(event: MouseEvent): void {
    if (!openPath) return;
    if (
      rootEl &&
      event.target instanceof Node &&
      !rootEl.contains(event.target)
    ) {
      closeMenu();
    }
  }
</script>

<svelte:window onclick={handleWindowClick} />

<div class="variable-type-picker" bind:this={rootEl}>
  {#snippet renderNode(node: TypeNode, path: string, allowResource: boolean, depth: number)}
    <span class="type-picker-node">
      <button
        type="button"
        class="type-picker-trigger"
        aria-label={depth === 0 ? ariaLabel : `${ariaLabel} inner type`}
        aria-haspopup="listbox"
        aria-expanded={openPath === path}
        disabled={disabled}
        onclick={(event) => {
          event.stopPropagation();
          toggleMenu(path);
        }}
      >
        <span>{node.name}</span>
        <span class="type-picker-chevron" aria-hidden="true">▾</span>
      </button>
      {#if openPath === path}
        <div class="type-picker-menu" role="listbox" aria-label={`${ariaLabel} options`}>
          <input
            class="type-picker-search"
            bind:value={query}
            placeholder="Search types…"
            aria-label="Search types"
            spellcheck="false"
            autocomplete="off"
            oninput={() => {}}
            onclick={(event) => event.stopPropagation()}
          />
          <div class="type-picker-options">
            {#each optionsFor(allowResource) as option (option.value)}
              <button
                type="button"
                role="option"
                aria-selected={option.value === node.name}
                class={`type-picker-option ${option.value === node.name ? "selected" : ""}`}
                onclick={(event) => {
                  event.stopPropagation();
                  chooseOption(path, option);
                }}
              >
                <span class="type-option-label">{option.label}</span>
                <span class="type-option-description">{option.description}</span>
              </button>
            {:else}
              <div class="type-picker-empty">No matching types</div>
            {/each}
          </div>
        </div>
      {/if}
      {#if containerSyntax(mode, node.name)}
        <span class="type-picker-punct">{containerSyntax(mode, node.name)!.prefix}</span>
        {@render renderNode(node.args[0] ?? defaultChildTypeNode(mode), `${path}.0`, false, depth + 1)}
        <span class="type-picker-punct">{containerSyntax(mode, node.name)!.suffix}</span>
      {/if}
    </span>
  {/snippet}

  {@render renderNode(fallbackTree, "root", mode === "canonical" && allowResource, 0)}
</div>

<style>
  .variable-type-picker {
    display: inline-flex;
    align-items: center;
    min-width: 0;
    max-width: 100%;
    font-size: 12px;
  }

  .type-picker-node {
    position: relative;
    display: inline-flex;
    align-items: center;
    gap: 2px;
    min-width: 0;
  }

  .type-picker-trigger {
    display: inline-flex;
    align-items: center;
    gap: 4px;
    min-width: 0;
    height: 26px;
    padding: 0 7px;
    border: 1px solid var(--border-strong);
    border-radius: 4px;
    background: var(--bg-field);
    color: var(--text);
    font: inherit;
    cursor: pointer;
  }

  .type-picker-trigger:hover:not(:disabled) {
    border-color: var(--accent-border);
    background: var(--bg-hover-subtle);
  }

  .type-picker-trigger:disabled {
    opacity: 0.55;
    cursor: default;
  }

  .type-picker-chevron {
    color: var(--text-muted);
    font-size: 9px;
  }

  .type-picker-punct {
    color: var(--text-muted);
    font-family: "JetBrains Mono", ui-monospace, monospace;
    font-size: 11px;
    white-space: pre;
  }

  .type-picker-menu {
    position: absolute;
    z-index: 40;
    top: calc(100% + 4px);
    left: 0;
    width: min(270px, 70vw);
    padding: 6px;
    border: 1px solid var(--border-strong);
    border-radius: 6px;
    background: var(--bg-elevated-2);
    box-shadow: 0 8px 24px var(--shadow-50);
  }

  .type-picker-search {
    width: 100%;
    box-sizing: border-box;
    height: 26px;
    padding: 0 7px;
    border: 1px solid var(--border-strong);
    border-radius: 4px;
    background: var(--bg-field);
    color: var(--text);
    font: inherit;
  }

  .type-picker-options {
    display: flex;
    flex-direction: column;
    gap: 2px;
    max-height: 220px;
    margin-top: 5px;
    overflow-y: auto;
  }

  .type-picker-option {
    display: flex;
    flex-direction: column;
    gap: 1px;
    padding: 4px 6px;
    border: 0;
    border-radius: 4px;
    background: transparent;
    color: var(--text);
    font: inherit;
    text-align: left;
    cursor: pointer;
  }

  .type-picker-option:hover,
  .type-picker-option.selected {
    background: var(--bg-hover-subtle);
  }

  .type-option-label {
    font-family: "JetBrains Mono", ui-monospace, monospace;
    font-size: 11px;
    color: var(--text-strong);
  }

  .type-option-description {
    font-size: 10px;
    color: var(--text-muted);
  }

  .type-picker-empty {
    padding: 6px;
    color: var(--text-muted);
    font-size: 11px;
  }
</style>
