export interface EditorTab {
  path: string;
  content: string;
  savedContent: string;
  loading: boolean;
  saving: boolean;
  error: string | null;
}

export function createEditorTab(path: string): EditorTab {
  return {
    path,
    content: "",
    savedContent: "",
    loading: false,
    saving: false,
    error: null,
  };
}

export function isTabDirty(tab: EditorTab): boolean {
  return !tab.loading && tab.content !== tab.savedContent;
}

export function eraseTab(tabs: EditorTab[], path: string): EditorTab[] {
  return tabs.filter((tab) => tab.path !== path);
}

export function updateTab(
  tabs: EditorTab[],
  path: string,
  patch: Partial<EditorTab>,
): EditorTab[] {
  return tabs.map((tab) => (tab.path === path ? { ...tab, ...patch } : tab));
}

export function neighborAfterClose(
  tabs: EditorTab[],
  closedPath: string,
  activePath: string | null,
): string | null {
  if (activePath !== closedPath) return activePath;
  const index = tabs.findIndex((tab) => tab.path === closedPath);
  const remaining = tabs.filter((tab) => tab.path !== closedPath);
  if (remaining.length === 0) return null;
  if (index === -1) return remaining[0].path;
  return remaining[Math.min(index, remaining.length - 1)].path;
}
