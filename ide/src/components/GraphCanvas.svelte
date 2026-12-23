<script lang="ts">
  import { SvelteFlowProvider } from "@xyflow/svelte";
  import CanvasInner from "./CanvasInner.svelte";
  import type { ProjectModel } from "../lib/types";

  interface Props {
    project: ProjectModel;
    graphPath: string;
    onDirtyChange?: (dirty: boolean) => void;
  }

  let { project, graphPath, onDirtyChange }: Props = $props();
</script>

<SvelteFlowProvider>
  <CanvasInner {project} {graphPath} {onDirtyChange} />
</SvelteFlowProvider>
