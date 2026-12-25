<script lang="ts">
  interface Props {
    name: string;
    size?: number;
    filled?: boolean;
    className?: string;
    title?: string;
  }

  let { name, size = 18, filled = false, className = "", title }: Props = $props();
</script>

<span
  class={`saber-icon material-symbols-rounded ${filled ? "filled" : ""} ${className}`}
  data-icon={name}
  aria-hidden={title ? undefined : "true"}
  role={title ? "img" : undefined}
  aria-label={title}
  title={title}
  style={`--icon-size:${size}px;`}
></span>
