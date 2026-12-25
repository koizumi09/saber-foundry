<script lang="ts">
  import Icon from "./Icon.svelte";
  import { tick } from "svelte";
  import {
    highlightCode,
    languageForPath,
    languageLabel,
    lineCount,
  } from "../lib/codeHighlight";

  interface Props {
    path: string;
    content: string;
    dirty: boolean;
    loading: boolean;
    saving: boolean;
    error: string | null;
    onChange: (value: string) => void;
    onSave: () => void | Promise<void>;
    onReload: () => void | Promise<void>;
    onClose?: () => void;
  }

  let {
    path,
    content,
    dirty,
    loading,
    saving,
    error,
    onChange,
    onSave,
    onReload,
    onClose,
  }: Props = $props();

  let textarea = $state<HTMLTextAreaElement | null>(null);
  let scrollTop = $state(0);
  let scrollLeft = $state(0);
  let cursorLine = $state(1);
  let cursorColumn = $state(1);

  const language = $derived(languageForPath(path));
  const highlighted = $derived(highlightCode(content, language));
  const lines = $derived(Array.from({ length: lineCount(content) }, (_, index) => index + 1));
  const indent = $derived(language === "python" ? "    " : "  ");

  function updateCursor(element: HTMLTextAreaElement): void {
    const position = element.selectionStart ?? 0;
    const before = content.slice(0, position);
    const lineBreak = before.lastIndexOf("\n");
    cursorLine = before.split("\n").length;
    cursorColumn = position - lineBreak;
  }

  function replaceRange(start: number, end: number, text: string): void {
    const next = content.slice(0, start) + text + content.slice(end);
    onChange(next);
  }

  async function handleKeydown(event: KeyboardEvent): Promise<void> {
    const element = event.currentTarget as HTMLTextAreaElement;
    if ((event.ctrlKey || event.metaKey) && event.key.toLowerCase() === "s") {
      event.preventDefault();
      event.stopPropagation();
      await onSave();
      return;
    }

    if (event.key === "Tab" && !event.ctrlKey && !event.metaKey && !event.altKey) {
      event.preventDefault();
      const start = element.selectionStart;
      const end = element.selectionEnd;
      const atLineStart =
        start === 0 || content[start - 1] === "\n";
      const insertion = atLineStart ? "    " : "  ";
      replaceRange(start, end, insertion);
      await tick();
      if (textarea) {
        const nextPosition = start + insertion.length;
        textarea.selectionStart = nextPosition;
        textarea.selectionEnd = nextPosition;
        updateCursor(textarea);
      }
      return;
    }

    if (event.key === "Enter" && !event.shiftKey && !event.ctrlKey && !event.metaKey && !event.altKey) {
      const start = element.selectionStart;
      const end = element.selectionEnd;
      const lineStart = content.lastIndexOf("\n", start - 1) + 1;
      const currentLine = content.slice(lineStart, start);
      const leading = currentLine.match(/^[ \t]*/)?.[0] ?? "";
      const addsIndent =
        language === "python" && /:\s*$/.test(currentLine);
      const insertion = `\n${leading}${addsIndent ? indent : ""}`;
      event.preventDefault();
      replaceRange(start, end, insertion);
      await tick();
      if (textarea) {
        const nextPosition = start + insertion.length;
        textarea.selectionStart = nextPosition;
        textarea.selectionEnd = nextPosition;
        updateCursor(textarea);
      }
    }
  }
</script>

<div class="code-editor-shell">
  <div class="editor-toolbar">
    <div class="editor-toolbar-main">
      <span class="editor-language-pill">{languageLabel(language)}</span>
      <span class="editor-path mono" title={path}>{path}</span>
      {#if dirty}
        <span class="editor-dirty-pill">unsaved</span>
      {/if}
    </div>
    <div class="editor-toolbar-actions">
      <span class="editor-cursor mono" title="Cursor position">Ln {cursorLine}, Col {cursorColumn}</span>
      <button
        type="button"
        class="editor-toolbar-button"
        onclick={() => void onReload()}
        disabled={saving}
        title="Reload from disk"
      >
        <Icon name="refresh" size={14} />
        Reload
      </button>
      <button
        type="button"
        class="editor-toolbar-button primary"
        onclick={() => void onSave()}
        disabled={!dirty || saving || loading}
        title="Save file (Ctrl+S)"
      >
        <Icon name="save" size={14} />
        {saving ? "Saving…" : "Save"}
      </button>
      {#if onClose}
        <button
          type="button"
          class="editor-toolbar-button"
          onclick={onClose}
          aria-label="Close editor tab"
          title="Close tab"
        >
          <Icon name="close" size={14} />
        </button>
      {/if}
    </div>
  </div>

  {#if error}
    <div class="editor-error" role="alert">{error}</div>
  {/if}

  <div class="code-editor-frame">
    {#if loading}
      <div class="editor-loading">Loading {path}…</div>
    {:else}
      <div class="editor-gutter" aria-hidden="true">
        <div class="editor-gutter-inner" style={`transform: translateY(${-scrollTop}px)`}>
          {#each lines as number (number)}
            <div class="editor-line-number">{number}</div>
          {/each}
        </div>
      </div>
      <div class="editor-surface">
        <pre class="editor-highlight" aria-hidden="true"><code
            class="editor-highlight-code"
            style={`transform: translate(${-scrollLeft}px, ${-scrollTop}px)`}
          >{@html highlighted}</code></pre>
        <textarea
          bind:this={textarea}
          class="editor-input mono"
          value={content}
          spellcheck="false"
          autocomplete="off"
          autocapitalize="off"
          wrap="off"
          aria-label={`Edit ${path}`}
          oninput={(event) => {
            const element = event.currentTarget;
            onChange(element.value);
            updateCursor(element);
          }}
          onkeydown={handleKeydown}
          onkeyup={(event) => updateCursor(event.currentTarget)}
          onclick={(event) => updateCursor(event.currentTarget)}
          onscroll={(event) => {
            scrollTop = event.currentTarget.scrollTop;
            scrollLeft = event.currentTarget.scrollLeft;
          }}
        ></textarea>
      </div>
    {/if}
  </div>
</div>
