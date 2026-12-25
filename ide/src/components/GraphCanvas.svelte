<script lang="ts">
  import { SvelteFlowProvider } from "@xyflow/svelte";
  import CanvasInner from "./CanvasInner.svelte";
  import type { NodeDefinition, ProjectModel } from "../lib/types";
  import type { Keybindings } from "../lib/keybindings";
  import type { EdgeStyle } from "../lib/canvas/edgeStyle";
  import type { GraphVariableDef, GraphVariableIssue } from "../lib/graphVars";

  interface Props {
    project: ProjectModel;
    keybindings: Keybindings;
    edgeStyle: EdgeStyle;
    graphPath: string;
    active?: boolean;
    onDirtyChange?: (dirty: boolean) => void;
    onUseAsGraphNode?: (graphPath: string) => void;
    onProjectChanged?: () => Promise<void> | void;
    onCreateNodeRequested?: (
      directory: string,
      position: { x: number; y: number },
      onCreated: (definition: NodeDefinition) => void,
    ) => void;
    onVariablesStateChange?: (
      state: {
        graphPath: string;
        variables: GraphVariableDef[];
        issues: GraphVariableIssue[];
        referenceCounts: Record<string, number>;
      } | null,
    ) => void;
    onVariablesActions?: (
      actions: { graphPath: string; openDialog: () => void } | null,
    ) => void;
    onOpenNodeScriptInNewTab?: (definition: NodeDefinition) => void;
    onOpenNodeGraphInNewTab?: (graphPath: string) => void;
    onEditGraphInPlace?: (graphPath: string, nodeId: string, nodeName: string) => void;
    onPrepareRun?: (graphPath: string) => Promise<boolean> | boolean;
    onRunGraph?: (graphPath: string) => Promise<void> | void;
    onRegisterSaveAction?: (
      graphPath: string,
      save: (() => Promise<boolean>) | null,
    ) => void;
  }

  let {
    project,
    keybindings,
    edgeStyle,
    graphPath,
    active = true,
    onDirtyChange,
    onUseAsGraphNode,
    onProjectChanged,
    onCreateNodeRequested,
    onVariablesStateChange,
    onVariablesActions,
    onOpenNodeScriptInNewTab,
    onOpenNodeGraphInNewTab,
    onEditGraphInPlace,
    onPrepareRun,
    onRunGraph,
    onRegisterSaveAction,
  }: Props = $props();
</script>

<SvelteFlowProvider>
  <CanvasInner
    {project}
    {keybindings}
    {edgeStyle}
    {graphPath}
    {active}
    {onDirtyChange}
    {onUseAsGraphNode}
    {onProjectChanged}
    {onCreateNodeRequested}
    {onVariablesStateChange}
    {onVariablesActions}
    {onOpenNodeScriptInNewTab}
    {onOpenNodeGraphInNewTab}
    {onEditGraphInPlace}
    {onPrepareRun}
    {onRunGraph}
    {onRegisterSaveAction}
  />
</SvelteFlowProvider>
