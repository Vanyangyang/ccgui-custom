import { useEffect, useState } from "react";
import { createRoot } from "react-dom/client";
import "../../src/index.css";
import i18n from "@/lib/i18n";
import { AiChatSidebar, type AiChatRepo } from "@/components/application/ai-chat/ai-chat-sidebar";
import { GeneralSection } from "@/features/settings/GeneralSection";
import {
  applyAppearanceFromSettings,
  applyAppearanceTokens,
  applyTheme,
  type ThemePreset,
} from "@/features/settings/theme";
import { applyBlackRedRowImages } from "@/features/settings/black-red-row-art";

interface ImagePayload {
  mime: string;
  dataBase64: string;
  delayMs?: number;
  error?: string;
}

declare global {
  interface Window {
    __ROW_ART_INVOKE__: (command: string, args?: Record<string, unknown>) => Promise<unknown>;
    __ROW_ART_SEED__?: {
      images?: string[];
      payloads?: Record<string, ImagePayload>;
      dialogPickQueue?: string[][];
    };
    __rowArtFixture: {
      readCalls: string[];
      settingsWrites: number;
      setImages: (paths: string[]) => void;
      setPayloads: (map: Record<string, ImagePayload>) => void;
      queueDialogPick: (paths: string[]) => void;
      setTheme: (theme: "light" | "dark") => void;
      setPreset: (preset: ThemePreset) => void;
      setSidebarWidth: (width: number) => void;
      setStreaming: (streaming: boolean) => void;
      tickTime: () => void;
      openSettings: (open: boolean) => void;
      selectThread: (id: string) => void;
      getAppSettings: () => Record<string, unknown>;
    };
  }
}

const params = new URLSearchParams(location.search);
const initialLang = params.get("lang") === "en" ? "en" : "zh";
void i18n.changeLanguage(initialLang);
document.documentElement.lang = initialLang === "en" ? "en" : "zh-CN";

const initialTheme = params.get("theme") === "light" ? "light" : "dark";
const initialPreset = (params.get("preset") || "black-red") as ThemePreset;
const initialWidth = Number(params.get("width") || 290);

const seed = window.__ROW_ART_SEED__ ?? {};
let payloads: Record<string, ImagePayload> = { ...(seed.payloads ?? {}) };
const dialogPickQueue: string[][] = [...(seed.dialogPickQueue ?? [])];
const readCalls: string[] = [];

const appSettings: Record<string, unknown> = {
  theme: initialTheme,
  titlebar: "native",
  language: initialLang,
  sidebarThreadLimit: 10,
  themePreset: initialPreset,
  accentColor: params.get("accent") || "blue",
  blackRedSelectedRowImages: [...(seed.images ?? [])],
  fontFamily: "",
  fontFile: "",
  codeFontFamily: "",
  codeFontFile: "",
  composerSendShortcut: "enter",
  thinkingAutoCollapse: true,
  customModels: {},
  autoTitleEnabled: false,
  autoTitleEngine: "claude",
  autoTitleModel: "sonnet",
  autoTitleEffort: "low",
};

let settingsWrites = 0;

window.__ROW_ART_INVOKE__ = async (command, args = {}) => {
  if (command === "get_app_settings") return structuredClone(appSettings);
  if (command === "update_app_settings") {
    Object.assign(appSettings, (args as { settings?: object }).settings ?? {});
    settingsWrites += 1;
    return null;
  }
  if (command === "read_backdrop_image") {
    const filePath = String(args.path ?? "");
    readCalls.push(filePath);
    const entry = payloads[filePath];
    if (!entry) throw new Error("backdrop.err.read_failed");
    if (entry.delayMs && entry.delayMs > 0) {
      await new Promise((resolve) => setTimeout(resolve, entry.delayMs));
    }
    if (entry.error) throw new Error(entry.error);
    return { mime: entry.mime, dataBase64: entry.dataBase64 };
  }
  if (command === "plugin:dialog|open") {
    return dialogPickQueue.shift() ?? null;
  }
  if (command === "plugin:window|is_decorated") return true;
  if (command === "plugin:event|listen") return 1;
  if (command === "list_engines") return [];
  if (command === "list_engine_models") return { models: [], authoritative: true };
  if (/list|catalog|branches|prompts|agent/.test(command)) return [];
  return null;
};

applyAppearanceFromSettings({
  theme: initialTheme,
  themePreset: initialPreset,
  accentColor: String(appSettings.accentColor),
  blackRedSelectedRowImages: appSettings.blackRedSelectedRowImages as string[],
});

const THREADS = [
  { id: "codex/p5r-style", engine: "codex", label: "CCGUI ｜ 全面改为P5R风格", baseMin: 1, unseen: true },
  { id: "claude/black-red-row", engine: "claude", label: "黑红剪贴 ｜ 选中任务行随机怪盗背景", baseMin: 4, unseen: false },
  { id: "agy/audit-contrast", engine: "agy", label: "对比度复核 ｜ 明暗与窄侧栏回退验证", baseMin: 18, unseen: false },
  { id: "cursor/token-cleanup", engine: "cursor", label: "Token 整理 ｜ 焦点描边与命中区保留", baseMin: 45, unseen: false },
];

function FixtureApp() {
  const [activeId, setActiveId] = useState(THREADS[0].id);
  const [sidebarWidth, setSidebarWidth] = useState(initialWidth);
  const [streaming, setStreaming] = useState(false);
  const [tick, setTick] = useState(0);
  const [settingsOpen, setSettingsOpen] = useState(false);

  useEffect(() => {
    window.__rowArtFixture = {
      readCalls,
      get settingsWrites() {
        return settingsWrites;
      },
      setImages: (paths) => {
        appSettings.blackRedSelectedRowImages = [...paths];
        applyBlackRedRowImages(paths);
      },
      setPayloads: (map) => {
        payloads = { ...map };
      },
      queueDialogPick: (paths) => {
        dialogPickQueue.push([...paths]);
      },
      setTheme: (nextTheme) => {
        appSettings.theme = nextTheme;
        applyTheme(nextTheme);
      },
      setPreset: (nextPreset) => {
        appSettings.themePreset = nextPreset;
        applyAppearanceTokens({
          themePreset: nextPreset,
          accentColor: String(appSettings.accentColor),
        });
      },
      setSidebarWidth,
      setStreaming,
      tickTime: () => setTick((n) => n + 1),
      openSettings: setSettingsOpen,
      selectThread: setActiveId,
      getAppSettings: () => structuredClone(appSettings),
    };
  }, []);

  const repos: AiChatRepo[] = [
    {
      id: "ws-ccgui",
      path: "G:/VibeProj/ccgui-custom",
      label: "ccgui-custom",
      defaultOpen: true,
      threadLimit: 10,
      threads: THREADS.map((item) => ({
        id: item.id,
        engine: item.engine,
        workspacePath: "G:/VibeProj/ccgui-custom",
        workspaceLabel: "ccgui-custom",
        label: item.label,
        time: `${item.baseMin + tick}分钟`,
        streaming: streaming && item.id === activeId,
        unseen: item.unseen,
        isSelected: item.id === activeId,
      })),
    },
  ];

  return (
    <div
      data-chat-shell=""
      className="relative flex h-dvh w-full overflow-hidden bg-background-secondary-default"
    >
      <AiChatSidebar
        repos={repos}
        width={sidebarWidth}
        activeThreadId={activeId}
        onThreadSelect={setActiveId}
        onThreadAction={() => {}}
        onOpenSettings={() => setSettingsOpen(true)}
      />
      <main
        data-chat-main-panel=""
        className="flex min-h-0 min-w-0 flex-1 flex-col overflow-y-auto bg-background-primary-default p-6 text-text-primary"
      >
        <p className="mb-3 text-body-medium">Active thread: {activeId}</p>
        {settingsOpen && (
          <div data-fixture-settings="" className="max-w-[780px]">
            <GeneralSection />
          </div>
        )}
      </main>
    </div>
  );
}

createRoot(document.getElementById("fixture")!).render(<FixtureApp />);
