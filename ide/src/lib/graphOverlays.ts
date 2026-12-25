export interface GraphOverlayEntry {
  graphPath: string;
  nodeId: string;
  nodeName: string;
}

export interface GraphOverlayState {
  entries: GraphOverlayEntry[];
  /** -1 means the root graph is active; otherwise index into entries. */
  activeIndex: number;
}

export const EMPTY_OVERLAY_STATE: GraphOverlayState = {
  entries: [],
  activeIndex: -1,
};

export function normalizeOverlayState(state: GraphOverlayState): GraphOverlayState {
  if (state.entries.length === 0) {
    return state.activeIndex === -1 ? state : { entries: [], activeIndex: -1 };
  }
  const clamped = Math.min(
    state.entries.length - 1,
    Math.max(-1, state.activeIndex),
  );
  return clamped === state.activeIndex ? state : { ...state, activeIndex: clamped };
}

export function pushOverlay(
  state: GraphOverlayState,
  entry: GraphOverlayEntry,
): GraphOverlayState {
  const entries = [...state.entries, entry];
  return { entries, activeIndex: entries.length - 1 };
}

export function setOverlayActiveIndex(
  state: GraphOverlayState,
  index: number,
): GraphOverlayState {
  const clamped =
    state.entries.length === 0
      ? -1
      : Math.min(state.entries.length - 1, Math.max(-1, Math.round(index)));
  if (clamped === state.activeIndex) return state;
  return { ...state, activeIndex: clamped };
}

export function closeOverlayFrom(
  state: GraphOverlayState,
  index: number,
): GraphOverlayState {
  if (index < 0 || index >= state.entries.length) return state;
  const entries = state.entries.slice(0, index);
  const activeIndex =
    state.activeIndex >= index ? index - 1 : state.activeIndex;
  return normalizeOverlayState({ entries, activeIndex });
}

export function findOverlayIndex(
  state: GraphOverlayState,
  graphPath: string,
): number {
  return state.entries.findIndex((entry) => entry.graphPath === graphPath);
}

export function dirtyOverlayDescendants(
  state: GraphOverlayState,
  graphPath: string,
  dirtyByPath: Record<string, boolean>,
): string[] {
  const index = findOverlayIndex(state, graphPath);
  const descendants = index >= 0 ? state.entries.slice(index + 1) : state.entries;
  const seen = new Set<string>();
  const dirty: string[] = [];
  for (const entry of descendants) {
    if (dirtyByPath[entry.graphPath] && !seen.has(entry.graphPath)) {
      seen.add(entry.graphPath);
      dirty.push(entry.graphPath);
    }
  }
  return dirty;
}
