export const RECENT_PROJECTS_KEY = "saber.recentProjects";
export const MAX_RECENT_PROJECTS = 8;

export interface RecentStorage {
  getItem(key: string): string | null;
  setItem(key: string, value: string): void;
}

function defaultStorage(): RecentStorage | null {
  try {
    return typeof localStorage === "undefined" ? null : localStorage;
  } catch {
    return null;
  }
}

export function normalizeRecentProjects(
  value: unknown,
  limit = MAX_RECENT_PROJECTS,
): string[] {
  if (!Array.isArray(value)) return [];
  const projects: string[] = [];
  for (const item of value) {
    if (typeof item !== "string") continue;
    const root = item.trim();
    if (!root || projects.includes(root)) continue;
    projects.push(root);
    if (projects.length >= limit) break;
  }
  return projects;
}

export function addRecentProject(
  projects: string[],
  root: string,
  limit = MAX_RECENT_PROJECTS,
): string[] {
  const trimmed = root.trim();
  if (!trimmed) return normalizeRecentProjects(projects, limit);
  return normalizeRecentProjects([trimmed, ...projects], limit);
}

export function readRecentProjects(
  storage: RecentStorage | null = defaultStorage(),
): string[] {
  if (!storage) return [];
  try {
    const raw = storage.getItem(RECENT_PROJECTS_KEY);
    if (!raw) return [];
    return normalizeRecentProjects(JSON.parse(raw) as unknown);
  } catch {
    return [];
  }
}

export function writeRecentProjects(
  projects: string[],
  storage: RecentStorage | null = defaultStorage(),
): void {
  if (!storage) return;
  try {
    storage.setItem(RECENT_PROJECTS_KEY, JSON.stringify(normalizeRecentProjects(projects)));
  } catch {
    // Persistence is best-effort (e.g. storage disabled or full).
  }
}

export function projectDisplayName(root: string): string {
  const trimmed = root.replace(/[\\/]+$/, "");
  const parts = (trimmed || root).split(/[\\/]/).filter(Boolean);
  return parts[parts.length - 1] ?? root;
}
