<script lang="ts">
  import { SvelteFlowProvider } from "@xyflow/svelte";
  import CanvasInner from "./CanvasInner.svelte";
  import type { NodeDefinition, ProjectModel } from "../lib/types";
  import type { Keybindings } from "../lib/keybindings";

  interface Props {
    project: ProjectModel;
    keybindings: Keybindings;
    graphPath: string;
    onDirtyChange?: (dirty: boolean) => void;
    onUseAsGraphNode?: (graphPath: string) => void;
    onProjectChanged?: () => Promise<void> | void;
    onCreateNodeRequested?: (
      directory: string,
      position: { x: number; y: number },
      onCreated: (definition: NodeDefinition) => void,
    ) => void;
  }

  let {
    project,
    keybindings,
    graphPath,
    onDirtyChange,
    onUseAsGraphNode,
    onProjectChanged,
    onCreateNodeRequested,
  }: Props = $props();
</script>

<SvelteFlowProvider>
  <CanvasInner
    {project}
    {keybindings}
    {graphPath}
    {onDirtyChange}
    {onUseAsGraphNode}
    {onProjectChanged}
    {onCreateNodeRequested}
  />
</SvelteFlowProvider>
