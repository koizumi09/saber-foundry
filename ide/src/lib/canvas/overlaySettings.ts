export const OVERLAY_INSET_STORAGE_KEY = "saber.canvas.overlayInset.v1";
export const DEFAULT_OVERLAY_INSET = 32;
export const MIN_OVERLAY_INSET = 0;
export const MAX_OVERLAY_INSET = 200;

export function normalizeOverlayInset(raw: unknown): number {
  const value = typeof raw === "number" ? raw : Number(raw);
  if (!Number.isFinite(value)) return DEFAULT_OVERLAY_INSET;
  return Math.min(MAX_OVERLAY_INSET, Math.max(MIN_OVERLAY_INSET, Math.round(value)));
}

export function readOverlayInset(): number {
  try {
    const raw = localStorage.getItem(OVERLAY_INSET_STORAGE_KEY);
    if (raw === null) return DEFAULT_OVERLAY_INSET;
    return normalizeOverlayInset(Number(raw));
  } catch {
    return DEFAULT_OVERLAY_INSET;
  }
}

export function writeOverlayInset(value: number): void {
  localStorage.setItem(OVERLAY_INSET_STORAGE_KEY, String(normalizeOverlayInset(value)));
}
