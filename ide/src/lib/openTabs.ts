export type OpenTabKind = "graph" | "text";

export interface OpenTab {
  path: string;
  kind: OpenTabKind;
}

export function openTabKind(path: string): OpenTabKind {
  return path.endsWith(".excalidraw") ? "graph" : "text";
}

export function addOpenTab(tabs: OpenTab[], path: string): OpenTab[] {
  if (tabs.some((tab) => tab.path === path)) return tabs;
  return [...tabs, { path, kind: openTabKind(path) }];
}

export function removeOpenTab(tabs: OpenTab[], path: string): OpenTab[] {
  return tabs.filter((tab) => tab.path !== path);
}

export function neighborOpenTabAfterClose(
  tabs: OpenTab[],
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
