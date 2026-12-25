export const SKIP_DIRTY_OVERLAY_RUN_WARNING_KEY =
  "saber.run.skipDirtyOverlayWarning.v1";

export function readSkipDirtyOverlayRunWarning(): boolean {
  try {
    return localStorage.getItem(SKIP_DIRTY_OVERLAY_RUN_WARNING_KEY) === "true";
  } catch {
    return false;
  }
}

export function writeSkipDirtyOverlayRunWarning(skip: boolean): void {
  localStorage.setItem(SKIP_DIRTY_OVERLAY_RUN_WARNING_KEY, skip ? "true" : "false");
}
