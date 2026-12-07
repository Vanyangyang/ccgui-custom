import type { HostLaunchChoices } from "./host-task-selection";
import type { OmpServiceTier } from "@/lib/omp-service-tier";
import type { CodexServiceTier } from "@/lib/codex-service-tier";
import type {
  EngineInfo,
  PlanReview,
  PlanReviewDecision,
  SessionMeta,
  Workspace,
  WorkspaceGroup,
} from "@/lib/ipc";
import type { EffortLevel } from "@/components/application/ai-chat/cli-menu";
import type { ComposerPermission } from "@/components/application/ai-chat/permission-menu";
import type { ActiveSession } from "./persistence";
import type { QueueMoveDirection, SessionState } from "./stream";

/** Result of a plan-decision submit. `applied`/`conflict` come from the
 *  backend CAS (the returned record already replaced the local card);
 *  `error` keeps the card pending — a failure is never shown as approval. */
export type PlanReviewRespondResult =
  | { kind: "applied"; record: PlanReview }
  | { kind: "conflict"; record: PlanReview }
  | { kind: "error"; error: string };

/** Per-send options carried from the composer to the spawn request. */
export interface HostUserRowIdentity { runId: string; seq: number; ts: string | null; text: string; images?: string[] }
export interface SendOptions {
  /** Host-only exact committed-row correlation. No display text is written into
   * native messages. Persistence completes before the native delivery call. */
  hostUserRow?: (row: HostUserRowIdentity) => Promise<void>;
  /** Internal composer acceptance: user row is committed, before native launch. */
  onCommitted?: () => void;
  /** Replace a trailing failed user row atomically on retry instead of stacking a duplicate bubble. */
  replaceTrailingUserSeq?: number;
  /** 电脑操控: mount the app's computer-use driver (screenshot/input MCP
   *  server + virtual pointer overlay) for this turn. Engines that cannot
   *  mount it are refused before the send (see computer-use.ts). */
  computerUse?: boolean;
  /** Enqueue-time slash activation snapshot forwarded when draining the queue. */
  queuedSlash?: {
    slashActivation?: import("@/components/application/ai-chat/slash-activation").SlashActivation | null;
    queuedEngine?: string;
  };
  /** Host correlation only: frozen before sending an existing timeline.
   * Such sends reject busy targets and propagate spawn errors to the host
   * bridge after preserving the normal timeline's error handling. */
  requestedRunId?: string;
  /** Host task launch: with requestedRunId, the target may be an open pending
   * chat (first turn). Pre-spawn refusals throw HostChatBusyError. */
  hostNewChat?: true;
  /** Private first-turn state; never consumes a user-owned pending tab/draft. */
  hostIndependentDraft?: true;
  /** Frozen model/effort/provider choices from task acceptance so queue waits cannot
   * silently pick up later global default changes. */
  hostLaunch?: HostLaunchChoices;
  /** Re-resolve the accepted native selection after asynchronous preparation. */
  hostBeforeSend?: () => Promise<void>;
  onRunStarted?: (result: { runId: string; sessionId: string | null }) => void;
  /** Host-owned durable continuation queue. Never enters the ordinary composer
   * queue or retries after a lost native ACK. Called immediately before IPC. */
  hostContinuation?: {
    /** Trusted child-to-parent input may precede, but never consume, queued user rows. */
    priority?: true;
    beforeDelivery: (delivery: "turn" | "steer" | "live", runId: string) => Promise<void>;
    onReceived: (delivery: "turn" | "steer" | "live", runId: string) => void;
  };
}

/** Distinguishes a pre-spawn busy race from an ambiguous transport failure. */
export class HostChatBusyError extends Error {
  constructor(message = "Host chat target is busy") { super(message); }
}

export interface ChatStore {
  workspaces: Workspace[];
  sessions: SessionMeta[];
  /** Persisted archive identities mirrored from the backend. Engine events
   * consult this map so a late event cannot reinsert an archived row. */
  archivedSessionKeys: Record<string, true>;
  engines: EngineInfo[];
  active: ActiveSession | null;
  /** Open conversation tabs, in display order. Persisted in localStorage. */
  openTabs: ActiveSession[];
  activeEngine: string;
  /** Composer permission mode ("auto" | "manual" | "plan" | "bypass"),
   * persisted in localStorage; engines resolve unsupported modes to their
   * first supported one at send time (and the picker greys them out). */
  permission: ComposerPermission;
  /** Per-engine reasoning effort ("low" | … | "ultra"), persisted in app settings. */
  efforts: Record<string, EffortLevel>;
  defaultClaudeUltracode: boolean;
  ompServiceTier: OmpServiceTier;
  /** Codex Fast override; null preserves ~/.codex. */
  codexServiceTier: CodexServiceTier;
  /** Per-engine model override ("" = CLI/provider default), persisted in app settings. */
  models: Record<string, string>;
  /** Per-engine default channel (settings `current`). New chats and sessions
   *  that never recorded one fall back to this; spawn injects env, never
   *  writes the CLI's own config file. */
  providers: Record<string, string>;
  /** Max sessions listed per workspace in the sidebar, persisted in app settings. */
  threadLimit: number;
  /** Sidebar workspace groups, persisted in app settings. The assignment
   *  lives on each workspace (`Workspace.groupId`), same as the legacy app. */
  workspaceGroups: WorkspaceGroup[];
  /** Workspace id -> sidebar display alias, persisted in app settings;
   *  workspaces missing here show their folder name. */
  workspaceAliases: Record<string, string>;
  /** Ids of workspaces hidden into the sidebar's collapsible 已归档 section,
   *  persisted in app settings; records and sessions stay intact. */
  archivedWorkspaces: string[];
  /** Per-workspace denied engines (`workspaceId -> engineId[]`), persisted in app settings. */
  workspaceDeniedEngines: Record<string, string[]>;
  /** Composer send gesture ("enter" | "cmdEnter"), persisted in app settings. */
  sendShortcut: string;
  /** Thinking-process row behavior once its thinking settles: true = auto-fold
   *  (default), false = stay expanded until the user folds it. Persisted in
   *  app settings. */
  thinkingAutoCollapse: boolean;
  bySession: Record<string, SessionState>;
  /** Flat sessionKey -> streaming map, written only when a flag flips. The
   * tab strip and sidebar select this instead of scanning bySession on every
   * store write (streaming deltas would otherwise re-render them per frame). */
  streamingByKey: Record<string, true>;
  /** Flat sessionKey -> retrying flag, written only on retry start/stop.
   * Keeps the sidebar out of the per-token bySession update path. */
  retryingByKey: Record<string, true>;
  /** Sessions with activity the user has not opened yet (sidebar green dot),
   * keyed `${engine}/${sessionId}` like the sidebar thread id. In-memory only. */
  unseen: Record<string, boolean>;
  drafts: Record<string, string>;
  /** File-tree "+" click asking the active composer to insert an @path
   * mention; nonce re-fires for the same path. */
  pendingMention: { path: string; nonce: number } | null;
  /** Last failed store action (add/remove workspace, delete/pin/rename
   * session); surfaced as a dismissable banner in ChatPage. */
  actionError: string | null;
  initialized: boolean;

  init: () => Promise<void>;
  refreshSessions: () => Promise<void>;
  /** Re-read engines + sessions after CLI config changes (enable switch,
   * channel edits): refreshes the picker's enabled set and re-filters the
   * history list, migrating the engine pref off a disabled CLI. */
  refreshEngines: () => Promise<void>;
  refreshWorkspaces: () => Promise<void>;
  addWorkspace: (path: string, meta?: Record<string, unknown>) => Promise<void>;
  reorderWorkspaces: (ids: string[]) => Promise<void>;
  removeWorkspace: (id: string) => Promise<void>;
  selectSession: (
    engine: string,
    sessionId: string,
    workspacePath: string,
    options?: { background?: boolean; meta?: SessionMeta },
  ) => Promise<void>;
  closeTab: (
    engine: string,
    sessionId: string | null,
    workspacePath: string,
  ) => void;
  /** Activate an already-open tab without changing the tab list. */
  focusTab: (
    engine: string,
    sessionId: string | null,
    workspacePath: string,
  ) => void;
  /** Move an open tab to a new position (drag-reorder in the tab strip). */
  moveTab: (
    engine: string,
    sessionId: string | null,
    workspacePath: string,
    toIndex: number,
  ) => void;
  startNewChat: (workspacePath: string, engine?: string) => void;
  /** Host task launch: open a pending chat without activating it or touching
   *  composer drafts. Returns false when the user already holds that pending
   *  chat (focused, typed, launching or carrying different starting choices). */
  openBackgroundDraft: (
    engine: string,
    workspacePath: string,
    launch?: HostLaunchChoices,
  ) => boolean;
  /** Move an unused draft tab and its composer state; refuses occupied targets. */
  moveDraftToWorkspace: (engine: string, workspacePath: string, targetWorkspacePath: string, draft: string) => boolean;
  setActiveEngine: (engine: string) => void;
  setPermission: (permission: ComposerPermission, sessionKey?: string) => void;
  setEffort: (engine: string, effort: EffortLevel) => Promise<void>;
  setClaudeUltracode: (enabled: boolean) => Promise<void>;
  setClaudeHaikuAssist: (enabled: boolean, target?: ActiveSession) => void;
  setOmpServiceTier: (tier: OmpServiceTier) => Promise<void>;
  setCodexServiceTier: (tier: CodexServiceTier) => Promise<void>;
  setSessionCodexServiceTier: (sessionId: string, workspacePath: string, tier: CodexServiceTier) => Promise<void>;
  setModel: (engine: string, model: string) => Promise<void>;
  /** Session-scoped channel. An existing conversation keeps the pick; only a
   *  pending new-chat tab also updates the engine default for the next chat. */
  setProvider: (engine: string, providerId: string) => Promise<void>;
  /** Pin several engines' models at once (startup defaulting); one settings
   * write instead of one per engine. */
  /** persist=false keeps the update session-scoped (remote-catalog resets
   *  must not rewrite the persisted default for local workspaces). */
  pinModels: (updates: Record<string, string>, persist?: boolean) => Promise<void>;
  setThreadLimit: (limit: number) => void;
  /** Create a named sidebar group; throws on empty/duplicate names. */
  createWorkspaceGroup: (name: string) => Promise<WorkspaceGroup | null>;
  /** Rename a group; throws on empty/duplicate names. */
  renameWorkspaceGroup: (id: string, name: string) => Promise<boolean>;
  /** Persist a new sidebar group order (ids in display order). */
  reorderWorkspaceGroups: (orderedIds: string[]) => Promise<void>;
  /** Delete a group; its workspaces fall back to ungrouped. */
  deleteWorkspaceGroup: (id: string) => Promise<void>;
  /** Put a workspace into a group (null = ungrouped). */
  assignWorkspaceGroup: (
    workspaceId: string,
    groupId: string | null,
  ) => Promise<void>;
  /** Set (or clear, null/empty/name-equal) the sidebar alias of a workspace. */
  setWorkspaceAlias: (
    workspaceId: string,
    alias: string | null,
  ) => Promise<void>;
  /** Move a workspace into / out of the sidebar's archived section. */
  setWorkspaceArchived: (
    workspaceId: string,
    archived: boolean,
  ) => Promise<void>;
  /** Configure engines denied for a workspace (stealth isolation). */
  setWorkspaceDeniedEngines: (
    workspaceId: string,
    deniedEngines: string[],
  ) => Promise<void>;
  setSendShortcut: (shortcut: string) => void;
  setThinkingAutoCollapse: (autoCollapse: boolean) => void;
  setDraft: (key: string, text: string) => void;
  /** Ask the active composer to insert an @path mention at the caret. */
  requestMention: (path: string) => void;
  clearPendingMention: () => void;
  dismissActionError: () => void;
  /** Clear a session's turn/load error banner. */
  dismissSessionError: (key: string) => void;
  /** Clear an inline failed-turn notice anchored under a user message. */
  dismissTurnError: (key: string) => void;
  /** Surface a banner on a session without a send (e.g. a refused
   *  computer-use command); the composer keeps the user's draft. */
  setSessionError: (key: string, message: string) => void;
  loadEarlier: (key?: string) => Promise<void>;
  /** 发送。`target` 不传时发给当前激活会话；分屏里每格带上自己的会话。 */
  send: (
    prompt: string,
    images: string[],
    options?: SendOptions,
    target?: ActiveSession | null,
  ) => Promise<void>;
  /** Answer a permission-denial grant card: persist the directory grant
   * (accept) or mark the card declined. */
  respondToGrant: (key: string, seq: number, accept: boolean) => Promise<void>;
  /** Answer a pending AskUserQuestion card: send the picked labels (null =
   * skipped) to the parked CLI process via the control protocol. */
  respondToQuestion: (
    key: string,
    seq: number,
    answers: Record<string, string | string[]> | null,
  ) => Promise<void>;
  /** Submit a plan decision: optimistic `submitting`, then the backend CAS
   *  decides applied/conflict (expectedRevision stale = conflict, never a
   *  duplicate execution). Errors keep the revision open for a retry. */
  respondToPlanReview: (
    key: string,
    planId: string,
    expectedRevision: number,
    decision: PlanReviewDecision,
    feedback?: string,
  ) => Promise<PlanReviewRespondResult>;
  /** Reopen the approval dock for a deferred plan (its timeline card's
   *  「继续审批」), or clear the marker (null) once a decision lands. */
  resumePlanReview: (key: string, resume: string | null) => void;
  /** Re-send the session's last user message (grant card's one-click retry
   * after a directory grant takes effect on the next launch). */
  resendLastUser: (key: string) => Promise<void>;
  /** Enqueue a message while a turn streams (default: the active session). */
  queueMessage: (
    text: string,
    images: string[],
    options?: SendOptions,
    target?: ActiveSession | null,
  ) => void;
  /** A message typed while a turn is in flight (default: the active session).
   *  A Claude CLI that is idle with background tasks still running takes it at
   *  once, like the native CLI; every other state queues it as queueMessage
   *  does. */
  sendWhileBusy: (
    text: string,
    images: string[],
    options?: SendOptions,
    target?: ActiveSession | null,
  ) => Promise<void>;
  /** Prepare an exact saved conversation for its existing host inbox message.
   *  May request native Esc, but never sends, queues or focuses a message. */
  prepareImmediateFollowUp: (target: ActiveSession, expectedRunId: string | null) => Promise<void>;
  /** Drop a queued message (default: the active session). */
  removeQueued: (id: string, key?: string) => void;
  /** Move a queued message one row up or down in the queue card; directions
   *  are screen-relative, see `QueueMoveDirection`. */
  moveQueued: (id: string, direction: QueueMoveDirection, key?: string) => void;
  /** Send one queued message now: it takes the head of the queue, and a
   *  running turn is stopped so the send is not left behind it. */
  sendQueuedNow: (id: string, key?: string) => Promise<void>;
  /** Drop every queued message from a session (default: the active one). */
  clearQueue: (key?: string) => void;
  /** Stop the running turn (default: the active session). While a Claude run
   *  generates a reply and background tasks run, only the reply is interrupted
   *  and the tasks survive; otherwise the run and its tasks are killed. */
  interrupt: (target?: ActiveSession | null, hostPendingRunId?: string) => Promise<void>;
  archiveSession: (session: SessionMeta) => Promise<void>;
  restoreSession: (session: SessionMeta) => Promise<void>;
  deleteSession: (engine: string, sessionId: string, options?: { throwOnError?: boolean }) => Promise<void>;
  pinSession: (
    engine: string,
    sessionId: string,
    pinned: boolean,
  ) => Promise<void>;
  renameSession: (
    engine: string,
    sessionId: string,
    title: string,
  ) => Promise<void>;
  /** Send /compact to compress conversation context. */
  compactContext: (key?: string, instructions?: string) => Promise<void>;
  /** Re-fetch the latest token usage from session history for the current session. */
  refreshSessionUsage: (key?: string) => Promise<void>;
}
