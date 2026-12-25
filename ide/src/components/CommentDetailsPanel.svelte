<script lang="ts">
  import Icon from "./Icon.svelte";
  import type { CanvasComment } from "../lib/canvas/types";
  import {
    COMMENT_BACKGROUND_COLORS,
    COMMENT_STROKE_COLORS,
    commentBackgroundColor,
    commentStrokeColor,
  } from "../lib/canvas/comments";

  interface Props {
    comment: CanvasComment;
    onUpdate: (patch: Partial<CanvasComment>) => void;
    onClose: () => void;
  }

  let { comment, onUpdate, onClose }: Props = $props();

  const stroke = $derived(commentStrokeColor(comment));
  const background = $derived(commentBackgroundColor(comment));
  const title = $derived(comment.kind === "area" ? "Area comment" : "Note");

  function normalizedColor(value: string, fallback: string): string {
    return /^#[0-9a-fA-F]{6}$/.test(value) ? value : fallback;
  }
</script>

<aside class="node-details-panel comment-details-panel" aria-label="Comment details">
  <header class="details-panel-header">
    <div class="details-panel-heading">
      <span class="details-panel-kicker">Comment</span>
      <h2 class="details-panel-title">{title}</h2>
    </div>
    <button class="details-panel-close" onclick={onClose} aria-label="Hide comment details">
      <Icon name="close" size={18} />
    </button>
  </header>

  <div class="details-panel-content comment-details-content">
    <section class="comment-style-section">
      <div class="comment-style-heading">
        <span>Stroke color</span>
        <span class="comment-color-value mono">{stroke}</span>
      </div>
      <div class="comment-swatches" role="group" aria-label="Stroke color">
        {#each COMMENT_STROKE_COLORS as preset (preset.value)}
          <button
            type="button"
            class={`comment-swatch ${stroke.toLowerCase() === preset.value.toLowerCase() ? "active" : ""}`}
            style={`--swatch:${preset.value};`}
            title={preset.name}
            aria-label={`Stroke color ${preset.name}`}
            aria-pressed={stroke.toLowerCase() === preset.value.toLowerCase()}
            onclick={() => onUpdate({ strokeColor: preset.value })}
          ></button>
        {/each}
        <label class="comment-custom-color" title="Custom stroke color">
          <input
            type="color"
            aria-label="Custom stroke color"
            value={normalizedColor(stroke, "#ffe19a")}
            oninput={(event) =>
              onUpdate({ strokeColor: (event.currentTarget as HTMLInputElement).value })}
          />
          <span>+</span>
        </label>
      </div>
    </section>

    <section class="comment-style-section">
      <div class="comment-style-heading">
        <span>Background color</span>
        <span class="comment-color-value mono">{background}</span>
      </div>
      <div class="comment-swatches" role="group" aria-label="Background color">
        {#each COMMENT_BACKGROUND_COLORS as preset (preset.value)}
          <button
            type="button"
            class={`comment-swatch ${preset.value === "transparent" ? "transparent" : ""} ${background.toLowerCase() === preset.value.toLowerCase() ? "active" : ""}`}
            style={preset.value === "transparent" ? undefined : `--swatch:${preset.value};`}
            title={preset.name}
            aria-label={`Background color ${preset.name}`}
            aria-pressed={background.toLowerCase() === preset.value.toLowerCase()}
            onclick={() => onUpdate({ backgroundColor: preset.value })}
          ></button>
        {/each}
        <label class="comment-custom-color" title="Custom background color">
          <input
            type="color"
            aria-label="Custom background color"
            value={normalizedColor(background, comment.kind === "area" ? "#fff9db" : "#fff3bf")}
            oninput={(event) =>
              onUpdate({ backgroundColor: (event.currentTarget as HTMLInputElement).value })}
          />
          <span>+</span>
        </label>
      </div>
    </section>

    {#if comment.kind === "area"}
      <label class="comment-stick-toggle">
        <input
          class="toggle-switch"
          type="checkbox"
          role="switch"
          aria-label="Stick nodes inside area"
          checked={comment.stickToNodes === true}
          onchange={(event) =>
            onUpdate({ stickToNodes: (event.currentTarget as HTMLInputElement).checked })}
        />
        <span class="comment-stick-copy">
          <strong>Stick nodes</strong>
          <small>
            Drag this area to move nodes whose centers are inside it along with the area.
          </small>
        </span>
      </label>
    {/if}
  </div>
</aside>
