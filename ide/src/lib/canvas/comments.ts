import type { CanvasComment } from "./types";

export const DEFAULT_COMMENT_STROKE = "#ffe19a";
export const DEFAULT_AREA_STROKE = "#c99a2e";
export const DEFAULT_AREA_BACKGROUND = "#fff9db";
export const STICKY_AREA_GROUP_ID = "saber-area-sticky";

export interface CommentColorPreset {
  name: string;
  value: string;
}

export const COMMENT_STROKE_COLORS: CommentColorPreset[] = [
  { name: "Amber", value: "#e6b84a" },
  { name: "Yellow", value: "#ffe19a" },
  { name: "Blue", value: "#74c0fc" },
  { name: "Green", value: "#8ce99a" },
  { name: "Red", value: "#ff8787" },
  { name: "Purple", value: "#b197fc" },
  { name: "Gray", value: "#ced4da" },
];

export const COMMENT_BACKGROUND_COLORS: CommentColorPreset[] = [
  { name: "None", value: "transparent" },
  { name: "Yellow", value: "#fff9db" },
  { name: "Blue", value: "#d0ebff" },
  { name: "Green", value: "#d3f9d8" },
  { name: "Red", value: "#ffe3e3" },
  { name: "Purple", value: "#e5dbff" },
  { name: "Gray", value: "#e9ecef" },
];

export function commentStrokeColor(comment: CanvasComment): string {
  const fallback = comment.kind === "area" ? DEFAULT_AREA_STROKE : DEFAULT_COMMENT_STROKE;
  return comment.strokeColor?.trim() || fallback;
}

export function commentBackgroundColor(comment: CanvasComment): string {
  const fallback =
    comment.kind === "area" ? DEFAULT_AREA_BACKGROUND : "transparent";
  return comment.backgroundColor?.trim() || fallback;
}

export function colorWithAlpha(color: string, alpha: number): string {
  const trimmed = color.trim();
  if (!trimmed || trimmed === "transparent" || trimmed === "none") return "transparent";
  const hex = trimmed.replace(/^#/, "");
  const normalized =
    hex.length === 3
      ? hex
          .split("")
          .map((char) => char + char)
          .join("")
      : hex;
  if (/^[0-9a-fA-F]{6}$/.test(normalized)) {
    const r = parseInt(normalized.slice(0, 2), 16);
    const g = parseInt(normalized.slice(2, 4), 16);
    const b = parseInt(normalized.slice(4, 6), 16);
    return `rgba(${r}, ${g}, ${b}, ${alpha})`;
  }
  return trimmed;
}

export function commentBackgroundCss(comment: CanvasComment): string {
  const background = commentBackgroundColor(comment);
  return colorWithAlpha(background, comment.kind === "area" ? 0.14 : 0.22);
}

export function commentHasDefaultStroke(comment: CanvasComment): boolean {
  const value = commentStrokeColor(comment).toLowerCase();
  const fallback = (comment.kind === "area" ? DEFAULT_AREA_STROKE : DEFAULT_COMMENT_STROKE).toLowerCase();
  return value === fallback;
}

export function commentHasDefaultBackground(comment: CanvasComment): boolean {
  const value = commentBackgroundColor(comment).toLowerCase();
  const fallback = (comment.kind === "area" ? DEFAULT_AREA_BACKGROUND : "transparent").toLowerCase();
  return value === fallback;
}
