import type { OpenCodeConnection } from "./types";

export const OPENCODE_SETTINGS_KEY = "saber.opencode.connection.v1";

export function defaultOpenCodeConnection(): OpenCodeConnection {
  return { executable: "opencode", serverUrl: "", password: "" };
}

export function normalizeOpenCodeConnection(raw: unknown): OpenCodeConnection {
  if (!raw || typeof raw !== "object" || Array.isArray(raw)) {
    return defaultOpenCodeConnection();
  }
  const obj = raw as Record<string, unknown>;
  const executable =
    typeof obj.executable === "string" && obj.executable.trim().length > 0
      ? obj.executable.trim()
      : "opencode";
  const serverUrl = typeof obj.serverUrl === "string" ? obj.serverUrl.trim() : "";
  const password = typeof obj.password === "string" ? obj.password : "";
  return { executable, serverUrl, password };
}

export function parseStoredOpenCodeConnection(raw: string | null): OpenCodeConnection | null {
  if (!raw) return null;
  try {
    const parsed: unknown = JSON.parse(raw);
    if (!parsed || typeof parsed !== "object" || Array.isArray(parsed)) return null;
    const normalized = normalizeOpenCodeConnection(parsed);
    return normalized.executable ? normalized : null;
  } catch {
    return null;
  }
}

export function readOpenCodeConnection(): OpenCodeConnection | null {
  try {
    return parseStoredOpenCodeConnection(localStorage.getItem(OPENCODE_SETTINGS_KEY));
  } catch {
    return null;
  }
}

export function writeOpenCodeConnection(connection: OpenCodeConnection): void {
  const normalized = normalizeOpenCodeConnection(connection);
  localStorage.setItem(OPENCODE_SETTINGS_KEY, JSON.stringify(normalized));
}

export function clearOpenCodeConnection(): void {
  localStorage.removeItem(OPENCODE_SETTINGS_KEY);
}

export function isConnectionConfigured(connection: OpenCodeConnection | null): boolean {
  return !!connection && connection.executable.trim().length > 0;
}
