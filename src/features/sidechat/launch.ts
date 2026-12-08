import { cursorLaunchModel } from "@/components/application/ai-chat/cursor-models";
import type { Message } from "@/lib/ipc";
import { resolveSessionPermission } from "@/features/chat/store/permissions";
import type { ComposerPermission } from "@/components/application/ai-chat/permission-menu";
import { sessionKey as toSessionKey, useChatStore, type ActiveSession } from "@/features/chat/store";
import {
  resolveClaudeUltracode,
  resolveLiveSessionKey,
  resolveLiveSessionTab,
  resolveSessionEffort,
  resolveSessionModel,
  resolveSessionProvider,
} from "@/features/chat/store/stream";
import {
  getRegisteredLeaderBranches,
  isManagedCodexChild,
} from "@/features/chat/components/child-service-tier";
import { isPseudoProvider } from "@/features/settings/providers";

/** Parent settings inherited by a side run so forked `/btw` and `/sidechat`
 *  requests reproduce the parent session's exact prompt-cache prefix. */
export interface SideLaunchParams {
  sessionKey: string;
  engine: string;
  workspacePath: string;
  parentSessionId: string | null;
  parentMessages: Message[];
  model: string | null;
  effort: string | null;
  providerId: string | null;
  parentPermission: ComposerPermission;
  claudeUltracode?: boolean;
  codexServiceTierOverride?: string;
}

type ChatState = ReturnType<typeof useChatStore.getState>;

/** Resolve the live parent tab + launch settings from the current chat store.
 *  Returns null when there is no active parent session. */
export function resolveSideLaunch(
  active: ActiveSession | null,
  state: ChatState = useChatStore.getState(),
): SideLaunchParams | null {
  const liveActive = resolveLiveSessionTab(active, state.openTabs);
  if (!liveActive) return null;
  const liveKey = resolveLiveSessionKey(
    toSessionKey(liveActive.engine, liveActive.sessionId, liveActive.workspacePath),
    state.openTabs,
  );
  const sessionState = state.bySession[liveKey];
  const storedModel =
    resolveSessionModel(liveActive, sessionState, state.models[liveActive.engine]) || null;
  const model =
    liveActive.engine === "cursor" ? cursorLaunchModel(storedModel) : storedModel;
  const effort =
    resolveSessionEffort(
      liveActive,
      sessionState,
      state.efforts[liveActive.engine],
      state.models[liveActive.engine],
    ) ?? null;
  const providerId =
    resolveSessionProvider(liveActive, sessionState, state.providers[liveActive.engine]) ?? null;
  const claudeUltracode =
    liveActive.engine === "claude"
      ? resolveClaudeUltracode(liveActive, sessionState, state.defaultClaudeUltracode)
      : undefined;
  const managedCodexChild =
    liveActive.engine === "codex" &&
    !!liveActive.sessionId &&
    isManagedCodexChild(getRegisteredLeaderBranches(), liveActive);
  const codexServiceTierOverride = managedCodexChild
    ? (() => {
        const stored =
          sessionState?.codexServiceTier ??
          state.sessions?.find(
            (s) => s.engine === "codex" && s.sessionId === liveActive.sessionId,
          )?.codexServiceTier ??
          "default";
        return stored === "ultrafast" && providerId && !isPseudoProvider(providerId)
          ? "default"
          : stored;
      })()
    : undefined;
  return {
    sessionKey: liveKey,
    engine: liveActive.engine,
    workspacePath: liveActive.workspacePath,
    parentSessionId: liveActive.sessionId,
    parentMessages: sessionState?.messages ?? [],
    model,
    effort,
    providerId,
    parentPermission: resolveSessionPermission(state.engines, liveActive, state.permission),
    ...(claudeUltracode !== undefined ? { claudeUltracode } : {}),
    ...(codexServiceTierOverride !== undefined ? { codexServiceTierOverride } : {}),
  };
}
