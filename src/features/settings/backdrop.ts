import { useSyncExternalStore } from "react";
import type { TFunction } from "i18next";
import { ipc, type BackdropImageData, type ChatBackdropSettings } from "@/lib/ipc";
import { isWeb } from "@/lib/platform";
import { readStoredJson, writeStored } from "@/lib/storage";
import type { AccentColor } from "./theme";

export const BACKDROP_IMAGE_EXTENSIONS = [
  "png",
  "jpg",
  "jpeg",
  "webp",
  "gif",
  "bmp",
  "avif",
] as const;

export const CHAT_BACKDROP_PRESETS = [
  "aurora-silk",
  "bayer-wave",
  "synth-horizon",
  "komorebi",
  "matrix-rain",
  "starfield-nebula",
  "custom-image",
  "none",
] as const;

export type ChatBackdropPreset = (typeof CHAT_BACKDROP_PRESETS)[number];
export type ChatBackdropColorMode = "palette" | "accent" | "custom";
export type ChatBackdropFit = "cover" | "contain" | "repeat";

export type RgbTriplet = [number, number, number];

export interface BackdropRgbPalette {
  primary: RgbTriplet;
  secondary: RgbTriplet;
  tertiary: RgbTriplet;
}

export const CHAT_BACKDROP_PALETTE_IDS = [
  "aurora-borealis",
  "cyber-neon",
  "sunset-bloom",
  "amber-forest",
  "midnight-pulse",
  "obsidian-gold",
] as const;

export type ChatBackdropPaletteId = (typeof CHAT_BACKDROP_PALETTE_IDS)[number];

export interface ChatBackdropColorPalette {
  id: ChatBackdropPaletteId;
  labelKey: string;
  swatches: readonly [string, string, string];
  light: BackdropRgbPalette;
  dark: BackdropRgbPalette;
}

export const CHAT_BACKDROP_PALETTES: readonly ChatBackdropColorPalette[] = [
  {
    id: "aurora-borealis",
    labelKey: "settings.chatBackdropPaletteAurora",
    swatches: ["#10b981", "#38bdf8", "#8b5cf6"],
    light: {
      primary: [5, 150, 105],
      secondary: [2, 132, 199],
      tertiary: [124, 58, 237],
    },
    dark: {
      primary: [52, 211, 153],
      secondary: [56, 189, 248],
      tertiary: [167, 139, 250],
    },
  },
  {
    id: "cyber-neon",
    labelKey: "settings.chatBackdropPaletteCyber",
    swatches: ["#06b6d4", "#ec4899", "#7c3aed"],
    light: {
      primary: [8, 145, 178],
      secondary: [219, 39, 119],
      tertiary: [124, 58, 237],
    },
    dark: {
      primary: [34, 211, 238],
      secondary: [244, 114, 182],
      tertiary: [167, 139, 250],
    },
  },
  {
    id: "sunset-bloom",
    labelKey: "settings.chatBackdropPaletteSunset",
    swatches: ["#f97316", "#f43f5e", "#eab308"],
    light: {
      primary: [234, 88, 12],
      secondary: [225, 29, 72],
      tertiary: [202, 138, 4],
    },
    dark: {
      primary: [251, 146, 60],
      secondary: [251, 113, 133],
      tertiary: [250, 204, 21],
    },
  },
  {
    id: "amber-forest",
    labelKey: "settings.chatBackdropPaletteAmberForest",
    swatches: ["#f59e0b", "#10b981", "#fb923c"],
    light: {
      primary: [217, 119, 6],
      secondary: [5, 150, 105],
      tertiary: [234, 88, 12],
    },
    dark: {
      primary: [251, 191, 36],
      secondary: [52, 211, 153],
      tertiary: [251, 146, 60],
    },
  },
  {
    id: "midnight-pulse",
    labelKey: "settings.chatBackdropPaletteMidnight",
    swatches: ["#2563eb", "#6366f1", "#22d3ee"],
    light: {
      primary: [37, 99, 235],
      secondary: [79, 70, 229],
      tertiary: [8, 145, 178],
    },
    dark: {
      primary: [96, 165, 250],
      secondary: [129, 140, 248],
      tertiary: [34, 211, 238],
    },
  },
  {
    id: "obsidian-gold",
    labelKey: "settings.chatBackdropPaletteGold",
    swatches: ["#eab308", "#ea580c", "#fde047"],
    light: {
      primary: [180, 83, 9],
      secondary: [194, 65, 12],
      tertiary: [202, 138, 4],
    },
    dark: {
      primary: [250, 204, 21],
      secondary: [251, 146, 60],
      tertiary: [254, 240, 138],
    },
  },
];

const PALETTE_MAP: Record<ChatBackdropPaletteId, ChatBackdropColorPalette> =
  Object.fromEntries(CHAT_BACKDROP_PALETTES.map((p) => [p.id, p])) as Record<
    ChatBackdropPaletteId,
    ChatBackdropColorPalette
  >;

/** Legacy preset names migrated transparently onto the curated 6-preset set. */
const LEGACY_PRESET_MAP: Record<string, ChatBackdropPreset> = {
  "pixel-wave": "bayer-wave",
  "bayer-dither": "bayer-wave",
  "flickering-grid": "bayer-wave",
  "aurora-mesh": "aurora-silk",
  "silk-ribbons": "aurora-silk",
  "blueprint-grid": "synth-horizon",
  "swiss-cross": "synth-horizon",
  topographic: "synth-horizon",
  "dot-constellation": "starfield-nebula",
};

export const DEFAULT_CHAT_BACKDROP: ChatBackdropSettings = {
  preset: "aurora-silk",
  opacity: 68,
  speed: 65,
  scale: 55,
  scrim: 52,
  colorMode: "palette",
  colorPalette: "aurora-borealis",
  customColor: "#06b6d4",
  customSecondaryColor: "#ec4899",
  imageFile: "",
  blur: 6,
  fit: "cover",
  parallax: true,
};

export function isProceduralBackdropPreset(preset: ChatBackdropPreset): boolean {
  return preset !== "none" && preset !== "custom-image";
}

export interface ChatBackdropRecipe {
  id:
    | "glacier-aurora"
    | "cyber-horizon"
    | "sunlit-amber"
    | "sunset-wave"
    | "terminal-matrix"
    | "deep-cosmos";
  labelKey: string;
  swatches: readonly [string, string, string];
  patch: Pick<
    ChatBackdropSettings,
    | "preset"
    | "opacity"
    | "speed"
    | "scale"
    | "scrim"
    | "colorMode"
    | "colorPalette"
    | "customColor"
    | "customSecondaryColor"
    | "parallax"
  >;
}

export const CHAT_BACKDROP_RECIPES: readonly ChatBackdropRecipe[] = [
  {
    id: "glacier-aurora",
    labelKey: "settings.chatBackdropRecipeGlacierAurora",
    swatches: ["#10b981", "#38bdf8", "#8b5cf6"],
    patch: {
      preset: "aurora-silk",
      opacity: 72,
      speed: 65,
      scale: 58,
      scrim: 48,
      colorMode: "palette",
      colorPalette: "aurora-borealis",
      customColor: "#10b981",
      customSecondaryColor: "#8b5cf6",
      parallax: true,
    },
  },
  {
    id: "cyber-horizon",
    labelKey: "settings.chatBackdropRecipeCyberHorizon",
    swatches: ["#06b6d4", "#ec4899", "#7c3aed"],
    patch: {
      preset: "synth-horizon",
      opacity: 82,
      speed: 85,
      scale: 55,
      scrim: 38,
      colorMode: "palette",
      colorPalette: "cyber-neon",
      customColor: "#06b6d4",
      customSecondaryColor: "#ec4899",
      parallax: true,
    },
  },
  {
    id: "sunlit-amber",
    labelKey: "settings.chatBackdropRecipeSunlitAmber",
    swatches: ["#f59e0b", "#10b981", "#fb923c"],
    patch: {
      preset: "komorebi",
      opacity: 78,
      speed: 45,
      scale: 62,
      scrim: 46,
      colorMode: "palette",
      colorPalette: "amber-forest",
      customColor: "#f59e0b",
      customSecondaryColor: "#10b981",
      parallax: true,
    },
  },
  {
    id: "sunset-wave",
    labelKey: "settings.chatBackdropRecipeSunsetWave",
    swatches: ["#f97316", "#f43f5e", "#eab308"],
    patch: {
      preset: "bayer-wave",
      opacity: 74,
      speed: 75,
      scale: 52,
      scrim: 52,
      colorMode: "palette",
      colorPalette: "sunset-bloom",
      customColor: "#f97316",
      customSecondaryColor: "#f43f5e",
      parallax: true,
    },
  },
  {
    id: "terminal-matrix",
    labelKey: "settings.chatBackdropRecipeTerminalMatrix",
    swatches: ["#10b981", "#22d3ee", "#a3e635"],
    patch: {
      preset: "matrix-rain",
      opacity: 76,
      speed: 95,
      scale: 54,
      scrim: 64,
      colorMode: "custom",
      colorPalette: "aurora-borealis",
      customColor: "#10b981",
      customSecondaryColor: "#22d3ee",
      parallax: true,
    },
  },
  {
    id: "deep-cosmos",
    labelKey: "settings.chatBackdropRecipeDeepCosmos",
    swatches: ["#2563eb", "#6366f1", "#22d3ee"],
    patch: {
      preset: "starfield-nebula",
      opacity: 84,
      speed: 55,
      scale: 60,
      scrim: 34,
      colorMode: "palette",
      colorPalette: "midnight-pulse",
      customColor: "#2563eb",
      customSecondaryColor: "#22d3ee",
      parallax: true,
    },
  },
];

export const CHAT_BACKDROP_STORAGE_KEY = "ccgui-next.chat-backdrop:v1";

const ACCENT_PALETTE: Record<
  AccentColor,
  { light: BackdropRgbPalette; dark: BackdropRgbPalette }
> = {
  blue: {
    light: { primary: [37, 99, 235], secondary: [6, 182, 212], tertiary: [124, 58, 237] },
    dark: { primary: [96, 165, 250], secondary: [34, 211, 238], tertiary: [192, 132, 252] },
  },
  indigo: {
    light: { primary: [79, 70, 229], secondary: [219, 39, 119], tertiary: [14, 165, 233] },
    dark: { primary: [129, 140, 248], secondary: [244, 114, 182], tertiary: [56, 189, 248] },
  },
  violet: {
    light: { primary: [124, 58, 237], secondary: [236, 72, 153], tertiary: [6, 182, 212] },
    dark: { primary: [167, 139, 250], secondary: [244, 114, 182], tertiary: [34, 211, 238] },
  },
  teal: {
    light: { primary: [13, 148, 136], secondary: [37, 99, 235], tertiary: [16, 185, 129] },
    dark: { primary: [45, 212, 191], secondary: [96, 165, 250], tertiary: [110, 231, 183] },
  },
  emerald: {
    light: { primary: [5, 150, 105], secondary: [8, 145, 178], tertiary: [217, 119, 6] },
    dark: { primary: [52, 211, 153], secondary: [34, 211, 238], tertiary: [251, 191, 36] },
  },
  amber: {
    light: { primary: [217, 119, 6], secondary: [225, 29, 72], tertiary: [234, 88, 12] },
    dark: { primary: [251, 191, 36], secondary: [251, 113, 133], tertiary: [251, 146, 60] },
  },
};

function clampNumber(value: number, min: number, max: number): number {
  return Math.min(max, Math.max(min, value));
}

function clampInt(value: unknown, min: number, max: number, fallback: number): number {
  if (typeof value !== "number" || !Number.isFinite(value)) return fallback;
  return clampNumber(Math.round(value), min, max);
}

export function normalizeBackdropPreset(value?: string | null): ChatBackdropPreset {
  const normalized = value?.trim().toLowerCase() ?? "";
  if ((CHAT_BACKDROP_PRESETS as readonly string[]).includes(normalized)) {
    return normalized as ChatBackdropPreset;
  }
  if (normalized in LEGACY_PRESET_MAP) {
    return LEGACY_PRESET_MAP[normalized];
  }
  return DEFAULT_CHAT_BACKDROP.preset as ChatBackdropPreset;
}

export function normalizeBackdropColorMode(value?: string | null): ChatBackdropColorMode {
  const normalized = value?.trim().toLowerCase();
  if (normalized === "accent" || normalized === "custom" || normalized === "palette") {
    return normalized;
  }
  return "palette";
}

export function normalizeBackdropPaletteId(value?: string | null): ChatBackdropPaletteId {
  const normalized = value?.trim().toLowerCase() ?? "";
  if ((CHAT_BACKDROP_PALETTE_IDS as readonly string[]).includes(normalized)) {
    return normalized as ChatBackdropPaletteId;
  }
  return DEFAULT_CHAT_BACKDROP.colorPalette as ChatBackdropPaletteId;
}

export function normalizeBackdropFit(value?: string | null): ChatBackdropFit {
  const normalized = value?.trim().toLowerCase();
  if (normalized === "contain" || normalized === "repeat") return normalized;
  return "cover";
}

export function normalizeBackdropHexColor(
  value?: string | null,
  fallback = DEFAULT_CHAT_BACKDROP.customColor,
): string {
  const trimmed = value?.trim() ?? "";
  return /^#[0-9a-f]{6}$/i.test(trimmed) ? trimmed.toLowerCase() : fallback;
}

function normalizeImageFile(value?: string | null): string {
  const trimmed = value?.trim() ?? "";
  if (!trimmed || /[\0\r\n]/.test(trimmed)) return "";
  return trimmed;
}

export function normalizeChatBackdrop(
  input?: Partial<ChatBackdropSettings> | null,
): ChatBackdropSettings {
  return {
    preset: normalizeBackdropPreset(input?.preset),
    opacity: clampInt(input?.opacity, 10, 100, DEFAULT_CHAT_BACKDROP.opacity),
    speed: clampInt(input?.speed, 0, 200, DEFAULT_CHAT_BACKDROP.speed),
    scale: clampInt(input?.scale, 20, 100, DEFAULT_CHAT_BACKDROP.scale),
    scrim: clampInt(input?.scrim, 0, 100, DEFAULT_CHAT_BACKDROP.scrim),
    colorMode: normalizeBackdropColorMode(input?.colorMode),
    colorPalette: normalizeBackdropPaletteId(input?.colorPalette),
    customColor: normalizeBackdropHexColor(
      input?.customColor,
      DEFAULT_CHAT_BACKDROP.customColor,
    ),
    customSecondaryColor: normalizeBackdropHexColor(
      input?.customSecondaryColor,
      DEFAULT_CHAT_BACKDROP.customSecondaryColor,
    ),
    imageFile: normalizeImageFile(input?.imageFile),
    blur: clampInt(input?.blur, 0, 24, DEFAULT_CHAT_BACKDROP.blur),
    fit: normalizeBackdropFit(input?.fit),
    parallax:
      typeof input?.parallax === "boolean" ? input.parallax : DEFAULT_CHAT_BACKDROP.parallax,
  };
}

export function applyBackdropRecipe(
  current: ChatBackdropSettings,
  recipe: ChatBackdropRecipe,
): ChatBackdropSettings {
  return normalizeChatBackdrop({ ...current, ...recipe.patch });
}

export function matchesBackdropRecipe(
  backdrop: ChatBackdropSettings,
  recipe: ChatBackdropRecipe,
): boolean {
  const p = recipe.patch;
  if (
    backdrop.preset !== p.preset ||
    backdrop.opacity !== p.opacity ||
    backdrop.speed !== p.speed ||
    backdrop.scale !== p.scale ||
    backdrop.scrim !== p.scrim ||
    backdrop.colorMode !== p.colorMode ||
    backdrop.parallax !== p.parallax
  ) {
    return false;
  }
  if (p.colorMode === "palette") {
    return normalizeBackdropPaletteId(backdrop.colorPalette) === p.colorPalette;
  }
  if (p.colorMode === "custom") {
    return (
      normalizeBackdropHexColor(backdrop.customColor) ===
        normalizeBackdropHexColor(p.customColor) &&
      normalizeBackdropHexColor(
        backdrop.customSecondaryColor,
        DEFAULT_CHAT_BACKDROP.customSecondaryColor,
      ) ===
        normalizeBackdropHexColor(
          p.customSecondaryColor,
          DEFAULT_CHAT_BACKDROP.customSecondaryColor,
        )
    );
  }
  return true;
}

export function effectiveBackdropPreset(
  backdrop: ChatBackdropSettings,
  webMode = isWeb,
): ChatBackdropPreset {
  const preset = normalizeBackdropPreset(backdrop.preset);
  if (webMode && preset === "custom-image") {
    return DEFAULT_CHAT_BACKDROP.preset as ChatBackdropPreset;
  }
  return preset;
}

function hexToRgb(hex: string, fallback: string): RgbTriplet {
  const normalized = normalizeBackdropHexColor(hex, fallback);
  const r = Number.parseInt(normalized.slice(1, 3), 16);
  const g = Number.parseInt(normalized.slice(3, 5), 16);
  const b = Number.parseInt(normalized.slice(5, 7), 16);
  return [r, g, b];
}

function rgbToHsl([r, g, b]: RgbTriplet): [number, number, number] {
  const rn = r / 255;
  const gn = g / 255;
  const bn = b / 255;
  const max = Math.max(rn, gn, bn);
  const min = Math.min(rn, gn, bn);
  const l = (max + min) / 2;
  if (max === min) return [0, 0, l];
  const d = max - min;
  const s = l > 0.5 ? d / (2 - max - min) : d / (max + min);
  let h = 0;
  if (max === rn) h = (gn - bn) / d + (gn < bn ? 6 : 0);
  else if (max === gn) h = (bn - rn) / d + 2;
  else h = (rn - gn) / d + 4;
  return [h * 60, s, l];
}

function hslToRgb([h, s, l]: [number, number, number]): RgbTriplet {
  const hn = ((h % 360) + 360) % 360;
  if (s <= 0) {
    const gray = Math.round(clampNumber(l, 0, 1) * 255);
    return [gray, gray, gray];
  }
  const c = (1 - Math.abs(2 * l - 1)) * s;
  const x = c * (1 - Math.abs(((hn / 60) % 2) - 1));
  const m = l - c / 2;
  let r1 = 0;
  let g1 = 0;
  let b1 = 0;
  if (hn < 60) [r1, g1, b1] = [c, x, 0];
  else if (hn < 120) [r1, g1, b1] = [x, c, 0];
  else if (hn < 180) [r1, g1, b1] = [0, c, x];
  else if (hn < 240) [r1, g1, b1] = [0, x, c];
  else if (hn < 300) [r1, g1, b1] = [x, 0, c];
  else [r1, g1, b1] = [c, 0, x];
  return [
    Math.round((r1 + m) * 255),
    Math.round((g1 + m) * 255),
    Math.round((b1 + m) * 255),
  ];
}

function normalizeAccentKey(accent?: string | null): AccentColor {
  const normalized = accent?.trim().toLowerCase();
  if (
    normalized === "blue" ||
    normalized === "indigo" ||
    normalized === "violet" ||
    normalized === "teal" ||
    normalized === "emerald" ||
    normalized === "amber"
  ) {
    return normalized;
  }
  return "blue";
}

function clampCustomTone(rgb: RgbTriplet, isDark: boolean): [number, number, number] {
  const [h, s, l] = rgbToHsl(rgb);
  // Generous luminance window: keeps neon/saturated picks vivid while avoiding
  // pure-black-on-dark or pure-white-on-light invisible strokes.
  const safeL = isDark ? clampNumber(l, 0.38, 0.86) : clampNumber(l, 0.26, 0.66);
  const hasChroma = s > 0.06;
  const safeS = hasChroma ? clampNumber(s, isDark ? 0.38 : 0.32, 0.98) : s;
  return [h, safeS, safeL];
}

/**
 * Resolve expressive tri-tone palette (primary, secondary, tertiary) for the
 * active backdrop color mode (`palette` | `accent` | `custom`).
 */
export function resolveBackdropRgb(
  backdrop: ChatBackdropSettings,
  accent: string | undefined,
  isDark: boolean,
): BackdropRgbPalette {
  const mode = normalizeBackdropColorMode(backdrop.colorMode);
  if (mode === "palette") {
    const pal = PALETTE_MAP[normalizeBackdropPaletteId(backdrop.colorPalette)];
    return isDark ? pal.dark : pal.light;
  }
  if (mode === "accent") {
    const entry = ACCENT_PALETTE[normalizeAccentKey(accent)];
    return isDark ? entry.dark : entry.light;
  }

  const pHsl = clampCustomTone(
    hexToRgb(backdrop.customColor, DEFAULT_CHAT_BACKDROP.customColor),
    isDark,
  );
  const sHsl = clampCustomTone(
    hexToRgb(
      backdrop.customSecondaryColor,
      DEFAULT_CHAT_BACKDROP.customSecondaryColor,
    ),
    isDark,
  );
  // Synthesize a luminous highlight tertiary midway between primary & secondary
  // with slight hue lift so multi-stop gradients stay rich and expressive.
  const dh = ((sHsl[0] - pHsl[0] + 540) % 360) - 180;
  const tHue = pHsl[0] + dh * 0.5 + (Math.abs(dh) < 18 ? 36 : 0);
  const tSat = Math.max(pHsl[1], sHsl[1]);
  const tLight = isDark
    ? clampNumber(Math.max(pHsl[2], sHsl[2]) + 0.08, 0.5, 0.9)
    : clampNumber(Math.min(pHsl[2], sHsl[2]) + 0.04, 0.3, 0.68);

  return {
    primary: hslToRgb(pHsl),
    secondary: hslToRgb(sHsl),
    tertiary: hslToRgb([tHue, tSat, tLight]),
  };
}

/**
 * Center reading corridor attenuation for the max-w-[750px] message column.
 * Returns a scalar in [0.10, 1] that preserves full pattern vibrance in the
 * side wings while fading smoothly inside the central reading zone according
 * to `scrimPct` (0 = full-bleed 1.0, 100 = deep 0.10 corridor protection).
 */
export function corridorAttenuation(
  x: number,
  width: number,
  scrimPct: number,
  preview = false,
): number {
  if (!(width > 0)) return 1;
  const scrim = clampInt(scrimPct, 0, 100, DEFAULT_CHAT_BACKDROP.scrim);
  if (scrim === 0) return 1;
  const dist = Math.abs(x - width * 0.5);
  const halfCorridor = preview ? width * 0.16 : Math.min(380, width * 0.32);
  const feather = preview
    ? Math.max(28, width * 0.14)
    : Math.max(84, Math.min(180, width * 0.13));
  let edgeFactor: number;
  if (dist <= halfCorridor) {
    edgeFactor = 0;
  } else if (dist >= halfCorridor + feather) {
    edgeFactor = 1;
  } else {
    const t = (dist - halfCorridor) / feather;
    edgeFactor = t * t * (3 - 2 * t);
  }
  const minCenterWeight = 1 - (scrim / 100) * 0.9;
  return minCenterWeight + (1 - minCenterWeight) * edgeFactor;
}

export interface BackdropSnapshot {
  backdrop: ChatBackdropSettings;
  themeRevision: number;
}

function backdropSignature(value: ChatBackdropSettings): string {
  return JSON.stringify(value);
}

function domThemeSignature(): string {
  if (typeof document === "undefined") return "light|mist|blue";
  const root = document.documentElement;
  const dark = root.classList.contains("dark") ? "dark" : "light";
  const preset = root.dataset.themePreset ?? "mist";
  const accent = root.dataset.accent ?? "blue";
  return `${dark}|${preset}|${accent}`;
}

let currentBackdrop = { ...DEFAULT_CHAT_BACKDROP };
let currentSignature = backdropSignature(currentBackdrop);
let currentThemeSignature = domThemeSignature();
let currentSnapshot: BackdropSnapshot = {
  backdrop: currentBackdrop,
  themeRevision: 0,
};
const listeners = new Set<() => void>();
const routeListeners = new Set<() => void>();
let pendingBackdropPersists = 0;

/** Track in-flight local settings saves so stale `settings://changed` reads do
 *  not clobber rapid preset/slider selections in Settings. */
export function beginBackdropPersist(): void {
  pendingBackdropPersists += 1;
}

export function endBackdropPersist(): void {
  pendingBackdropPersists = Math.max(0, pendingBackdropPersists - 1);
}

export function hasPendingBackdropPersist(): boolean {
  return pendingBackdropPersists > 0;
}

/** Notify mounted backdrops that the app router changed (React Router's
 *  HashRouter uses `history.pushState`, which does not fire `hashchange`). */
export function notifyBackdropRouteChanged(): void {
  routeListeners.forEach((listener) => listener());
}

export function subscribeBackdropRouteChange(listener: () => void): () => void {
  routeListeners.add(listener);
  return () => routeListeners.delete(listener);
}

function emitSnapshot(nextBackdrop: ChatBackdropSettings, bumpTheme: boolean): void {
  currentBackdrop = nextBackdrop;
  currentSignature = backdropSignature(nextBackdrop);
  currentSnapshot = {
    backdrop: currentBackdrop,
    themeRevision: bumpTheme ? currentSnapshot.themeRevision + 1 : currentSnapshot.themeRevision,
  };
  listeners.forEach((listener) => listener());
}

function subscribeBackdrop(listener: () => void): () => void {
  listeners.add(listener);
  return () => listeners.delete(listener);
}

function getBackdropSnapshot(): BackdropSnapshot {
  return currentSnapshot;
}

export function useBackdropSnapshot(): BackdropSnapshot {
  return useSyncExternalStore(subscribeBackdrop, getBackdropSnapshot, getBackdropSnapshot);
}

export function readCachedBackdropPreferences(): ChatBackdropSettings {
  return (
    readStoredJson(CHAT_BACKDROP_STORAGE_KEY, (raw) =>
      raw && typeof raw === "object" && !Array.isArray(raw)
        ? normalizeChatBackdrop(raw as Partial<ChatBackdropSettings>)
        : null,
    ) ?? { ...DEFAULT_CHAT_BACKDROP }
  );
}

export function applyBackdropPreferences(
  input?: Partial<ChatBackdropSettings> | null,
  persistCache = true,
): void {
  const normalized = normalizeChatBackdrop(input);
  if (persistCache) {
    writeStored(CHAT_BACKDROP_STORAGE_KEY, JSON.stringify(normalized));
  }
  const nextSignature = backdropSignature(normalized);
  if (nextSignature !== currentSignature) {
    emitSnapshot(normalized, false);
  }
}

export function notifyBackdropThemeChanged(): void {
  const nextTheme = domThemeSignature();
  if (nextTheme === currentThemeSignature) return;
  currentThemeSignature = nextTheme;
  emitSnapshot(currentBackdrop, true);
}

// ---------------------------------------------------------------------------
// Custom wallpaper loader + Blob URL cache
// ---------------------------------------------------------------------------

let activeObjectUrl: string | null = null;
let cachedImageLoad: { path: string; promise: Promise<string> } | null = null;

export function revokeBackdropObjectUrl(url: string | null): void {
  if (!url || typeof URL === "undefined" || typeof URL.revokeObjectURL !== "function") return;
  try {
    URL.revokeObjectURL(url);
  } catch {
    // Ignore revoke failures in constrained test runtimes.
  }
}

function decodeBase64(encoded: string): Uint8Array<ArrayBuffer> {
  const binary = atob(encoded);
  const bytes = new Uint8Array(binary.length);
  for (let i = 0; i < binary.length; i += 1) bytes[i] = binary.charCodeAt(i);
  return bytes;
}

export function backdropImageDataToUrl(data: BackdropImageData): string {
  const bytes = decodeBase64(data.dataBase64);
  const blob = new Blob([bytes], { type: data.mime });
  if (typeof URL === "undefined" || typeof URL.createObjectURL !== "function") {
    return `data:${data.mime};base64,${data.dataBase64}`;
  }
  return URL.createObjectURL(blob);
}

export function ensureBackdropImageLoaded(
  path: string,
  options?: { force?: boolean },
): Promise<string> {
  const normalized = normalizeImageFile(path);
  if (!normalized) {
    cachedImageLoad = null;
    revokeBackdropObjectUrl(activeObjectUrl);
    activeObjectUrl = null;
    return Promise.resolve("");
  }
  if (!options?.force && cachedImageLoad?.path === normalized) {
    return cachedImageLoad.promise;
  }
  const promise = (async () => {
    const data = await ipc.readBackdropImage(normalized);
    const url = backdropImageDataToUrl(data);
    if (url.startsWith("blob:")) {
      if (activeObjectUrl && activeObjectUrl !== url) {
        revokeBackdropObjectUrl(activeObjectUrl);
      }
      activeObjectUrl = url;
    }
    return url;
  })();
  promise.catch(() => {});
  cachedImageLoad = { path: normalized, promise };
  return promise;
}

const BACKDROP_ERROR_KEYS: Record<string, string> = {
  "backdrop.err.read_failed": "settings.chatBackdropErrRead",
  "backdrop.err.too_large": "settings.chatBackdropErrTooLarge",
  "backdrop.err.unsupported": "settings.chatBackdropErrUnsupported",
};

export function backdropErrorMessage(error: unknown, t: TFunction): string {
  const raw = error instanceof Error ? error.message : String(error ?? "");
  for (const [code, key] of Object.entries(BACKDROP_ERROR_KEYS)) {
    if (raw.includes(code)) return t(key);
  }
  return t("settings.chatBackdropErrRead");
}
