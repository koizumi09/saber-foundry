import { describe, expect, it } from "vitest";
import {
  addRecentProject,
  MAX_RECENT_PROJECTS,
  normalizeRecentProjects,
  projectDisplayName,
  readRecentProjects,
  RECENT_PROJECTS_KEY,
  writeRecentProjects,
  type RecentStorage,
} from "./recentProjects";

function memoryStorage(initial: Record<string, string> = {}): RecentStorage & {
  values: Record<string, string>;
} {
  const values = { ...initial };
  return {
    values,
    getItem: (key) => values[key] ?? null,
    setItem: (key, value) => {
      values[key] = value;
    },
  };
}

describe("recent projects", () => {
  it("normalizes invalid entries, dedupes, and limits the list", () => {
    expect(normalizeRecentProjects("bad")).toEqual([]);
    expect(normalizeRecentProjects([1, null, "", "  /a  ", "/a", "/b"])).toEqual([
      "/a",
      "/b",
    ]);
    const many = Array.from({ length: MAX_RECENT_PROJECTS + 3 }, (_, i) => `/p${i}`);
    expect(normalizeRecentProjects(many)).toHaveLength(MAX_RECENT_PROJECTS);
  });

  it("moves re-opened projects to the front without duplicates", () => {
    expect(addRecentProject(["/a", "/b", "/c"], "/b")).toEqual(["/b", "/a", "/c"]);
    expect(addRecentProject(["/a", "/b"], "/new")).toEqual(["/new", "/a", "/b"]);
    expect(addRecentProject(["/a", "/b"], "   ")).toEqual(["/a", "/b"]);
  });

  it("roundtrips through storage and tolerates malformed data", () => {
    const storage = memoryStorage();
    writeRecentProjects(["/a", "/b"], storage);
    expect(readRecentProjects(storage)).toEqual(["/a", "/b"]);

    const corrupt = memoryStorage({ [RECENT_PROJECTS_KEY]: "{not json" });
    expect(readRecentProjects(corrupt)).toEqual([]);

    const wrongShape = memoryStorage({ [RECENT_PROJECTS_KEY]: '{"a":1}' });
    expect(readRecentProjects(wrongShape)).toEqual([]);

    expect(readRecentProjects(null)).toEqual([]);
  });

  it("derives display names from paths", () => {
    expect(projectDisplayName("/home/user/saber")).toBe("saber");
    expect(projectDisplayName("/home/user/saber/")).toBe("saber");
    expect(projectDisplayName("C:\\work\\saber")).toBe("saber");
  });
});
