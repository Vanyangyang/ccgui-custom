import { ipc, type AppSettings } from "@/lib/ipc";
import { listen } from "@/lib/transport";
import {
  applyBackdropPreferences,
  CHAT_BACKDROP_STORAGE_KEY,
  hasPendingBackdropPersist,
  notifyBackdropThemeChanged,
  readCachedBackdropPreferences,
} from "./backdrop";
import {
  applyBlackRedRowImages,
  BLACK_RED_ROW_IMAGES_STORAGE_KEY,
  notifyBlackRedRowArtThemeChanged,
  readCachedBlackRedRowImages,
} from "./black-red-row-art";

/** Last resolved color scheme for the first paint, independent of the saved preference. */
export const THEME_STORAGE_KEY = "boardui:theme";
/** Window event fired by a theme toggle control; carries "dark" | "light". */
export const THEME_CHANGE_EVENT = "boardui:theme-change";

const SYSTEM_COLOR_SCHEME = "(prefers-color-scheme: dark)";
let themePreference: string | undefined;

export const THEME_PRESETS = ["mist", "warm", "aurora", "obsidian", "classic", "black-red"] as const;
export type ThemePreset = (typeof THEME_PRESETS)[number];
export const DEFAULT_THEME_PRESET: ThemePreset = "mist";

export const ACCENT_COLORS = ["blue", "indigo", "violet", "teal", "emerald", "amber"] as const;
export type AccentColor = (typeof ACCENT_COLORS)[number];
export const DEFAULT_ACCENT_COLOR: AccentColor = "blue";

export const THEME_PRESET_STORAGE_KEY = "ccgui-next.theme-preset:v1";
export const ACCENT_COLOR_STORAGE_KEY = "ccgui-next.accent-color:v1";

function readStorageSafe(key: string): string | null {
  try {
    return typeof window !== "undefined" ? window.localStorage.getItem(key) : null;
  } catch {
    return null;
  }
}

function writeStorageSafe(key: string, value: string): void {
  try {
    if (typeof window !== "undefined") {
      window.localStorage.setItem(key, value);
    }
  } catch {
    // Ignore storage access errors in restricted environments.
  }
}

export function normalizeThemePreset(value?: string | null): ThemePreset {
  const normalized = value?.trim().toLowerCase();
  return THEME_PRESETS.find((preset) => preset === normalized) ?? DEFAULT_THEME_PRESET;
}

export function normalizeAccentColor(value?: string | null): AccentColor {
  const normalized = value?.trim().toLowerCase();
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
  return DEFAULT_ACCENT_COLOR;
}

export function applyAppearanceTokens(
  opts: { themePreset?: string | null; accentColor?: string | null },
  persistCache = true,
): void {
  const preset = normalizeThemePreset(opts.themePreset);
  const accent = normalizeAccentColor(opts.accentColor);
  if (typeof document !== "undefined") {
    document.documentElement.dataset.themePreset = preset;
    document.documentElement.dataset.accent = accent;
  }
  if (persistCache) {
    writeStorageSafe(THEME_PRESET_STORAGE_KEY, preset);
    writeStorageSafe(ACCENT_COLOR_STORAGE_KEY, accent);
  }
  notifyBackdropThemeChanged();
  notifyBlackRedRowArtThemeChanged();
}

export function readCachedAppearance(): { themePreset: ThemePreset; accentColor: AccentColor } {
  return {
    themePreset: normalizeThemePreset(readStorageSafe(THEME_PRESET_STORAGE_KEY)),
    accentColor: normalizeAccentColor(readStorageSafe(ACCENT_COLOR_STORAGE_KEY)),
  };
}

function applyResolvedTheme(dark: boolean): void {
  document.documentElement.classList.toggle("dark", dark);
  writeStorageSafe(THEME_STORAGE_KEY, dark ? "dark" : "light");
  notifyBackdropThemeChanged();
}

export function applyCachedTheme(): void {
  const cached = readStorageSafe(THEME_STORAGE_KEY);
  if (cached === "dark" || cached === "light") applyResolvedTheme(cached === "dark");
}

/** Apply the selected preference to the page and the native window. */
export function applyTheme(theme: string): void {
  themePreference = theme;
  const dark = theme === "dark" ||
    (theme === "system" && window.matchMedia?.(SYSTEM_COLOR_SCHEME).matches === true);
  applyResolvedTheme(dark);
  // A fixed native theme suppresses OS theme changes in Windows WebView2.
  void ipc.setWindowTheme(theme === "system" ? null : dark).catch((error) => {
    console.warn("[theme] Failed to apply native window theme", error);
  });
}

export function applyAppearanceFromSettings(
  settings: Pick<AppSettings, "theme" | "themePreset" | "accentColor"> &
    Partial<Pick<AppSettings, "chatBackdrop" | "blackRedSelectedRowImages">>,
): void {
  applyTheme(settings.theme);
  applyAppearanceTokens({
    themePreset: settings.themePreset,
    accentColor: settings.accentColor,
  });
  if ("chatBackdrop" in settings && !hasPendingBackdropPersist()) {
    applyBackdropPreferences(settings.chatBackdrop);
  }
  if ("blackRedSelectedRowImages" in settings) {
    applyBlackRedRowImages(settings.blackRedSelectedRowImages);
  }
}

/** Persist a theme change (from a toggle control) back into app settings. */
export function bindThemeChangePersistence(): () => void {
  const onChange = (event: Event) => {
    const theme = (event as CustomEvent<string>).detail === "dark" ? "dark" : "light";
    ipc
      .getAppSettings()
      .then((settings) => ipc.updateAppSettings({ ...settings, theme }))
      .catch(() => {});
  };
  window.addEventListener(THEME_CHANGE_EVENT, onChange);
  return () => window.removeEventListener(THEME_CHANGE_EVENT, onChange);
}

/** Follow OS color-scheme changes while the active preference is "system". */
export function bindSystemThemeSync(): () => void {
  const media = window.matchMedia?.(SYSTEM_COLOR_SCHEME);
  const sync = () => {
    if (media && themePreference === "system") applyResolvedTheme(media.matches);
  };
  media?.addEventListener("change", sync);
  sync();
  return () => media?.removeEventListener("change", sync);
}

/** Keep theme/preset/accent in sync when settings://changed broadcasts from
 *  another surface or window. */
export function bindSettingsAppearanceSync(): () => void {
  let disposed = false;
  let unlisten: (() => void) | undefined;
  let readGeneration = 0;
  const sync = () => {
    const turn = ++readGeneration;
    const reader =
      typeof ipc.refreshAppSettings === "function"
        ? ipc.refreshAppSettings()
        : ipc.getAppSettings();
    void reader
      .then((settings) => {
        if (disposed || turn !== readGeneration || !settings) return;
        applyAppearanceFromSettings(settings);
      })
      .catch(() => {});
  };
  void listen("settings://changed", sync)
    .then((off) => {
      if (disposed) off();
      else unlisten = off;
    })
    .catch(() => {});
  return () => {
    disposed = true;
    readGeneration++;
    unlisten?.();
  };
}

/** Mirror cross-window localStorage updates (used by detached plugin windows). */
export function bindCachedAppearanceSync(): () => void {
  const onStorage = (event: StorageEvent) => {
    if (
      event.key !== null &&
      event.key !== THEME_PRESET_STORAGE_KEY &&
      event.key !== ACCENT_COLOR_STORAGE_KEY &&
      event.key !== CHAT_BACKDROP_STORAGE_KEY &&
      event.key !== BLACK_RED_ROW_IMAGES_STORAGE_KEY
    ) {
      return;
    }
    if (event.key === null || event.key === CHAT_BACKDROP_STORAGE_KEY) {
      applyBackdropPreferences(readCachedBackdropPreferences(), false);
    }
    if (event.key === null || event.key === BLACK_RED_ROW_IMAGES_STORAGE_KEY) {
      applyBlackRedRowImages(readCachedBlackRedRowImages(), false);
    }
    if (
      event.key === null ||
      event.key === THEME_PRESET_STORAGE_KEY ||
      event.key === ACCENT_COLOR_STORAGE_KEY
    ) {
      applyAppearanceTokens(readCachedAppearance(), false);
    }
  };
  window.addEventListener("storage", onStorage);
  return () => window.removeEventListener("storage", onStorage);
}
