export type ThemeId =
  | "saber"
  | "tokyo-night"
  | "dracula"
  | "nord"
  | "catppuccin"
  | "gruvbox"
  | "one-dark"
  | "rose-pine"
  | "solarized"
  | "github";

export type ThemeMode = "dark" | "light";

export interface ThemeOption {
  id: ThemeId;
  label: string;
  description: string;
  preview: Record<ThemeMode, { background: string; surface: string; accent: string; text: string }>;
}

export const THEME_STORAGE_KEY = "saber.appearance.theme.v1";
export const THEME_MODE_STORAGE_KEY = "saber.appearance.mode.v1";

export const THEME_OPTIONS: ThemeOption[] = [
  {
    id: "saber",
    label: "Saber",
    description: "The original Saber Foundry look: cool graphite and sky blue.",
    preview: {
      dark: { background: "#111315", surface: "#1d2227", accent: "#4dabf7", text: "#e7ecef" },
      light: { background: "#f4f6f9", surface: "#ffffff", accent: "#1971c2", text: "#1f2933" },
    },
  },
  {
    id: "tokyo-night",
    label: "Tokyo Night",
    description: "Deep indigo nights with neon blue, cyan, and violet highlights.",
    preview: {
      dark: { background: "#1a1b26", surface: "#24283b", accent: "#7aa2f7", text: "#c0caf5" },
      light: { background: "#e1e2e7", surface: "#f6f7fb", accent: "#34548a", text: "#343b58" },
    },
  },
  {
    id: "dracula",
    label: "Dracula",
    description: "Classic gothic purple with vivid pink, cyan, and green accents.",
    preview: {
      dark: { background: "#282a36", surface: "#343746", accent: "#bd93f9", text: "#f8f8f2" },
      light: { background: "#f5f5f7", surface: "#ffffff", accent: "#644ac9", text: "#2b2b3b" },
    },
  },
  {
    id: "nord",
    label: "Nord",
    description: "Arctic blues and muted frost tones, calm and low contrast.",
    preview: {
      dark: { background: "#2e3440", surface: "#3b4252", accent: "#88c0d0", text: "#eceff4" },
      light: { background: "#eceff4", surface: "#ffffff", accent: "#5e81ac", text: "#2e3440" },
    },
  },
  {
    id: "catppuccin",
    label: "Catppuccin",
    description: "Soft pastel Mocha for dark mode and Latte for light mode.",
    preview: {
      dark: { background: "#1e1e2e", surface: "#313244", accent: "#89b4fa", text: "#cdd6f4" },
      light: { background: "#eff1f5", surface: "#ffffff", accent: "#1e66f5", text: "#4c4f69" },
    },
  },
  {
    id: "gruvbox",
    label: "Gruvbox",
    description: "Warm retro earth tones with orange and yellow highlights.",
    preview: {
      dark: { background: "#282828", surface: "#3c3836", accent: "#83a598", text: "#ebdbb2" },
      light: { background: "#fbf1c7", surface: "#fffdf3", accent: "#076678", text: "#3c3836" },
    },
  },
  {
    id: "one-dark",
    label: "One Dark",
    description: "Atom's balanced slate palette with cool blue and violet accents.",
    preview: {
      dark: { background: "#282c34", surface: "#333842", accent: "#61afef", text: "#abb2bf" },
      light: { background: "#fafafa", surface: "#ffffff", accent: "#4078f2", text: "#383a42" },
    },
  },
  {
    id: "rose-pine",
    label: "Rosé Pine",
    description: "Muted rose, gold, and iris tones inspired by pine forests at dusk.",
    preview: {
      dark: { background: "#191724", surface: "#26233a", accent: "#c4a7e7", text: "#e0def4" },
      light: { background: "#faf4ed", surface: "#fffaf3", accent: "#907aa9", text: "#575279" },
    },
  },
  {
    id: "solarized",
    label: "Solarized",
    description: "Precision-tuned teal and ochre with balanced contrast.",
    preview: {
      dark: { background: "#002b36", surface: "#073642", accent: "#268bd2", text: "#93a1a1" },
      light: { background: "#fdf6e3", surface: "#fffbf0", accent: "#268bd2", text: "#586e75" },
    },
  },
  {
    id: "github",
    label: "GitHub",
    description: "Familiar Primer palette from GitHub's dark and light interfaces.",
    preview: {
      dark: { background: "#0d1117", surface: "#21262d", accent: "#58a6ff", text: "#c9d1d9" },
      light: { background: "#ffffff", surface: "#f6f8fa", accent: "#0969da", text: "#24292f" },
    },
  },
];

const THEME_IDS = new Set<string>(THEME_OPTIONS.map((option) => option.id));

export const DEFAULT_THEME: ThemeId = "saber";
export const DEFAULT_THEME_MODE: ThemeMode = "dark";

export function normalizeThemeId(raw: unknown): ThemeId {
  return typeof raw === "string" && THEME_IDS.has(raw) ? (raw as ThemeId) : DEFAULT_THEME;
}

export function normalizeThemeMode(raw: unknown): ThemeMode {
  return raw === "light" || raw === "dark" ? raw : DEFAULT_THEME_MODE;
}

export function readThemeSettings(): { theme: ThemeId; mode: ThemeMode } {
  try {
    return {
      theme: normalizeThemeId(localStorage.getItem(THEME_STORAGE_KEY)),
      mode: normalizeThemeMode(localStorage.getItem(THEME_MODE_STORAGE_KEY)),
    };
  } catch {
    return { theme: DEFAULT_THEME, mode: DEFAULT_THEME_MODE };
  }
}

export function writeThemeSettings(theme: ThemeId, mode: ThemeMode): void {
  try {
    localStorage.setItem(THEME_STORAGE_KEY, normalizeThemeId(theme));
    localStorage.setItem(THEME_MODE_STORAGE_KEY, normalizeThemeMode(mode));
  } catch {
    // Theme persistence is best-effort when storage is unavailable.
  }
}

export function applyTheme(theme: ThemeId, mode: ThemeMode): void {
  if (typeof document === "undefined") return;
  const root = document.documentElement;
  root.dataset.theme = normalizeThemeId(theme);
  root.dataset.mode = normalizeThemeMode(mode);
}

export function initializeTheme(): { theme: ThemeId; mode: ThemeMode } {
  const settings = readThemeSettings();
  applyTheme(settings.theme, settings.mode);
  return settings;
}
