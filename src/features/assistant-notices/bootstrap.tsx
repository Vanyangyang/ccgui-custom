import React from "react";
import ReactDOM from "react-dom/client";
import i18n from "@/lib/i18n";
import { ipc } from "@/lib/ipc";
import {
  applyAppearanceTokens,
  applyCachedTheme,
  applyTheme,
  bindSystemThemeSync,
  readCachedAppearance,
} from "@/features/settings/theme";
import { applyFontPreferences, readCachedFontPreferences } from "@/features/settings/font";
import { installTauriUnlistenGuard } from "@/lib/tauri-unlisten-guard";
import { AssistantNoticesOverlay } from "./AssistantNoticesOverlay";
import { AssistantNoticeDebateWindow } from "./AssistantNoticeDebateWindow";
import { AppCrashBoundary } from "@/components/crash/AppCrashBoundary";
import { installGlobalCrashHandlers } from "@/lib/crash";
import { listen } from "@/lib/transport";

/** This window never initializes the chat store, update handoff or plugins. */
export function startAssistantNoticesApp(debateWindow = false) {
  installTauriUnlistenGuard();
  installGlobalCrashHandlers();
  let disposed = false;
  let readGeneration = 0;
  let unlisten: (() => void) | undefined;
  applyCachedTheme();
  applyAppearanceTokens(readCachedAppearance(), false);
  applyFontPreferences(readCachedFontPreferences());
  document.documentElement.style.background=debateWindow ? "var(--color-background-primary-default)" : "transparent";
  document.body.style.background=debateWindow ? "var(--color-background-primary-default)" : "transparent";
  const root = ReactDOM.createRoot(document.getElementById("root")!);
  // The shared boundary marks appMounted after React commits, and renders a
  // useful crash surface if the overlay fails. Never disable the watchdog
  // merely because createRoot/render was called.
  root.render(<React.StrictMode><AppCrashBoundary>{debateWindow ? <AssistantNoticeDebateWindow /> : <AssistantNoticesOverlay />}</AppCrashBoundary></React.StrictMode>);
  const refresh = () => {
    const turn = ++readGeneration;
    void ipc.refreshAppSettings().then(settings => {
      if (disposed || turn !== readGeneration) return;
      applyTheme(settings.theme);
      applyAppearanceTokens({ themePreset: settings.themePreset, accentColor: settings.accentColor });
      applyFontPreferences({ fontFamily: settings.fontFamily ?? "", codeFontFamily: settings.codeFontFamily ?? "", fontFile: settings.fontFile ?? "", codeFontFile: settings.codeFontFile ?? "" });
      if (settings.language && settings.language !== i18n.language) void i18n.changeLanguage(settings.language);
    }).catch(() => {});
  };
  // Read immediately, then catch up after registration to close the startup gap.
  refresh();
  void listen("settings://changed", refresh).then(stopListening => {
    if (disposed) stopListening(); else { unlisten = stopListening; refresh(); }
  }).catch(() => {});
  const stopThemeSync = bindSystemThemeSync();
  const stop = () => {
    if (disposed) return;
    disposed = true;
    readGeneration++;
    unlisten?.();
    stopThemeSync();
    root.unmount();
  };
  if (import.meta.hot) import.meta.hot.dispose(stop);
  return stop;
}
