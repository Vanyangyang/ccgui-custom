import { memo, useCallback, useEffect, useMemo } from "react";
import { useTranslation } from "react-i18next";
import { useNavigate } from "react-router-dom";
import { useShallow } from "zustand/react/shallow";
import type { ComposerInputHandle } from "@/components/application/ai-chat/ai-chat-composer";
import { AddMenu } from "@/components/application/ai-chat/add-menu";
import { PermissionMenu } from "@/components/application/ai-chat/permission-menu";
import type { ComposerPermission } from "@/components/application/ai-chat/permission-menu";
import {
  CliMenu,
  type ClaudeUltracodeRun,
  type EffortLevel,
  type ModelOption,
} from "@/components/application/ai-chat/cli-menu";
import { useCursorModelPrefs } from "@/components/application/ai-chat/cursor-model-picker";
import { cursorContextTokens, matchCursorBase, type CursorCatalogError, type CursorModel } from "@/components/application/ai-chat/cursor-models";
import {
  effectivePermission,
  useChatStore,
  sessionKey,
  type ActiveSession,
  type QueuedMessage,
  type QueueMoveDirection,
} from "../store";

import { MessageTimeline } from "./MessageTimeline";
import { ConversationBackdrop } from "./ConversationBackdrop";
import { ConversationFooter } from "./ConversationFooter";
import { ClaudeHaikuAssistControl } from "./ClaudeHaikuAssistControl";
import { useComposerActions } from "./use-composer-actions";
import { filterEngineOptions, orderEngineOptions } from "./engine-options";
import { useCliNavOrder } from "@/lib/cli-nav-order";
import { ErrorBanner } from "./ErrorBanner";
import { localizeRunError } from "../run-error";
import { useBranchSwitcher } from "./use-branch-switcher";
import { useComposerImages } from "./use-composer-images";
import { useEngineModels } from "./use-engine-models";
import { useLeaderStore } from "@/features/leader/store";
import { findManagedBranch, isManagedCodexChild } from "./child-service-tier";
import { useTabModelDisplay } from "./use-tab-model-display";
import { resolveClaudeUltracode, resolveSessionModel, hasInlineTurnError } from "../store/stream";
import type { EngineInfo, Workspace } from "@/lib/ipc";
import type { OmpServiceTier } from "@/lib/omp-service-tier";
import type { CodexServiceTier } from "@/lib/codex-service-tier";
import { EmptyState } from "@/components/base/empty-state";
import { parseUsage } from "../usage";
import { rememberContextWindow, resolveContextMaxInfo } from "../context-window-memory";
import { useWorkspaceUIHooks, workspaceAllowedEngines } from "../workspace-ui-bridge";
import { deniedEnginesForWorkspacePath, normalizeEngineId } from "@/lib/workspace-engine-access";
import { ConversationModePane, ConversationModePicker } from "@/features/plugins/conversation/ConversationModeHost";
import { SessionScope } from "../split/session-scope";
import { usePlanReviewGateActive } from "./PlanReviewDock";
import { useConversationMode } from "@/features/plugins/conversation/use-conversation-mode";
import { SidechatPanel } from "@/features/sidechat/SidechatPanel";
import { SidechatToggle } from "@/features/sidechat/SidechatToggle";
import { ImageAnnotationTargetProvider } from "./image-annotation-target";
import ArrowRight from "lucide-react/dist/esm/icons/arrow-right";
import Loader2 from "lucide-react/dist/esm/icons/loader-2";
import { startHandoffFromSession, useHandoffStore } from "../session-cleanup";
import { cx } from "@/utils/cx";

/** Universal composer-toolbar `/handoff` trigger (all engines, all cache states)
 *  plus quick return chip when a background handoff draft is already active in
 *  this workspace. */
const HandoffToolbarButton = memo(function HandoffToolbarButton({
  active,
  sessionKey: key,
  streaming,
  hasQueued,
}: {
  active: ActiveSession | null;
  sessionKey: string;
  streaming: boolean;
  hasQueued: boolean;
}) {
  const { t } = useTranslation();
  const pending = useHandoffStore((s) =>
    active?.workspacePath ? s.byWorkspace[active.workspacePath] : undefined,
  );
  if (!active?.sessionId) return null;

  if (pending) {
    const compressing =
      pending.grokStatus === "running" || pending.queuedRerunPending === true;
    const failed = pending.mode === "grok" && pending.grokStatus === "error";
    const label = compressing
      ? t("chat.handoffReturnCompressing")
      : failed
        ? t("chat.handoffReturnFailed")
        : t("chat.handoffReturnDraft");
    return (
      <button
        type="button"
        data-testid="composer-handoff-pending-btn"
        title={label}
        onClick={() => {
          const targetEngine = pending.targetEngine ?? pending.sourceEngine;
          useChatStore.getState().focusTab(targetEngine, null, active.workspacePath);
        }}
        className={cx(
          "inline-flex shrink-0 cursor-pointer items-center gap-1 rounded-md px-1.5 py-0.5 text-caption-1-medium outline-none transition-colors duration-150 focus-visible:ring-2 focus-visible:ring-border-focus-ring",
          compressing || failed
            ? "bg-background-tertiary-warning text-text-warning-primary hover:opacity-90"
            : "bg-background-tertiary-default text-text-primary hover:bg-background-secondary-hover",
        )}
      >
        {compressing ? (
          <Loader2 className="size-3 animate-spin" aria-hidden />
        ) : (
          <ArrowRight className="size-3" aria-hidden />
        )}
        <span>{label}</span>
      </button>
    );
  }

  const disabled = streaming || hasQueued;
  const label = streaming
    ? t("chat.handoffWhileStreaming")
    : hasQueued
      ? t("chat.handoffHasPendingAction")
      : t("chat.handoffToolbarButtonTooltip");
  return (
    <button
      type="button"
      data-testid="composer-handoff-btn"
      aria-label={t("chat.handoffToolbarButton")}
      title={label}
      disabled={disabled}
      onClick={() => {
        if (disabled || !active.sessionId) return;
        const stateNow = useChatStore.getState();
        const meta = stateNow.sessions.find(
          (item) => item.engine === active.engine && item.sessionId === active.sessionId,
        );
        if (meta) {
          startHandoffFromSession(meta);
          return;
        }
        const sourceState = stateNow.bySession[key];
        const activeWorkflowWarning = Boolean(
          sourceState?.nativeTasks?.some(
            (task) => task.kind === "local_workflow" && (task.status === "running" || task.status === "paused"),
          ),
        );
        useHandoffStore.getState().startHandoff({
          workspacePath: active.workspacePath,
          sourceEngine: active.engine,
          sourceSessionId: active.sessionId,
          sourceTitle: active.sessionId.slice(0, 8),
          sourceState,
          archiveSourceOnSend: false,
          activeWorkflowWarning,
        });
      }}
      className="flex shrink-0 cursor-pointer items-center gap-1 rounded-md px-1.5 py-1 text-caption-1-medium text-text-tertiary outline-none transition-colors duration-150 hover:text-text-primary focus-visible:ring-2 focus-visible:ring-border-focus-ring disabled:cursor-not-allowed disabled:opacity-40"
    >
      <ArrowRight aria-hidden className="size-3.5" />
      <span className="max-sm:hidden">{t("chat.handoffToolbarButton")}</span>
    </button>
  );
});


const EMPTY_QUEUE: QueuedMessage[] = [];

/** Message list with its own bySession subscription: stream flushes swap the
 * messages array once per animation frame, and this boundary keeps that
 * high-frequency re-render from reaching the composer/status bar above. */
const SessionTimeline = memo(function SessionTimeline({
  engine,
  sessionKey: key,
  workspacePath,
  onLoadEarlier,
}: {
  engine: string;
  sessionKey: string;
  workspacePath: string;
  onLoadEarlier: () => void;
}) {
  const session = useChatStore((s) => s.bySession[key]);
  if (!session) return null;
  return (
    <MessageTimeline
      key={key}
      engine={engine}
      sessionIdentity={key}
      session={session}
      streaming={session.streaming}
      onLoadEarlier={onLoadEarlier}
      workspacePath={workspacePath}
    />
  );
});


/** Timeline (with the session error banner) for an open session, or the
 *  no-session placeholder. */
function ConversationBody({
  active,
  hasSession,
  sessionError,
  sessionKey: key,
  onDismissError,
  onLoadEarlier,
}: {
  active: ActiveSession | null;
  hasSession: boolean;
  sessionError: string | null;
  sessionKey: string;
  onDismissError: () => void;
  onLoadEarlier: () => void;
}) {
  const { t } = useTranslation();
  if (!active || !hasSession) {
    return <EmptyState className="text-body-medium">{t("chat.selectSession")}</EmptyState>;
  }
  return (
    <>
      {sessionError && (
        <ErrorBanner
          className="conversation-column mt-3"
          message={localizeRunError(sessionError, t)}
          onDismiss={onDismissError}
        />
      )}
      <SessionTimeline
        engine={active.engine}
        sessionKey={key}
        workspacePath={active.workspacePath}
        onLoadEarlier={onLoadEarlier}
      />
    </>
  );
}

/** Composer menu slots (add / CLI / permission) plus the all-engines-disabled
 * state, memoized so per-keystroke draft updates don't rebuild the menus. */
function useConversationMenus({
  engines,
  activeEngine,
  onPickFiles,
  onPickSkills,
  modelsByEngine,
  displayModels,
  displayEfforts,
  claudeUltracode,
  claudeUltracodeRun,
  channelsByEngine,
  displayProviders,
  ompServiceTier,
  codexServiceTier,
  allowCodexFast,
  permission,
  permissionEngine,
  permissionLocked,
  setActiveEngine,
  setPermission,
  setModel,
  setEffort,
  setClaudeUltracode,
  setProvider,
  setOmpServiceTier,
  setCodexServiceTier,
  refreshModels,
  loadingEngines,
  allowedEngines,
  deniedEngines,
  cursorModels,
  cursorCatalogError,
  menuScopeKey,
}: {
  engines: EngineInfo[];
  activeEngine: string;
  onPickFiles: () => void;
  /** "Skills" add-menu row: opens the composer's `/` command picker. */
  onPickSkills: () => void;
  modelsByEngine: Record<string, ModelOption[]>;
  displayModels: Record<string, string>;
  displayEfforts: Record<string, EffortLevel>;
  claudeUltracode: boolean;
  claudeUltracodeRun?: ClaudeUltracodeRun;
  channelsByEngine: Record<string, { id: string; label: string }[]>;
  displayProviders: Record<string, string>;
  ompServiceTier: OmpServiceTier;
  codexServiceTier: CodexServiceTier;
  allowCodexFast: boolean;
  permission: ComposerPermission;
  permissionEngine: string;
  permissionLocked: boolean;
  setActiveEngine: (engine: string) => void;
  setPermission: (permission: ComposerPermission) => void;
  setModel: (engine: string, model: string) => Promise<void>;
  setEffort: (engine: string, effort: EffortLevel) => Promise<void>;
  setClaudeUltracode: (enabled: boolean) => Promise<void>;
  setProvider: (engine: string, providerId: string) => Promise<void>;
  setOmpServiceTier: (tier: OmpServiceTier) => Promise<void>;
  setCodexServiceTier: (tier: CodexServiceTier) => Promise<void>;
  refreshModels: () => Promise<void>;
  loadingEngines: readonly string[];
  /** 接管工作区(桥返回非 null):仅列允许表内引擎(null = 不过滤)。 */
  allowedEngines: string[] | null;
  /** 工作区访问限制禁用的引擎集合。 */
  deniedEngines: ReadonlySet<string>;
  cursorModels?: CursorModel[];
  cursorCatalogError?: CursorCatalogError | null;
  menuScopeKey?: string;
}) {
  const { t } = useTranslation();
  const navigate = useNavigate();
  // Disabled-in-settings CLIs leave the picker entirely. 接管工作区下:
  // 列表只留桥给的允许表,可用态按列表内与否而不是本机 `command -v` ——
  // 否则本机没装的 CLI 在接管工作区里永远灰点。
  // 顺序跟随设置页 CLI 管理栏的拖拽排序(同一份 localStorage);设置页里
  // 拖动时这里通过 useCliNavOrder 的 change 事件同步更新。
  const cliNavOrder = useCliNavOrder();
  const cliOptions = useMemo(() => {
    const filtered = filterEngineOptions(engines, allowedEngines, t).filter(
      (opt) => !deniedEngines.has(normalizeEngineId(opt.id)),
    );
    return orderEngineOptions(filtered, cliNavOrder);
  }, [engines, allowedEngines, deniedEngines, t, cliNavOrder]);
  // Every CLI is switched off in settings: swap the picker for a placeholder
  // that deep-links to the CLI config page.
  const noEnabledEngines = engines.length > 0 && cliOptions.length === 0;
  const handleModelChange = useCallback(
    (engine: string, m: string) => void setModel(engine, m),
    [setModel],
  );
  const handleEffortChange = useCallback(
    (engine: string, level: EffortLevel) => void setEffort(engine, level),
    [setEffort],
  );
  const handleClaudeUltracodeChange = useCallback(
    (enabled: boolean) => void setClaudeUltracode(enabled),
    [setClaudeUltracode],
  );
  const handleChannelChange = useCallback(
    (engine: string, id: string) => void setProvider(engine, id),
    [setProvider],
  );


  // Files & folders works for every engine: non-image picks become @mentions
  // (plain text), and image picks on an engine without image input surface
  // the unsupported banner instead of being silently dropped — so the menu
  // stays enabled regardless of supportsImages.
  const addMenu = useMemo(
    () => <AddMenu onPickFiles={onPickFiles} onPickSkills={onPickSkills} />,
    [onPickFiles, onPickSkills],
  );
  const cliMenu = useMemo(
    () =>
      noEnabledEngines ? (
        <button
          type="button"
          onClick={() => navigate("/settings?page=cli:claude")}
          className="flex cursor-pointer items-center rounded-md px-1.5 py-1 text-body-2-medium whitespace-nowrap text-text-tertiary transition-colors duration-150 ease hover:text-text-primary"
        >
          {t("chat.noEngineEnabled")}
        </button>
      ) : (
        <CliMenu
          options={cliOptions}
          value={activeEngine}
          onChange={setActiveEngine}
          modelsByEngine={modelsByEngine}
          models={displayModels}
          onModelChange={handleModelChange}
          efforts={displayEfforts}
          onEffortChange={handleEffortChange}
          claudeUltracode={claudeUltracode}
          claudeUltracodeRun={claudeUltracodeRun}
          onClaudeUltracodeChange={handleClaudeUltracodeChange}
          channelsByEngine={channelsByEngine}
          selectedChannels={displayProviders}
          onChannelChange={handleChannelChange}
          ompServiceTier={ompServiceTier}
          onOmpServiceTierChange={setOmpServiceTier}
          allowCodexFast={allowCodexFast}
          codexServiceTier={codexServiceTier}
          onCodexServiceTierChange={setCodexServiceTier}
          onRefreshModels={refreshModels}
          loadingEngines={loadingEngines}
          cursorModels={cursorModels}
          cursorCatalogError={cursorCatalogError}
          menuScopeKey={menuScopeKey}
        />
      ),
    [
      noEnabledEngines,
      navigate,
      t,
      cliOptions,
      activeEngine,
      setActiveEngine,
      modelsByEngine,
      displayModels,
      handleModelChange,
      displayEfforts,
      handleEffortChange,
      claudeUltracode,
      claudeUltracodeRun,
      handleClaudeUltracodeChange,
      channelsByEngine,
      displayProviders,
      handleChannelChange,
      ompServiceTier,
      setOmpServiceTier,
      codexServiceTier,
      allowCodexFast,
      setCodexServiceTier,
      refreshModels,
      loadingEngines,
      cursorModels,
      cursorCatalogError,
      menuScopeKey,
    ],
  );
  const permissionMenu = useMemo(() => {
    const permissionEngineInfo = engines.find((engine) => engine.id === permissionEngine);
    return (
      <PermissionMenu
        engine={permissionEngine}
        value={effectivePermission(engines, permissionEngine, permission)}
        onChange={setPermission}
        supported={permissionEngineInfo?.permissions}
        supportsAutoReview={permissionEngineInfo?.supportsAutoReview}
        locked={permissionLocked}
      />
    );
  }, [engines, permissionEngine, permission, setPermission, permissionLocked]);

  return { addMenu, cliMenu, permissionMenu, noEnabledEngines };
}

/** Conversation column: timeline, message queue, composer, status bar. The
 * high-frequency session/draft subscriptions live here so streaming deltas
 * (one store write per animation frame) re-render only this subtree — never
 * the sidebar, tab strip, or side panel. */
export const ChatConversation = memo(function ChatConversation({
  active,
  engines,
  workspaces,
  startNewChat,
  composerInputRef,
}: {
  active: ActiveSession | null;
  engines: EngineInfo[];
  workspaces: Workspace[];
  startNewChat: (workspacePath: string) => void;
  composerInputRef: React.RefObject<ComposerInputHandle | null>;
}) {
  const { t, i18n } = useTranslation();
  const conversationMode = useConversationMode(active);
  // 互斥:计划等待中且 run 活跃时不得切入插件会话模式(会搁置原生等待点);
  // 插件模式激活时整个普通会话区(含计划 dock)本就不挂载。
  const planReviewGate = usePlanReviewGateActive();
  const key = active
    ? sessionKey(active.engine, active.sessionId, active.workspacePath)
    : "";
  // Key-scoped, LOW-frequency slices only: streaming flips at turn start/end,
  // queue/error/usage change on discrete actions. The per-flush messages
  // array is subscribed inside SessionTimeline so stream deltas re-render
  // only that subtree — never the composer, queue bar, or status bar here.
  const streaming = useChatStore((s) =>
    key ? !!(s.bySession[key]?.streaming || s.bySession[key]?.draftLaunching) : false,
  );
  const anySessionStreaming = useChatStore((s) => {
    for (const k in s.bySession) {
      if (s.bySession[k]?.streaming) return true;
    }
    return false;
  });
  const sessionError = useChatStore((s) => {
    if (!key) return null;
    const session = s.bySession[key];
    if (!session?.error) return null;
    if (hasInlineTurnError(session) && session.error === session.failedTurn?.error) {
      return null;
    }
    return session.error;
  });
  const dismissSessionError = useChatStore((s) => s.dismissSessionError);
  const queue = useChatStore((s) =>
    key ? (s.bySession[key]?.queue ?? EMPTY_QUEUE) : EMPTY_QUEUE,
  );
  const sessionUsage = useChatStore((s) =>
    key ? s.bySession[key]?.usage : undefined,
  );
  const throughput = useChatStore((s) => key ? s.bySession[key]?.throughput : undefined);
  const hasSession = useChatStore((s) => key in s.bySession);
  const sendShortcut = useChatStore((s) => s.sendShortcut);
  const claudeUltracode = useChatStore((s) =>
    active?.engine === "claude"
      ? resolveClaudeUltracode(active, s.bySession[key], s.defaultClaudeUltracode)
      : s.defaultClaudeUltracode,
  );
  const claudeUltracodeRun = useChatStore(useShallow((s): ClaudeUltracodeRun | undefined => {
    const session = s.bySession[key];
    if (active?.engine !== "claude" || !session?.streaming || session.interrupted || !session.nativeTaskRunId) return;
    const applied = session.claudeUltracodeApplied;
    return {
      launchRequested: session.liveLaunch?.claudeUltracode,
      applied: applied?.runId === session.nativeTaskRunId ? applied : undefined,
    };
  }));
  const haikuAssistMainModel = useChatStore((s) => active?.engine === "claude"
    ? resolveSessionModel(active, s.bySession[key], s.models.claude) : undefined);
  const runningHaikuAssist = useChatStore((s) => {
    const session = s.bySession[key];
    return active?.engine === "claude" && session?.streaming && session.liveLaunch
      ? session.liveLaunch.claudeHaikuAssist ?? false : undefined;
  });
  // Engine/effort/model prefs: low-frequency, grouped into one shallow watch.
  const { activeEngine, efforts, models, providers, ompServiceTier, codexServiceTier } = useChatStore(
    useShallow((s) => ({
      activeEngine: s.activeEngine,
      efforts: s.efforts,
      ompServiceTier: s.ompServiceTier,
      codexServiceTier: s.codexServiceTier,
      models: s.models,
      providers: s.providers,
    })),
  );
  const {
    setActiveEngine,
    setEffort,
    setClaudeUltracode,
    setOmpServiceTier,
    setCodexServiceTier,
    setModel,
    setProvider,
    pinModels,
    loadEarlier,
    removeQueued,
    moveQueued,
    sendQueuedNow,
    clearQueue,
  } = useChatStore(
    useShallow((s) => ({
      setActiveEngine: s.setActiveEngine,
      setEffort: s.setEffort,
      setClaudeUltracode: s.setClaudeUltracode,
      setOmpServiceTier: s.setOmpServiceTier,
      setCodexServiceTier: s.setCodexServiceTier,
      setModel: s.setModel,
      setProvider: s.setProvider,
      pinModels: s.pinModels,
      loadEarlier: s.loadEarlier,
      removeQueued: s.removeQueued,
      moveQueued: s.moveQueued,
      sendQueuedNow: s.sendQueuedNow,
      clearQueue: s.clearQueue,
    })),
  );
  const {
    branch,
    branches,
    branchRepoName,
    branchError,
    handleBranchSelect,
    dismissBranchError,
    reloadBranches,
  } = useBranchSwitcher(active);
  const defaultPermission = useChatStore((s) => s.permission);
  const setPermission = useChatStore((s) => s.setPermission);
  const permissionOverride = useChatStore((s) => s.bySession[key]?.permissionOverride);
  const { branchPermission, branchRunning } = useLeaderStore(useShallow(({ snapshot }) => {
    const branch = findManagedBranch(snapshot.branches, active);
    return {
      branchPermission: branch ? snapshot.branchPermissions?.[branch.id] : undefined,
      branchRunning: !!branch && (branch.state === "starting" || branch.state === "running"),
    };
  }));
  const runningPermission = useChatStore((s) => {
    const session = s.bySession[key];
    return session?.streaming ? session.liveLaunch?.permission : undefined;
  });
  const permissionLocked = branchPermission !== undefined && (streaming || branchRunning);
  const permission = permissionLocked
    ? runningPermission ?? branchPermission ?? permissionOverride ?? defaultPermission
    : permissionOverride ?? branchPermission ?? defaultPermission;
  const handlePermissionChange = useCallback((mode: ComposerPermission) => {
    setPermission(mode, branchPermission !== undefined ? key : undefined);
  }, [setPermission, branchPermission, key]);

  const {
    images,
    previews,
    imageError,
    removeImage,
    clearImages,
    captureImageSubmission,
    pasteImages,
    importImageFiles,
    dismissImageError,
  } = useComposerImages(key || undefined);

  const managedCodexChild = useLeaderStore((state) => isManagedCodexChild(state.snapshot.branches, active));
  const sessionCodexServiceTier = useChatStore((s) => (key ? s.bySession[key]?.codexServiceTier : undefined));
  const setSessionCodexServiceTier = useChatStore((s) => s.setSessionCodexServiceTier);
  const effectiveCodexServiceTier: CodexServiceTier = managedCodexChild
    ? (sessionCodexServiceTier ?? "default")
    : codexServiceTier;
  const handleCodexServiceTierChange = useCallback(
    async (tier: CodexServiceTier) => {
      if (managedCodexChild && active?.sessionId) {
        await setSessionCodexServiceTier(active.sessionId, active.workspacePath, tier);
        return;
      }
      await setCodexServiceTier(tier);
    },
    [managedCodexChild, active?.sessionId, active?.workspacePath, setSessionCodexServiceTier, setCodexServiceTier],
  );
  const allowCodexFast = true;

  const { displayModels, displayEfforts, displayProviders } = useTabModelDisplay({
    active,
    activeEngine,
    sessionKey: key,
    models,
    efforts,
    providers,
  });

  const {
    catalogs,
    modelsByEngine,
    channelsByEngine,
    cursorPickerModels,
    cursorCatalogError,
    refresh: refreshModels,
    pendingEngines,
  } = useEngineModels(engines, models, pinModels, displayProviders, active?.workspacePath);
  const loadingEngines = useMemo(
    () => Object.keys(pendingEngines),
    [pendingEngines],
  );

  const displayModel = displayModels[activeEngine];
  const cursorPrefs = useCursorModelPrefs();
  const cursorModel = activeEngine === "cursor" ? matchCursorBase(displayModel ?? "", cursorPickerModels) : undefined;
  // 【cursor模型】选中的 256K/500K/1M 是上下文刻度的分母；用量回报仍优先。
  const cursorWindow = cursorContextTokens(cursorModel, cursorModel ? cursorPrefs.params[cursorModel.id] : undefined);
  // Conversation-reported window (Codex token_count, Claude's modelUsage)
  // wins; a fresh session starts from the last window this engine+model was
  // seen reporting; the model catalog is the fallback for engines that never
  // report one, and the shared constant is the last resort.
  const { max: contextMax, known: contextMaxKnown } = resolveContextMaxInfo({
    usage: sessionUsage,
    engine: activeEngine,
    model: displayModel,
    catalogWindow: cursorWindow ?? (catalogs[activeEngine]?.models ?? []).find(
      (m) => m.id === displayModel,
    )?.contextWindow,
  });
  const observedWindow = parseUsage(sessionUsage)?.contextWindow;
  useEffect(() => {
    if (observedWindow) {
      rememberContextWindow(activeEngine, displayModel, observedWindow);
    }
  }, [observedWindow, activeEngine, displayModel]);

  const engineInfo = engines.find((e) => e.id === activeEngine);
  const supportsImages = engineInfo?.supportsImages ?? false;
  const annotationTarget = useMemo(
    () => (key ? { sessionKey: key, supportsImages, attachFiles: pasteImages } : null),
    [key, supportsImages, pasteImages],
  );

  const handleLoadEarlier = useCallback(
    () => void loadEarlier(key),
    [loadEarlier, key],
  );

  // 队列操作都按本栏的会话 key 发出：分屏后每格管自己的队列。
  const handleRemoveQueued = useCallback(
    (id: string) => removeQueued(id, key),
    [removeQueued, key],
  );
  const handleMoveQueued = useCallback(
    (id: string, direction: QueueMoveDirection) => moveQueued(id, direction, key),
    [moveQueued, key],
  );
  const handleSendQueuedNow = useCallback(
    (id: string) => void sendQueuedNow(id, key),
    [sendQueuedNow, key],
  );
  const handleClearQueue = useCallback(
    () => clearQueue(key),
    [clearQueue, key],
  );

  const {
    submit,
    queue: queueDraft,
    handleDraftChange,
    handleAddAttachments,
    handleDroppedPaths,
    handleStop,
    handlePickSkills,
  } = useComposerActions({
    active,
    sessionKey: key,
    streaming,
    images,
    clearImages,
    captureImageSubmission,
    importImageFiles,
    supportsImages,
    composerInputRef,
  });
  // 插件桥给出该工作区的引擎允许表(meta 形状留在插件侧,宿主不解释);
  // null = 非接管工作区,按本机探针展示。再叠加工作区级引擎访问限制。
  const uiHooks = useWorkspaceUIHooks();
  const workspaceDeniedEngines = useChatStore((s) => s.workspaceDeniedEngines);
  const allowedEngines = useMemo(
    () => workspaceAllowedEngines(active?.workspacePath),
    [uiHooks, active?.workspacePath],
  );
  const deniedEngines = useMemo(
    () => deniedEnginesForWorkspacePath(active?.workspacePath, workspaces, workspaceDeniedEngines),
    [active?.workspacePath, workspaces, workspaceDeniedEngines],
  );
  const { addMenu, cliMenu, permissionMenu, noEnabledEngines } =
    useConversationMenus({
      engines,
      activeEngine,
      allowedEngines,
      deniedEngines,
      modelsByEngine,
      onPickFiles: handleAddAttachments,
      onPickSkills: handlePickSkills,
      displayModels,
      displayEfforts,
      claudeUltracode,
      claudeUltracodeRun,
      channelsByEngine,
      displayProviders,
      ompServiceTier,
      codexServiceTier: effectiveCodexServiceTier,
      allowCodexFast,
      permission,
      permissionEngine: active?.engine ?? activeEngine,
      permissionLocked,
      setActiveEngine,
      setPermission: handlePermissionChange,
      setModel,
      setEffort,
      setClaudeUltracode,
      setProvider,
      setOmpServiceTier,
      setCodexServiceTier: handleCodexServiceTierChange,
      refreshModels,
      loadingEngines,
      cursorModels: cursorPickerModels,
      cursorCatalogError,
      menuScopeKey: key,
    });

  if (active && conversationMode.exitBlocked && !conversationMode.mode) {
    return <EmptyState className="text-body-medium">{t("plugins.conversationMode.recoveryRequired")}</EmptyState>;
  }

  if (active && conversationMode.mode) {
    return <ConversationModePane
      mode={conversationMode.mode}
      conversationId={conversationMode.conversationId}
      workspacePath={active.workspacePath}
      language={i18n.language}
      onExit={conversationMode.onExit}
    />;
  }

  return (
    <SessionScope session={active}>
      <ImageAnnotationTargetProvider value={annotationTarget}>
      <div className="flex min-h-0 min-w-0 flex-1 overflow-hidden max-md:flex-col">
        {/* 【拖放】整列都是落点：消息区和输入区都能把文件拖进当前对话。 */}
        <div data-conversation-file-drop="" className="conversation-layout relative isolate min-h-0 min-w-0 flex-1">
        <ConversationBackdrop throttled={anySessionStreaming} />
        <div data-conversation-body="" className="conversation-body flex min-h-0 min-w-0 flex-col">
          <ConversationBody
            active={active}
            hasSession={hasSession}
            sessionError={sessionError}
            sessionKey={key}
            onDismissError={() => dismissSessionError(key)}
            onLoadEarlier={handleLoadEarlier}
          />
        </div>

        <ConversationFooter
          active={active}
          workspaces={workspaces}
          queue={queue}
          onRemoveQueued={handleRemoveQueued}
          onMoveQueued={handleMoveQueued}
          onSendQueuedNow={handleSendQueuedNow}
          onClearQueued={handleClearQueue}
          imageError={imageError}
          branchError={branchError}
          onDismissImageError={dismissImageError}
          onDismissBranchError={dismissBranchError}
          images={images}
          previews={previews}
          onRemoveImage={removeImage}
          onDraftChange={handleDraftChange}
          onSubmit={submit}
          onQueue={active?.engine === "codex" && streaming ? queueDraft : undefined}
          sendShortcut={sendShortcut}
          onStop={handleStop}
          streaming={streaming}
          noEnabledEngines={noEnabledEngines}
          composerInputRef={composerInputRef}
          addMenu={addMenu}
          cliMenu={<>{cliMenu}{active?.engine === "claude" && (
            <ClaudeHaikuAssistControl enabled={active.claudeHaikuAssist === true} mainModel={haikuAssistMainModel} runningEnabled={runningHaikuAssist}
              onChange={(enabled) => useChatStore.getState().setClaudeHaikuAssist(enabled, active)} />
          )}<SidechatToggle active={active} /><HandoffToolbarButton active={active} sessionKey={key} streaming={streaming} hasQueued={queue.length > 0} /><ConversationModePicker disabled={!active || streaming || queue.length > 0 || planReviewGate} onSelect={conversationMode.onSelect} /></>}
          permissionMenu={permissionMenu}
          supportsImages={supportsImages}
          onPasteImages={pasteImages}
          onDropPaths={active ? handleDroppedPaths : undefined}
          onDropFiles={supportsImages ? pasteImages : undefined}
          sessionUsage={sessionUsage}
          throughput={throughput}
          contextMax={contextMax}
          contextMaxKnown={contextMaxKnown}
          model={displayModel}
          effort={displayEfforts[active?.engine ?? activeEngine]}
          claudeUltracode={claudeUltracode}
          providerId={displayProviders[activeEngine]}
          branch={branch}
          branches={branches}
          branchRepoName={branchRepoName}
          onBranchOpen={reloadBranches}
          onBranchSelect={handleBranchSelect}
          startNewChat={startNewChat}
        />

        </div>
        <SidechatPanel active={active} sessionKey={key} />
      </div>
      </ImageAnnotationTargetProvider>
    </SessionScope>
  );
});
