import type { HostLaunchChoices } from "./host-task-selection";
import type { EffortLevel } from "@/components/application/ai-chat/effort-levels";
import { writeStored } from "@/lib/storage";
import { pickAllowedEngineForWorkspace } from "@/lib/workspace-engine-access";
import {
  ENGINE_PREF_KEY,
  persistTabs,
  parseDraftSessionKey,
  sameTab,
  sessionKey,
  type ActiveSession,
} from "./persistence";
import {
  adoptedDraftKeys,
  moveRetryingFlag,
  moveStreamingFlag,
} from "./stream";
import { emitSessionActivated } from "@/features/plugins/runtime/events";
import { getConversationModeState } from "@/features/plugins/conversation/state";
import type { ChatStore } from "./types";
import type { StoreGet, StoreSet } from "./context";
import { useSidechatStore } from "@/features/sidechat/store";
import { hasComposerImageDraft } from "../components/use-composer-images";
import type { SessionMemoryCache } from "./session-memory-cache";

/**
 * Tab-strip actions: new/close/focus/move and the engine picker's pending-tab
 * retarget, plus the private helpers behind them (activateTab, removeTab, the
 * closed-tab reopen cache) which the other action groups reach through deps.
 */

export interface TabDeps {
  set: StoreSet;
  get: StoreGet;
  memoryCache?: Pick<SessionMemoryCache, "schedule" | "forget" | "touch">;
}

/** Shared check for whether a pending new-chat draft is free for a background
 *  host task to open or send into. Protects user focus, unsent text/image
 *  drafts (even when no pending tab is currently open), sidechats, conversation
 *  modes, and mismatched per-tab starting choices. */
export type BackgroundDraftBlockReason = `user-draft:${
  | "uninitialized" | "missing-tab" | "focused" | "text" | "images"
  | "streaming" | "loading" | "launching" | "messages" | "queue" | "retrying"
  | "sidechat" | "mode" | "provider" | "model" | "effort"}`;

/** The first blocking condition, without exposing draft content or acquiring a tab. */
export function backgroundDraftBlockReason(
  s: ChatStore,
  engine: string,
  workspacePath: string,
  launch?: HostLaunchChoices,
  options?: { requireOpenTab?: boolean; allowDraftLaunchingId?: string },
): BackgroundDraftBlockReason | null {
  if (!s.initialized) return "user-draft:uninitialized";
  const key = sessionKey(engine, null, workspacePath);
  const existing = s.openTabs.find((t) => sameTab(t, engine, null, workspacePath));
  if (options?.requireOpenTab && !existing) return "user-draft:missing-tab";
  const state = s.bySession?.[key];
  const sidechat = useSidechatStore.getState();
  const launching = state?.draftLaunching && state.draftLaunching !== options?.allowDraftLaunchingId;
  if (s.active && sameTab(s.active, engine, null, workspacePath)) return "user-draft:focused";
  if (s.drafts?.[key]?.trim()) return "user-draft:text";
  if (hasComposerImageDraft(key)) return "user-draft:images";
  if (state?.streaming) return "user-draft:streaming";
  if (state?.loading) return "user-draft:loading";
  if (launching) return "user-draft:launching";
  if (state?.messages?.length) return "user-draft:messages";
  if (state?.queue?.length) return "user-draft:queue";
  if (s.streamingByKey?.[key]) return "user-draft:streaming";
  if (s.retryingByKey?.[key]) return "user-draft:retrying";
  if (sidechat.btwBySession[key] || sidechat.sidechatBySession[key]) return "user-draft:sidechat";
  if (getConversationModeState().hasTabMode(key, workspacePath)) return "user-draft:mode";
  if (launch && (launch.providerId !== undefined || launch.defaultProvider !== undefined)) {
    const expectedProvider = launch.providerId ?? launch.defaultProvider ?? null;
    const retainedProvider = existing?.provider || state?.activeProvider || expectedProvider;
    if (retainedProvider !== expectedProvider) return "user-draft:provider";
  }
  if (existing) {
    if (launch?.model !== undefined && existing.model !== launch.model) return "user-draft:model";
    if (launch?.effort !== undefined && existing.effort !== launch.effort) return "user-draft:effort";
    if (launch?.providerId !== undefined && existing.provider !== launch.providerId) return "user-draft:provider";
  }
  return null;
}

export function isBackgroundDraftAvailable(
  ...args: Parameters<typeof backgroundDraftBlockReason>
): boolean {
  return backgroundDraftBlockReason(...args) === null;
}

/** Shared activation path for tab actions and lifecycle cleanup. */
export function activateChatTab({ set, get }: TabDeps, tab: ActiveSession | null) {
  if (!tab) {
    set({ active: null });
    persistTabs(get().openTabs, null);
    emitSessionActivated(null, null);
    return;
  }
  if (tab.sessionId) {
    void get().selectSession(tab.engine, tab.sessionId, tab.workspacePath);
  } else {
    adoptedDraftKeys.delete(sessionKey(tab.engine, null, tab.workspacePath));
    // A pending tab sends with its own engine, so the picker must follow it.
    const syncEngine = tab.engine !== get().activeEngine;
    if (syncEngine) writeStored(ENGINE_PREF_KEY, tab.engine);
    set(syncEngine ? { active: tab, activeEngine: tab.engine } : { active: tab });
    persistTabs(get().openTabs, tab);
    emitSessionActivated(tab.engine, null);
  }
}

/** Private tab helpers other action groups use (lifecycle closes tabs on
 * archive/delete, workspaces drop the reopen cache of a removed root). */
export interface TabHelpers {
  /** Activate a tab: existing sessions lazy-load via selectSession, pending chats just set. */
  activateTab: (tab: ActiveSession | null) => void;
  /** Stamp a per-tab composer override (model/effort) onto the active tab. */
  stampActiveTab: (patch: Partial<ActiveSession>) => void;
  /** Remove a tab; when it was active, fall back to its nearest neighbor. */
  removeTab: (
    engine: string,
    sessionId: string | null,
    workspacePath: string,
  ) => void;
  /** Drop a key from the closed-tab reopen cache (session deleted/archived). */
  forgetClosedTab: (key: string) => void;
  /** Drop reopen-cache entries for a removed workspace's dead keys. */
  forgetClosedTabs: (keys: Set<string>) => void;
}

export function createTabActions(
  deps: TabDeps,
): TabHelpers &
  Pick<
    ChatStore,
    "startNewChat" | "openBackgroundDraft" | "moveDraftToWorkspace" | "closeTab" | "focusTab" | "moveTab" | "setActiveEngine"
  > {
  const { set, get } = deps;

  /** Activate a tab: existing sessions lazy-load via selectSession, pending chats just set. */
  function activateTab(tab: ActiveSession | null) {
    activateChatTab(deps, tab);
  }

  /** Stamp a per-tab composer override (model/effort) onto the active tab, so
   * the picker follows each session across tab switches. Persists with the
   * tab list; no-op without an active tab. */
  function stampActiveTab(patch: Partial<ActiveSession>) {
    set((s) => {
      const current = s.active;
      if (!current) return {};
      const active: ActiveSession = { ...current, ...patch };
      const openTabs = s.openTabs.map((t) =>
        sameTab(t, current.engine, current.sessionId, current.workspacePath)
          ? active
          : t,
      );
      persistTabs(openTabs, active);
      return { openTabs, active };
    });
  }

  /** Remove a tab; when it was active, fall back to its nearest neighbor. */
  function removeTab(
    engine: string,
    sessionId: string | null,
    workspacePath: string,
  ) {
    if (getConversationModeState().isTabCloseBlocked(sessionKey(engine, sessionId, workspacePath), workspacePath)) return;
    const s = get();
    const idx = s.openTabs.findIndex((t) =>
      sameTab(t, engine, sessionId, workspacePath),
    );
    if (idx < 0) return;
    const openTabs = s.openTabs.filter((_, i) => i !== idx);
    const key = sessionKey(engine, sessionId, workspacePath);
    useSidechatStore.getState().dismissBtw(key);
    void useSidechatStore.getState().discardSidechat(key);
    set({ openTabs, ...(sessionId === null && s.bySession[key] ? {
      bySession: { ...s.bySession, [key]: { ...s.bySession[key], draftLaunching: undefined } },
    } : {}) });
    deps.memoryCache?.touch(key);
    deps.memoryCache?.schedule();
    if (s.active && sameTab(s.active, engine, sessionId, workspacePath)) {
      activateTab(openTabs[Math.min(idx, openTabs.length - 1)] ?? null);
    } else {
      persistTabs(openTabs, s.active);
    }
  }

  /** Drop a key from the closed-tab reopen cache (session deleted/archived). */
  function forgetClosedTab(key: string) {
    deps.memoryCache?.forget(key);
  }

  /** Drop reopen-cache entries for a removed workspace's dead keys. */
  function forgetClosedTabs(keys: Set<string>) {
    for (const key of keys) deps.memoryCache?.forget(key);
  }

  return {
    activateTab,
    stampActiveTab,
    removeTab,
    forgetClosedTab,
    forgetClosedTabs,

    startNewChat: (workspacePath, engine) => {
      // One pending chat per workspace+engine: re-focus it instead of
      // piling up empty "new" tabs.
      set((s) => {
        // Reveal the exact engine without migrating another pending draft.
        // If the preferred engine is restricted for this workspace, fall back
        // to an allowed engine without overwriting the user's global preference.
        const preferred = engine ?? s.activeEngine;
        const targetEngine = pickAllowedEngineForWorkspace(
          preferred,
          workspacePath,
          s.engines,
          s.workspaces,
          s.workspaceDeniedEngines,
        );
        const redirectedByRestriction = targetEngine !== preferred;
        const existing = s.openTabs.find(
          (t) =>
            t.sessionId === null &&
            t.engine === targetEngine &&
            t.workspacePath === workspacePath,
        );
        const tab: ActiveSession = existing ?? {
          engine: targetEngine,
          sessionId: null,
          workspacePath,
        };
        const openTabs = existing ? s.openTabs : [...s.openTabs, tab];
        persistTabs(openTabs, tab);
        if (!redirectedByRestriction && targetEngine !== s.activeEngine) {
          writeStored(ENGINE_PREF_KEY, targetEngine);
        }
        const key = sessionKey(tab.engine, null, workspacePath);
        adoptedDraftKeys.delete(key);
        return {
          openTabs,
          active: tab,
          activeEngine: redirectedByRestriction ? s.activeEngine : targetEngine,
        };
      });
    },

    openBackgroundDraft: (engine, workspacePath, launch) => {
      const s = get();
      if (!isBackgroundDraftAvailable(s, engine, workspacePath, launch)) return false;
      const key = sessionKey(engine, null, workspacePath);
      const existing = s.openTabs.find((t) => sameTab(t, engine, null, workspacePath));
      if (existing) {
        adoptedDraftKeys.delete(key);
        return true;
      }
      const tab: ActiveSession = {
        engine, sessionId: null, workspacePath,
        ...(launch?.model ? { model: launch.model } : {}),
        ...((launch?.providerId ?? launch?.defaultProvider) ? { provider: (launch?.providerId ?? launch?.defaultProvider)! } : {}),
        ...(launch?.effort ? { effort: launch.effort as EffortLevel } : {}),
      };
      const openTabs = [...s.openTabs, tab];
      adoptedDraftKeys.delete(key);
      persistTabs(openTabs, s.active);
      set({ openTabs });
      return true;
    },

    moveDraftToWorkspace: (engine, workspacePath, targetWorkspacePath, draft) => {
      const s = get();
      const oldKey = sessionKey(engine, null, workspacePath);
      const newKey = sessionKey(engine, null, targetWorkspacePath);
      const tab = s.openTabs.find((t) => sameTab(t, engine, null, workspacePath));
      const occupied = (key: string, path: string) => {
        const state = s.bySession[key];
        const sidechat = useSidechatStore.getState();
        return !!(s.streamingByKey[key] || s.retryingByKey[key] || state?.streaming
          || state?.loading || state?.draftLaunching || state?.messages.length
          || state?.subagentHistory.length || state?.queue.length || state?.liveLaunch
          || state?.codexRunId || state?.compaction || state?.handoff
          || sidechat.btwBySession[key] || sidechat.sidechatBySession[key]
          || hasComposerImageDraft(key)
          || getConversationModeState().hasTabMode(key, path)
          || getConversationModeState().isTabCloseBlocked(key, path));
      };
      if (!tab || occupied(oldKey, workspacePath)) return false;
      if (workspacePath === targetWorkspacePath) return true;
      const targetKeys = new Set([
        newKey, ...Object.keys(s.bySession), ...Object.keys(s.drafts),
        ...Object.keys(s.streamingByKey), ...Object.keys(s.retryingByKey),
        ...Object.keys(useSidechatStore.getState().btwBySession),
        ...Object.keys(useSidechatStore.getState().sidechatBySession),
        ...s.openTabs.map((t) => sessionKey(t.engine, t.sessionId, t.workspacePath)),
      ]);
      for (const targetKey of targetKeys) {
        if (parseDraftSessionKey(targetKey)?.workspacePath !== targetWorkspacePath) continue;
        if (s.drafts[targetKey]?.trim() || occupied(targetKey, targetWorkspacePath)) return false;
      }
      const moved = { ...tab, workspacePath: targetWorkspacePath };
      const openTabs = s.openTabs.filter((t) => !sameTab(t, engine, null, targetWorkspacePath))
        .map((t) => t === tab ? moved : t);
      const drafts = { ...s.drafts, [newKey]: draft };
      const bySession = { ...s.bySession };
      delete drafts[oldKey];
      delete bySession[newKey];
      if (bySession[oldKey]) bySession[newKey] = bySession[oldKey];
      delete bySession[oldKey];
      const active = s.active && sameTab(s.active, engine, null, workspacePath) ? moved : s.active;
      adoptedDraftKeys.delete(oldKey);
      adoptedDraftKeys.delete(newKey);
      persistTabs(openTabs, active);
      set({ openTabs, active, drafts, bySession });
      return true;
    },

    closeTab: (engine, sessionId, workspacePath) => {
      removeTab(engine, sessionId, workspacePath);
    },
    focusTab: (engine, sessionId, workspacePath) => {
      // Reuse the stored tab so its per-tab model/effort overrides apply.
      const stored = get().openTabs.find((t) =>
        sameTab(t, engine, sessionId, workspacePath),
      );
      activateTab(stored ?? { engine, sessionId, workspacePath });
    },
    moveTab: (engine, sessionId, workspacePath, toIndex) => {
      const s = get();
      const from = s.openTabs.findIndex((t) =>
        sameTab(t, engine, sessionId, workspacePath),
      );
      if (from < 0) return;
      const openTabs = [...s.openTabs];
      const [tab] = openTabs.splice(from, 1);
      openTabs.splice(Math.max(0, Math.min(toIndex, openTabs.length)), 0, tab);
      set({ openTabs });
      persistTabs(openTabs, s.active);
    },

    setActiveEngine: (engine) => {
      const current = get().active;
      if (current && getConversationModeState().isTabCloseBlocked(
        sessionKey(current.engine, current.sessionId, current.workspacePath), current.workspacePath,
      )) return;
      writeStored(ENGINE_PREF_KEY, engine);
      // Plugins follow the active engine through `session://activated`; the
      // picker is one of the ways it changes. Only the retarget below actually
      // changes what the active tab runs (a tab with a real session keeps its
      // own engine, and a first turn still in flight is left alone), so that
      // is exactly what gets announced.
      const before = get();
      const beforeActive = before.active;
      const retargets =
        !!beforeActive &&
        beforeActive.sessionId === null &&
        beforeActive.engine !== engine &&
        !before.bySession[
          sessionKey(beforeActive.engine, null, beforeActive.workspacePath)
        ]?.streaming && !before.bySession[
          sessionKey(beforeActive.engine, null, beforeActive.workspacePath)
        ]?.draftLaunching;
      set((s) => {
        const active = s.active;
        // A pending (never-sent) tab has no backend session yet, so it
        // follows the picker: retarget it to the newly selected engine.
        // Otherwise the chip shows the new CLI while sends still go to the
        // engine the tab was created with.
        if (!active || active.sessionId !== null || active.engine === engine) {
          return { activeEngine: engine };
        }
        const oldKey = sessionKey(active.engine, null, active.workspacePath);
        // First turn still in flight (native id not yet assigned): event
        // routing is keyed to the old engine, so leave the tab untouched.
        if (s.bySession[oldKey]?.streaming || s.bySession[oldKey]?.draftLaunching) return { activeEngine: engine };
        const newKey = sessionKey(engine, null, active.workspacePath);
        adoptedDraftKeys.delete(oldKey);
        adoptedDraftKeys.delete(newKey);
        const existing = s.openTabs.find(
          (t) =>
            !sameTab(
              t,
              active.engine,
              active.sessionId,
              active.workspacePath,
            ) &&
            t.sessionId === null &&
            t.engine === engine &&
            t.workspacePath === active.workspacePath,
        );
        // Carry unsent drafts / session state over to the new key.
        const bySession = { ...s.bySession };
        const drafts = { ...s.drafts };
        if (bySession[oldKey] && !bySession[newKey])
          bySession[newKey] = { ...bySession[oldKey], claudeUltracode: undefined };
        delete bySession[oldKey];
        if (drafts[oldKey] !== undefined) {
          if (!drafts[newKey]?.trim()) {
            drafts[newKey] = drafts[oldKey];
          } else if (drafts[oldKey].trim() && drafts[newKey] !== drafts[oldKey]) {
            drafts[newKey] = `${drafts[newKey].trim()}\n\n${drafts[oldKey]}`;
          }
        }
        delete drafts[oldKey];
        let openTabs: ActiveSession[];
        let nextActive: ActiveSession;
        if (existing) {
          // A pending tab for this engine+workspace already exists: fold
          // into it instead of stacking a duplicate.
          openTabs = s.openTabs.filter(
            (t) =>
              !sameTab(
                t,
                active.engine,
                active.sessionId,
                active.workspacePath,
              ),
          );
          nextActive = existing;
        } else {
          // Engine retarget: the old engine's model/effort overrides don't
          // apply to the new one — drop them so defaults resolve fresh.
          nextActive = {
            ...active,
            engine,
            model: undefined,
            effort: undefined,
            claudeUltracode: undefined,
            claudeHaikuAssist: undefined,
            provider: undefined,
          };
          openTabs = s.openTabs.map((t) =>
            sameTab(t, active.engine, active.sessionId, active.workspacePath)
              ? nextActive
              : t,
          );
        }
        persistTabs(openTabs, nextActive);
        return {
          activeEngine: engine,
          openTabs,
          active: nextActive,
          bySession,
          drafts,
          streamingByKey: moveStreamingFlag(s.streamingByKey, oldKey, newKey),
          retryingByKey: moveRetryingFlag(s.retryingByKey, oldKey, newKey),
        };
      });
      if (retargets) emitSessionActivated(engine, null);
    },
  };
}
