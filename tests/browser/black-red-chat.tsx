// 黑红剪贴（原型）acceptance/demo fixture.
//
// Production components — AiChatSidebar, SessionTabStrip, ChatConversation
// (timeline + composer), DiffView, CommandPalette with the real builtin
// commands and shortcut runtime, ShortcutsGuideModal, and the real
// GeneralSection behind the 打开设置 command — on synthetic history.
// black-red-chat.html replaces storage and every Tauri invoke before these
// modules load. Two store actions are fixture stand-ins: `send` appends a
// local placeholder reply instead of starting an engine, and `interrupt`
// clears the simulated running state. No model request, native window,
// real settings file or saved conversation is touched.
import { useEffect, useMemo, useRef, useState } from "react";
import { createRoot } from "react-dom/client";
import { HashRouter, useLocation, useNavigate } from "react-router-dom";
import GitCompare from "lucide-react/dist/esm/icons/git-compare";
import LayoutGrid from "lucide-react/dist/esm/icons/layout-grid";
import PanelLeftOpen from "lucide-react/dist/esm/icons/panel-left-open";
import Sparkles from "lucide-react/dist/esm/icons/sparkles";
import X from "lucide-react/dist/esm/icons/x";
import "../../src/index.css";
import i18n from "@/lib/i18n";
import { commandRegistry } from "@ccgui/plugin-sdk";
import type { ComposerInputHandle } from "@/components/application/ai-chat/ai-chat-composer";
import { AiChatSidebar, type AiChatRepo } from "@/components/application/ai-chat/ai-chat-sidebar";
import { SessionTabStrip, type SessionTabItem } from "@/features/chat/components/SessionTabStrip";
import { ChatConversation } from "@/features/chat/components/ChatConversation";
import { useChatStore, sessionKey } from "@/features/chat/store";
import { EMPTY_SESSION } from "@/features/chat/store/stream";
import { CommandPalette } from "@/features/commands/CommandPalette";
import { startShortcutRuntime } from "@/features/shortcuts/runtime";
import { ShortcutsGuideModal } from "@/features/shortcuts/ShortcutsGuideModal";
import { useShortcutsStore } from "@/features/shortcuts/store";
import { GeneralSection } from "@/features/settings/GeneralSection";
import {
  applyAppearanceTokens,
  applyTheme,
  readCachedAppearance,
  THEME_PRESETS,
  type ThemePreset,
} from "@/features/settings/theme";
import { applyBackdropPreferences, DEFAULT_CHAT_BACKDROP } from "@/features/settings/backdrop";
import { DiffView } from "@/features/git/DiffView";
import { useGitStore } from "@/features/git/store";
import { usePluginHubStore } from "@/features/plugins/hub/store";
import { useReleaseNotesTabStore } from "@/features/update/notes-tab";
import { useAgentStore } from "@/features/agents/agent-store";
import { usePromptStore } from "@/features/prompts/prompt-store";
import type { AssistantNoticesStatus } from "@/features/assistant-notices/types";
import type { EngineInfo, Message, SessionMeta, Workspace } from "@/lib/ipc";

declare global {
  interface Window {
    __BLACK_RED_INVOKE__: (command: string, args?: Record<string, unknown>) => Promise<unknown>;
    __blackRedFixture: {
      calls: { command: string; args: Record<string, unknown> }[];
      sends: string[];
      interrupts: number;
      fixtureCommandRuns: number;
      settingsWrites: number;
      snapshot: () => Record<string, unknown>;
    };
  }
}

const params = new URLSearchParams(location.search);
const lang = params.get("lang") === "en" ? "en" : "zh";
const statusSample = params.has("statusSample");
void i18n.changeLanguage(lang);
document.documentElement.lang = lang === "en" ? "en" : "zh-CN";

// ---------------------------------------------------------------- data ----
const WORKSPACE_PATH = "/fixture/ccgui-custom";
const workspace: Workspace = {
  id: "fixture-ws", path: WORKSPACE_PATH, name: "ccgui-custom",
  lastOpenedAt: null, sortOrder: null, groupId: null,
};
const fence = "```";
const LONG_REPLY = [
  "## 黑红剪贴：聊天外壳",
  "",
  "我会把**斜切**和**网点**放在导航与按钮上，给正文留出阅读空间 🧩。本轮核对：",
  "",
  ...(params.has("layoutSample") ? [
    "这轮检查覆盖消息列表、任务队列和底部输入区。打开右侧文件面板时，消息会跟随中间剩余的宽度重新排版。分屏时，每一格按自己的空间展示回复，窄格里的长命令可以在代码块内部滚动。在宽屏上，表格有足够空间同时比较参数、两种主题下的取值以及使用位置，正文的长段落也能保持稳定的阅读节奏。调整窗口尺寸后，可以继续从原来的输入位置编辑当前草稿。",
    "",
  ] : []),
  "1. 侧栏「新建会话」是朱红斜切块，带硬投影和一小段网点；",
  "2. 当前页签是反色斜切卡片，下面压一块朱红硬投影；",
  "3. 发送按钮是朱红斜切块，运行中换成反色的停止块；",
  "4. ⌘K 命令面板：暗色炭底 / 浅色暖纸，选中行有边条与回车符号。",
  "",
  "> [!NOTE]",
  "> 阅读区只继承语义颜色：不加网点，也不改 Markdown、代码块和表格的轮廓。",
  "",
  "> [!WARNING]",
  "> 低额度提示使用琥珀色，和朱红装饰分开；额度接近用尽时额度条才变红。",
  "",
  "> [!CAUTION]",
  "> 危险操作（删除、覆盖）保持深红语义和图标，不使用斜切形状。",
  "",
  "### 关键 token",
  "",
  "| Token | 浅色 | 深色 | 用途 |",
  "| --- | --- | --- | --- |",
  "| `--collage-vermilion` | `#d23a21` | `#d23a21` | 导航、页签投影、发送、命令面板 |",
  "| `--collage-focus` | 墨色 | 纸色 | 键盘与输入焦点描边 |",
  "| `--color-bubble-user` | 暖纸 | 暗炭（降亮度） | 用户气泡 |",
  "| `--color-text-error-primary` | red-700 | red-300 | 危险文字与 diff 删除行 |",
  "",
  fence + "ts",
  "// src/styles/black-red.css 只作用于聊天外壳的四组 chrome",
  "export const COLLAGE_SCOPE = [",
  "  \"[data-sidebar-nav-item]\",",
  "  \"[data-tab-strip] [data-tab-key]\",",
  "  \"[data-composer-action]\",",
  "  \"[data-command-palette]\",",
  "] as const;",
  "",
  "export function isCollageChrome(element: Element): boolean {",
  "  return COLLAGE_SCOPE.some((selector) => element.matches(selector));",
  "}",
  fence,
  "",
  fence + "diff",
  "- --color-bubble-user: var(--color-accent-600);",
  "+ --color-bubble-user: #2a2325; /* dark: dimmed warm charcoal */",
  "+ --color-bubble-user-foreground: #ece3d6;",
  fence,
  "",
  "窄窗口下长命令在代码块内部横向滚动，不撑破页面：",
  "",
  fence + "bash",
  "corepack pnpm exec vitest run src/features/commands/CommandPalette.test.tsx src/features/settings/theme.test.ts --reporter=verbose --no-file-parallelism",
  fence,
].join("\n");
const LONG_PROMPT = Array.from({ length: 26 }, (_, index) =>
  `第 ${index + 1} 行：长提示词用于检查用户气泡的折叠遮罩与展开按钮在纸色 / 暗炭气泡上的可读性，含中文、English 与 emoji 🧪。`,
).join("\n");

function message(seq: number, role: "user" | "assistant", text: string): Message {
  return { seq, role, text, ts: null };
}

const sessionsSeed: { meta: SessionMeta; messages: Message[]; failedTurn?: { userSeq: number; error: string } }[] = [
  {
    meta: meta("codex", "fixture-redesign", "界面重设计", 4),
    messages: [
      message(1, "user", "先看看聊天界面的新样式。"),
      message(2, "assistant", LONG_REPLY),
      message(3, "user", LONG_PROMPT),
      message(4, "assistant", "收到。长提示词已折叠，展开按钮沿用气泡前景色；表格、代码与告警在窄窗口下各自滚动。"),
      message(5, "user", "命令面板也换成同一套外观吗？"),
      {
        ...message(6, "assistant", "是的。按 **Ctrl+K**（macOS 为 ⌘K）打开：输入可筛选，↑/↓ 移动高亮，Enter 执行，Esc 关闭并把焦点还给原处。"),
        ...(statusSample && { durationMs: 6800, firstTextMs: 1700 }),
      },
    ],
  },
  {
    meta: meta("claude", "fixture-tokens", "主题变量", 2),
    messages: [
      message(1, "user", "检查主题变量与低额度提示的区分。"),
      message(2, "assistant", "输入框下方的额度状态读取演示数据：5 小时窗口已用 93%（红色额度条），7 天窗口 78%（琥珀色）。它们不使用朱红斜切形状。"),
    ],
  },
  {
    meta: meta("codex", "fixture-plugin-window", "插件窗口", 1),
    messages: [message(1, "user", "独立插件窗口只继承语义颜色，对吗？")],
    failedTurn: { userSeq: 1, error: "演示失败：此夹具未连接模型，请求没有发出（危险语义示例）。" },
  },
];

function meta(engine: string, sessionId: string, title: string, minutes: number): SessionMeta {
  const updatedAt = Date.now() - minutes * 60_000;
  return {
    engine, sessionId, workspacePath: WORKSPACE_PATH, filePath: `${WORKSPACE_PATH}/${sessionId}.jsonl`,
    fileSize: 1, fileMtimeMs: updatedAt, title, customTitle: null, preview: title,
    createdAt: updatedAt, updatedAt, messageCount: 4, pinned: false,
  } as SessionMeta;
}

const engines = (["codex", "claude"] as const).map((id) => ({
  id, available: true, enabled: true, supportsImages: true, supportsComputerUse: false,
  permissions: ["auto", "manual", "bypass"],
})) as unknown as EngineInfo[];

const DIFF_TEXT = [
  "diff --git a/src/styles/theme.css b/src/styles/theme.css",
  "--- a/src/styles/theme.css",
  "+++ b/src/styles/theme.css",
  "@@ -235,7 +235,11 @@",
  "   /* User message bubble */",
  "-  --color-bubble-user-text: var(--color-text-white);",
  "+  --color-bubble-user-foreground: var(--color-text-white);",
  "   --color-overlay-backdrop: rgb(0 0 0 / 0.4);",
  "@@ -900,3 +904,9 @@ html[data-theme-preset=\"classic\"]:not(.dark) {",
  "+html[data-theme-preset=\"black-red\"] {",
  "+  --collage-vermilion: #d23a21;",
  "+  --collage-focus: #171315;",
  "+}",
  "-/* removed: crimson preview swatch */",
].join("\n");

// ----------------------------------------------------------- mock IPC ----
const theme = params.get("theme") === "light" ? "light" : "dark";
const customWindow = params.has("customWindow");
let windowMaximized = false;
const appSettings: Record<string, unknown> = {
  theme, titlebar: customWindow ? "mac" : "native", language: lang, sidebarThreadLimit: 5,
  themePreset: params.get("preset") || "black-red", accentColor: params.get("accent") || "blue",
  fontFamily: "", fontFile: "", codeFontFamily: "", codeFontFile: "",
  composerSendShortcut: "enter", thinkingAutoCollapse: true, customModels: {},
  autoTitleEnabled: false, autoTitleEngine: "claude", autoTitleModel: "sonnet", autoTitleEffort: "low",
};
const fixture: Window["__blackRedFixture"] = {
  calls: [], sends: [], interrupts: 0, fixtureCommandRuns: 0, settingsWrites: 0,
  snapshot: () => ({}),
};
window.__blackRedFixture = fixture;
const nowSec = Math.floor(Date.now() / 1000);
window.__BLACK_RED_INVOKE__ = async (command, args = {}) => {
  fixture.calls.push({ command, args });
  if (fixture.calls.length > 400) fixture.calls.shift();
  if (command === "plugin:window|is_decorated") return !customWindow || params.has("pendingTitlebar");
  if (command === "plugin:window|is_maximized") return windowMaximized;
  if (command === "plugin:window|toggle_maximize") {
    windowMaximized = !windowMaximized;
    return null;
  }
  if (command === "get_app_settings") return structuredClone(appSettings);
  if (command === "update_app_settings") {
    Object.assign(appSettings, (args as { settings?: object }).settings ?? {});
    fixture.settingsWrites += 1;
    return null;
  }
  if (command === "load_session_page") {
    const seed = sessionsSeed.find((s) => s.meta.sessionId === args.sessionId);
    return { messages: seed?.messages ?? [], nextBefore: null, subagentHistory: [] };
  }
  if (command === "list_sessions") return sessionsSeed.map((s) => s.meta);
  if (command === "list_archived_sessions") return [];
  if (command === "collaboration_dispatch_cards") return [];
  if (command === "list_engines") return engines;
  if (command === "list_engine_models") return { models: [{ id: "fixture-model", name: `${String(args.engine)} fixture model` }], authoritative: true };
  if (command === "get_cli_config") return {};
  if (command === "official_config_read") return [];
  if (command === "claude_quota_read") return {
    status: "ready", collectedAt: nowSec,
    windows: {
      fiveHour: { usedPercentage: 93, resetsAt: nowSec + 3_600 },
      sevenDay: { usedPercentage: 78, resetsAt: nowSec + 86_400 * 3 },
    },
  };
  if (command === "codex_quota_read") {
    if (!statusSample) return { status: "unavailable", windows: {}, errorCode: "fixture" };
    return {
      status: "ready", collectedAt: nowSec,
      windows: {
        fiveHour: { usedPercentage: 33, resetsAt: nowSec + 7200 },
        sevenDay: { usedPercentage: 29, resetsAt: nowSec + 86_400 * 3 },
      },
    };
  }
  if (command === "throughput_stats_read" && statusSample) {
    const totals = { outputTokens: 6900, elapsedMs: 100_000, completedTurns: 4, excludedTurns: 0 };
    return { session: totals, global: totals, byEngine: { codex: totals } };
  }
  if (command === "codex_context_window_read" && statusSample) {
    return { contextWindow: null, autoCompactTokenLimit: null, block: "unavailable" };
  }
  if (command === "prompts_dirs") return { workspace: "/fixture/prompts", global: "/fixture/global-prompts" };
  if (command === "git_status") return { branch: "custom/protected", staged: [], unstaged: [], untracked: [], files: [] };
  if (command === "git_diff") return DIFF_TEXT;
  if (command === "read_file") return { kind: "other" };
  if (command === "assistant_notices_history") return [];
  if (command === "assistant_notices_status") return {
    revision: 1, enabled: true, available: true, observerEnabled: false,
    observerAvailable: false, adversarialAvailable: false, adversarialEnabled: false,
    paused: false, focusMode: false, voiceEnabled: false, voiceAvailable: false,
    displayTarget: { mode: "active" },
    bodyTextPercent: 100, titleTextPercent: 100, interfaceTextPercent: 100,
    observerEngine: "", observerModel: "", observerEffort: "",
    adversarialEngine: "", adversarialModel: "", adversarialEffort: "",
    reason: "", model: "", effort: "", provider: "", sourceEngines: [],
  } satisfies AssistantNoticesStatus;
  if (command === "plugin:event|listen") return callbackSeq++;
  if (/list|catalog|branches|prompts|agent/.test(command)) return [];
  return null;
};
let callbackSeq = 1;

// --------------------------------------------------------- appearance ----
// Same pre-paint path as bootstrap.tsx: cached theme + preset/accent tokens.
applyTheme(theme);
applyAppearanceTokens(readCachedAppearance(), false);
// Chat canvas backdrop is the user's own setting (default aurora-silk);
// ?backdrop=none shows the preset on a plain canvas for comparison.
let backdrop = params.get("backdrop") === "none" ? "none" : DEFAULT_CHAT_BACKDROP.preset;
applyBackdropPreferences({ ...DEFAULT_CHAT_BACKDROP, preset: backdrop }, false);
function toggleBackdrop() {
  backdrop = backdrop === "none" ? DEFAULT_CHAT_BACKDROP.preset : "none";
  applyBackdropPreferences({ ...DEFAULT_CHAT_BACKDROP, preset: backdrop }, false);
}

function setAppearance(patch: { theme?: string; themePreset?: ThemePreset }) {
  Object.assign(appSettings, patch);
  if (patch.theme) applyTheme(patch.theme);
  applyAppearanceTokens({
    themePreset: appSettings.themePreset as string,
    accentColor: appSettings.accentColor as string,
  });
}

// --------------------------------------------------------- chat store ----
useAgentStore.setState({ agents: [], builtInAgents: [], builtInDivisions: [], loaded: true, refresh: async () => {} });
usePromptStore.setState({ ensure: () => {}, refresh: async () => {} });
const tabOf = (m: SessionMeta) => ({ engine: m.engine, sessionId: m.sessionId, workspacePath: m.workspacePath });
const keyOf = (m: { engine: string; sessionId: string | null; workspacePath: string }) =>
  sessionKey(m.engine, m.sessionId, m.workspacePath);
const bySession = Object.fromEntries(sessionsSeed.map((s) => [keyOf(s.meta), {
  ...EMPTY_SESSION, messages: s.messages, failedTurn: s.failedTurn ?? null, error: s.failedTurn?.error ?? null,
  ...(statusSample && { usage: { info: { last_token_usage: { input_tokens: 80_000, output_tokens: 1920 }, model_context_window: 128_000 } } }),
}]));
const firstTab = tabOf(sessionsSeed[0].meta);
useChatStore.setState({
  initialized: true, active: firstTab, openTabs: sessionsSeed.map((s) => tabOf(s.meta)), activeEngine: "codex",
  workspaces: [workspace], sessions: sessionsSeed.map((s) => s.meta), drafts: {}, bySession, engines,
  models: { codex: "fixture-model", claude: "fixture-model" }, efforts: {}, providers: {}, permission: "manual",
  streamingByKey: {}, retryingByKey: {}, archivedSessionKeys: {}, unseen: {},
  // Fixture stand-ins (see header): no engine run, no model request.
  send: async (prompt: string) => {
    const active = useChatStore.getState().active;
    if (!active) return;
    fixture.sends.push(prompt);
    const key = keyOf(active);
    useChatStore.setState((s) => {
      const session = s.bySession[key] ?? EMPTY_SESSION;
      const seq = session.messages.reduce((max, m) => Math.max(max, m.seq), 0);
      return { bySession: { ...s.bySession, [key]: { ...session, failedTurn: null, error: null, messages: [
        ...session.messages,
        message(seq + 1, "user", prompt),
        message(seq + 2, "assistant", "（演示环境未连接模型：这是本地占位回复，没有发出任何请求。）"),
      ] } } };
    });
  },
  interrupt: async () => {
    fixture.interrupts += 1;
    setRunning(false);
  },
} as never);

function setRunning(running: boolean) {
  const active = useChatStore.getState().active;
  if (!active) return;
  const key = keyOf(active);
  useChatStore.setState((s) => ({
    bySession: { ...s.bySession, [key]: { ...(s.bySession[key] ?? EMPTY_SESSION), streaming: running } },
    streamingByKey: { ...s.streamingByKey, [key]: running },
  }));
}

// Plugin-style commands through the same registry the palette projects.
commandRegistry.register({
  id: "fixture:toggleTheme",
  title: () => (lang === "en" ? "Demo: toggle light / dark" : "演示：切换深浅色"),
  keywords: () => ["theme", "dark", "light", "shenqian", "深色", "浅色"],
  run: () => {
    fixture.fixtureCommandRuns += 1;
    setAppearance({ theme: document.documentElement.classList.contains("dark") ? "light" : "dark" });
  },
});
commandRegistry.register({
  id: "fixture:toggleRunning",
  title: () => (lang === "en" ? "Demo: toggle running state" : "演示：切换运行中状态"),
  keywords: () => ["running", "stop", "yunxing", "运行"],
  run: () => {
    fixture.fixtureCommandRuns += 1;
    const active = useChatStore.getState().active;
    setRunning(!(active && useChatStore.getState().streamingByKey[keyOf(active)]));
  },
});

// ------------------------------------------------------------------ UI ----
function sidebarRepos(activeId: string | undefined): AiChatRepo[] {
  return [{
    id: workspace.id, path: WORKSPACE_PATH, label: "ccgui-custom", defaultOpen: true, threadLimit: 5,
    threads: sessionsSeed.map((s, index) => ({
      id: `${s.meta.engine}/${s.meta.sessionId}`, engine: s.meta.engine, workspacePath: WORKSPACE_PATH,
      label: s.meta.title ?? "", time: `${[4, 12, 40][index]}m`, updatedAt: s.meta.updatedAt ?? null,
      isSelected: activeId === `${s.meta.engine}/${s.meta.sessionId}`,
    })),
  }];
}

function SettingsOverlay({ onClose }: { onClose: () => void }) {
  const closeRef = useRef<HTMLButtonElement>(null);
  useEffect(() => {
    closeRef.current?.focus();
    const onKey = (event: KeyboardEvent) => { if (event.key === "Escape") onClose(); };
    window.addEventListener("keydown", onKey);
    return () => window.removeEventListener("keydown", onKey);
  }, [onClose]);
  return (
    <div role="dialog" aria-modal="true" aria-label={i18n.t("settings.title")} data-fixture-settings=""
      className="fixed inset-0 z-100 flex justify-center overflow-y-auto bg-overlay-backdrop p-4">
      <div className="h-fit w-full max-w-[860px] rounded-xl border border-border-button-default bg-background-secondary-default p-4 text-text-primary">
        <div className="mb-3 flex items-center justify-between gap-2">
          <strong className="text-headline-medium">{i18n.t("settings.title")} · {lang === "en" ? "fixture (real GeneralSection)" : "演示（真实通用设置）"}</strong>
          <button ref={closeRef} type="button" onClick={onClose} aria-label={i18n.t("common.close")} title={i18n.t("common.close")}
            className="flex size-8 items-center justify-center rounded-lg hover:bg-background-secondary-hover focus-visible:outline-2 focus-visible:outline-border-focus-ring">
            <X className="size-4" aria-hidden />
          </button>
        </div>
        <GeneralSection />
      </div>
    </div>
  );
}

const fixtureButton = "rounded border border-border-button-default bg-background-primary-default px-2 py-1 text-caption-1-medium text-text-secondary hover:text-text-primary";

function Fixture() {
  const chat = useChatStore();
  const hub = usePluginHubStore();
  const notes = useReleaseNotesTabStore();
  const diffView = useGitStore((s) => s.diffView);
  const guideOpen = useShortcutsStore((s) => s.guideOpen);
  const location = useLocation();
  const navigate = useNavigate();
  const composerRef = useRef<ComposerInputHandle | null>(null);
  const [wide, setWide] = useState(() => window.innerWidth >= 900);
  const [sidebarOpen, setSidebarOpen] = useState(() => window.innerWidth >= 900);
  const [readoutOpen, setReadoutOpen] = useState(false);
  const [controlsOpen, setControlsOpen] = useState(() => window.innerWidth >= 900);
  const [, redraw] = useState(0);
  useEffect(() => startShortcutRuntime(), []);
  useEffect(() => {
    const onResize = () => {
      const next = window.innerWidth >= 900;
      setWide(next);
      if (!next) setSidebarOpen(false);
    };
    window.addEventListener("resize", onResize);
    const observer = new MutationObserver(() => redraw((n) => n + 1));
    observer.observe(document.documentElement, { attributes: true, attributeFilter: ["class", "data-theme-preset"] });
    return () => { window.removeEventListener("resize", onResize); observer.disconnect(); };
  }, []);

  const activeKey = diffView ? "diff" : hub.active ? "plugin-hub" : notes.active ? "release-notes" : chat.active ? keyOf(chat.active) : null;
  const tabs = useMemo<SessionTabItem[]>(() => {
    const items: SessionTabItem[] = chat.openTabs.map((tab) => {
      const seed = sessionsSeed.find((s) => s.meta.sessionId === tab.sessionId);
      const key = keyOf(tab);
      return { key, label: seed?.meta.title ?? key, engine: tab.engine, session: tab, streaming: Boolean(chat.streamingByKey[key]) };
    });
    items.push({ key: "diff", label: "theme.css", icon: GitCompare, streaming: false, title: "src/styles/theme.css (diff)" });
    if (hub.open) items.push({ key: "plugin-hub", label: i18n.t("plugins.hub.title"), icon: LayoutGrid, streaming: false });
    if (notes.open) items.push({ key: "release-notes", label: lang === "en" ? "Release notes" : "版本更新", icon: Sparkles, streaming: false });
    return items;
  }, [chat.openTabs, chat.streamingByKey, hub.open, notes.open]);

  const selectTab = (key: string) => {
    useGitStore.getState().closeDiff();
    usePluginHubStore.getState().deactivate();
    useReleaseNotesTabStore.getState().deactivate();
    if (key === "diff") { useGitStore.getState().openDiff(WORKSPACE_PATH, { file: "src/styles/theme.css", staged: false }); return; }
    if (key === "plugin-hub") { usePluginHubStore.getState().activate(); return; }
    if (key === "release-notes") { useReleaseNotesTabStore.getState().activate(); return; }
    const tab = chat.openTabs.find((t) => keyOf(t) === key);
    if (tab) chat.focusTab(tab.engine, tab.sessionId, tab.workspacePath);
  };
  const closeTab = (key: string) => {
    if (key === "diff") { useGitStore.getState().closeDiff(); return; }
    if (key === "plugin-hub") { usePluginHubStore.getState().close(); return; }
    if (key === "release-notes") { useReleaseNotesTabStore.getState().close(); return; }
    const tab = chat.openTabs.find((t) => keyOf(t) === key);
    if (tab) chat.closeTab(tab.engine, tab.sessionId, tab.workspacePath);
  };
  const selectThread = (id: string) => {
    const seed = sessionsSeed.find((s) => `${s.meta.engine}/${s.meta.sessionId}` === id);
    if (!seed) return;
    useGitStore.getState().closeDiff();
    usePluginHubStore.getState().deactivate();
    useReleaseNotesTabStore.getState().deactivate();
    void chat.selectSession(seed.meta.engine, seed.meta.sessionId, WORKSPACE_PATH);
    if (!wide) setSidebarOpen(false);
  };

  const dark = document.documentElement.classList.contains("dark");
  const preset = document.documentElement.dataset.themePreset ?? "mist";
  const activeThreadId = chat.active?.sessionId ? `${chat.active.engine}/${chat.active.sessionId}` : undefined;
  fixture.snapshot = () => ({
    hash: window.location.hash, dark, preset, activeKey, settingsOpen: location.pathname === "/settings",
    pluginHub: { open: hub.open, active: hub.active, view: (hub as unknown as { view?: string }).view },
    releaseNotes: { open: notes.open, active: notes.active }, shortcutsGuideOpen: guideOpen,
    sends: fixture.sends.length, interrupts: fixture.interrupts, fixtureCommandRuns: fixture.fixtureCommandRuns,
    settingsWrites: fixture.settingsWrites, activeElement: describe(document.activeElement),
    modelCalls: fixture.calls.filter((c) => /send_message|start_run|summarize/.test(c.command)).length,
  });

  return (
    <>
      <div data-chat-shell="" className="relative flex h-dvh w-full overflow-hidden bg-background-secondary-default">
        {sidebarOpen && (
          <div className={wide ? "contents" : "absolute inset-y-0 left-0 z-40 shadow-xl"}>
            <AiChatSidebar
              repos={sidebarRepos(activeThreadId)} width={260} activeThreadId={activeThreadId}
              onThreadSelect={selectThread} onThreadAction={() => {}}
              onNewSession={() => chat.startNewChat(WORKSPACE_PATH, "codex")}
              onOpenPlugins={() => usePluginHubStore.getState().openHub("installed")}
              onOpenSettings={() => navigate("/settings")}
              onClose={() => setSidebarOpen(false)}
            />
          </div>
        )}
        <div data-chat-main-panel="" className="flex min-h-0 min-w-0 flex-1 flex-col overflow-hidden bg-background-primary-default bg-[image:var(--surface-main-backdrop)] md:rounded-l-[14px] md:border-l md:border-separator-border md:[box-shadow:var(--shadow-main-panel)]">
          <div id="center-tabpanel" role="tabpanel" className="relative flex min-h-0 min-w-0 flex-1 overflow-hidden">
            {diffView ? (
              <DiffView workspacePath={WORKSPACE_PATH} target={diffView.target} status={undefined}
                onBack={() => useGitStore.getState().closeDiff()} />
            ) : hub.active || notes.active ? (
              <section className="m-auto max-w-md p-6 text-center text-body-regular text-text-secondary" data-fixture-surface={hub.active ? "plugin-hub" : "release-notes"}>
                <p className="text-headline-medium text-text-primary">{hub.active ? i18n.t("plugins.hub.title") : "版本更新"}</p>
                <p>演示占位：命令已执行，真实应用在这里显示对应的中心页签。</p>
              </section>
            ) : (
              <div className="flex min-h-0 min-w-0 flex-1 flex-col">
                <ChatConversation active={chat.active} engines={engines} workspaces={[workspace]}
                  startNewChat={chat.startNewChat} composerInputRef={composerRef} />
              </div>
            )}
          </div>
          <div className="flex shrink-0 items-center bg-[color:var(--color-tabstrip-bg)]">
            {!sidebarOpen && (
              <button type="button" aria-label={i18n.t("chat.expandSidebar")} title={i18n.t("chat.expandSidebar")}
                onClick={() => setSidebarOpen(true)}
                className="ml-2 flex size-7 shrink-0 items-center justify-center rounded-lg text-foreground-icon-secondary hover:bg-background-secondary-hover">
                <PanelLeftOpen className="size-4" aria-hidden />
              </button>
            )}
            <div className="min-w-0 flex-1">
              <SessionTabStrip
                tabs={tabs} activeKey={activeKey} onSelect={selectTab} onClose={closeTab}
                closeLabel={i18n.t("common.close")} onNew={() => chat.startNewChat(WORKSPACE_PATH, "codex")}
              />
            </div>
          </div>
        </div>
      </div>
      {/* Fixture-only controls, floated so the chat layout keeps its size. */}
      <div data-fixture-controls="" className="fixed top-12 right-2 z-50 flex max-w-[calc(100vw-1rem)] flex-col items-end gap-1">
        <div className="flex flex-wrap items-center justify-end gap-1 rounded-lg border border-border-button-default bg-background-primary-default/90 p-1 shadow-sm">
          <button type="button" className={fixtureButton} aria-expanded={controlsOpen}
            onClick={() => setControlsOpen((v) => !v)}>演示</button>
          {controlsOpen && <>
            <button type="button" className={fixtureButton} data-fixture="theme"
              onClick={() => setAppearance({ theme: dark ? "light" : "dark" })}>{dark ? "浅色" : "深色"}</button>
            <select aria-label="Preset" className={fixtureButton} data-fixture="preset" value={preset}
              onChange={(e) => setAppearance({ themePreset: e.target.value as ThemePreset })}>
              {THEME_PRESETS.map((p) => <option key={p} value={p}>{p}</option>)}
            </select>
            <button type="button" className={fixtureButton} data-fixture="running"
              onClick={() => setRunning(!(chat.active && chat.streamingByKey[keyOf(chat.active)]))}>运行中</button>
            <button type="button" className={fixtureButton} data-fixture="backdrop"
              onClick={() => { toggleBackdrop(); redraw((n) => n + 1); }}>背景</button>
            <button type="button" className={fixtureButton} aria-expanded={readoutOpen}
              onClick={() => setReadoutOpen((v) => !v)}>状态</button>
          </>}
        </div>
        {readoutOpen && controlsOpen && (
          <pre data-fixture-readout="" className="max-h-[50vh] max-w-[min(420px,90vw)] overflow-auto whitespace-pre-wrap rounded-lg border border-border-button-default bg-background-primary-default p-2 text-caption-1-regular text-text-secondary shadow-lg">
            {JSON.stringify(fixture.snapshot(), null, 2)}
          </pre>
        )}
      </div>
      <CommandPalette />
      <ShortcutsGuideModal />
      {location.pathname === "/settings" && <SettingsOverlay onClose={() => navigate("/")} />}
    </>
  );
}

function describe(element: Element | null): string {
  if (!element || element === document.body) return "body";
  const label = element.getAttribute("aria-label") ?? element.getAttribute("data-onboarding-target") ?? "";
  const editable = (element as HTMLElement).isContentEditable ? "[contenteditable]" : "";
  return `${element.tagName.toLowerCase()}${editable}${label ? `[${label}]` : ""}`;
}

const root = createRoot(document.getElementById("fixture")!);
if (params.has("productionShell")) {
  void import("@/features/chat/ChatPage").then(({ default: ChatPage }) => {
    // ChatPage is mounted directly in the fixture, without App's shortcut effect.
    window.addEventListener("pagehide", startShortcutRuntime(), { once: true });
    root.render(<HashRouter><ChatPage /></HashRouter>);
  });
} else {
  root.render(<HashRouter><Fixture /></HashRouter>);
}
