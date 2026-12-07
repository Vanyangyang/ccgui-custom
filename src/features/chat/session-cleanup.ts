import type { CSSProperties } from "react";
import { create } from "zustand";
import i18n from "@/lib/i18n";
import { ipc, type SessionMeta, type HandoffCompressionSelection, type HandoffPreflightInfo } from "@/lib/ipc";
import { invoke } from "@/lib/transport";
import {
  nativeHandoffProgressAdvances,
  type HandoffProgressCallback,
  type NativeHandoffProgress,
} from "@/lib/handoff-progress";
import { registerRuntimeCheckpointParticipant, runtimeCheckpoint } from "@/lib/runtime-checkpoint";
import {
  EMPTY_SESSION,
  resolveLiveSessionKey,
  resolveSessionEffort,
  resolveSessionModel,
  resolveSessionProvider,
  type SessionState,
} from "./store/stream";
import type { GroupCleanupExpectation, LeaderIdentity, LeaderSnapshot } from "@/features/leader/types";
import { isLeaderGroupMember, parentWorkspacePath, sameIdentity } from "@/features/leader/types";
import { parseDraftSessionKey, persistTabs, sessionKey, type ActiveSession } from "./store/persistence";
import { useChatStore } from "./store";
import type { EffortLevel } from "@/components/application/ai-chat/cli-menu";
import {
  buildHandoffChildrenForSelection,
  discoverHandoffChildren,
  type HandoffChildCandidate,
  type HandoffChildrenDigest,
} from "./handoff-children";
import { formatHandoffError } from "./handoff-error";
import {
  hasExplicitHandoffPreferences,
  isHandoffCompressionModel,
  isHandoffCompressionSelection,
  legacyHandoffSelection,
  readHandoffCompressionPreferences,
  recommendHandoffCompressionSelection,
  registerHandoffResendInterceptor,
  registerPendingHandoffTabGuard,
  saveHandoffCompressionPreferences,
} from "./handoff-preferences";
import { getSessionCacheHeat, getPromptCacheHeatRatio, promptCacheForEngine, type CacheHeat } from "./prompt-cache";
export { getSessionCacheHeat, type CacheHeat };

/** Idle threshold (12 hours) for recommending a settled session in batch cleanup. */
export const CLEANUP_IDLE_RECOMMEND_MS = 12 * 60 * 60 * 1000;

/**
 * Inline CSS color-mix styles for a given heat ratio [0, 1] (scarlet red ⇄ cool gray):
 * - Text/foreground blends `--color-text-error-primary` with `--color-text-tertiary`
 * - Chip background blends `--color-background-tertiary-error` with `--color-background-tertiary-default`
 * - Ring stroke blends `--color-text-error-primary` with `--color-foreground-icon-tertiary`
 */
export function cacheHeatTextColor(ratio: number): string {
  const pct = Math.round(Math.max(0, Math.min(1, ratio)) * 100);
  if (pct <= 0) return "var(--color-text-tertiary)";
  if (pct >= 100) return "var(--color-text-error-primary)";
  return `color-mix(in oklab, var(--color-text-error-primary) ${pct}%, var(--color-text-tertiary))`;
}

export function cacheHeatChipStyle(ratio: number): CSSProperties {
  const pct = Math.round(Math.max(0, Math.min(1, ratio)) * 100);
  if (pct <= 0) {
    return {
      color: "var(--color-text-tertiary)",
      backgroundColor: "var(--color-background-tertiary-default)",
    };
  }
  if (pct >= 100) {
    return {
      color: "var(--color-text-error-primary)",
      backgroundColor: "var(--color-background-tertiary-error)",
    };
  }
  return {
    color: `color-mix(in oklab, var(--color-text-error-primary) ${pct}%, var(--color-text-tertiary))`,
    backgroundColor: `color-mix(in oklab, var(--color-background-tertiary-error) ${pct}%, var(--color-background-tertiary-default))`,
  };
}

export function cacheHeatRingStroke(ratio: number): string {
  const pct = Math.round(Math.max(0, Math.min(1, ratio)) * 100);
  if (pct <= 0) return "var(--color-foreground-icon-tertiary)";
  if (pct >= 100) return "var(--color-text-error-primary)";
  return `color-mix(in oklab, var(--color-text-error-primary) ${pct}%, var(--color-foreground-icon-tertiary))`;
}

export type SessionCleanupCategory = "recommend" | "attention" | "protected";

export type SessionCleanupReason =
  | "settled_idle"
  | "settled_recent"
  | "unknown_activity"
  | "running"
  | "awaiting_confirm"
  | "last_error"
  | "unsent_draft"
  | "unseen"
  | "pinned"
  | "leader_group_idle"
  | "leader_group_recent"
  | "leader_group"
  | "leader_child_idle"
  | "leader_child_recent"
  | "leader_child";

export interface SessionCleanupItem {
  key: string;
  session: SessionMeta;
  category: SessionCleanupCategory;
  reason: SessionCleanupReason;
  heat: CacheHeat;
  heatRatio: number;
  idleMs: number | null;
  /** Whether the row can be toggled in the batch selection. Running/Leader rows are locked. */
  selectable: boolean;
  /** Pre-selected when opening the cleanup dialog. */
  defaultSelected: boolean;
  /** A root row representing a whole task group, or an expired child row
   * representing its own subtree (`parent` and `branchId` are then set). */
  group?: {
    root: LeaderIdentity; memberCount: number; lastActivityAt: number; signature: string; expected: GroupCleanupExpectation;
    parent?: LeaderIdentity; branchId?: string;
  };
  /** Direct parent of a managed child row, used for task management links. */
  managedParent?: LeaderIdentity;
}

export function classifySessionForCleanup({
  session,
  state,
  streaming,
  unseen,
  draftText,
  leaderSnapshot,
  now = Date.now(),
}: {
  session: SessionMeta;
  state?: SessionState;
  streaming?: boolean;
  unseen?: boolean;
  draftText?: string;
  leaderSnapshot?: LeaderSnapshot;
  now?: number;
}): SessionCleanupItem {
  const key = sessionKey(session.engine, session.sessionId, session.workspacePath);
  const isRunning = Boolean(streaming || state?.streaming || state?.loading || state?.draftLaunching || state?.queue.length);
  const heat = getSessionCacheHeat(promptCacheForEngine(session.engine, session.promptCache), now);
  const heatRatio = getPromptCacheHeatRatio(promptCacheForEngine(session.engine, session.promptCache), session.updatedAt, isRunning, now, session.engine);
  const idleMs =
    typeof session.updatedAt === "number" && Number.isFinite(session.updatedAt) && session.updatedAt > 0
      ? Math.max(0, now - session.updatedAt)
      : null;

  const isLeaderMember = !!leaderSnapshot && isLeaderGroupMember(leaderSnapshot, session);

  if (isLeaderMember) {
    const ownBranch = leaderSnapshot.branches.find((branch) => branch.state !== "reclaimed" && branch.sessionId !== null
      && sameIdentity({ engine: branch.engine, sessionId: branch.sessionId, workspacePath: branch.workspacePath }, session));
    return {
      key,
      session,
      category: "protected",
      reason: ownBranch ? "leader_child" : "leader_group",
      heat,
      heatRatio,
      idleMs,
      selectable: false,
      defaultSelected: false,
      ...(ownBranch ? { managedParent: {
        engine: ownBranch.parentEngine, sessionId: ownBranch.parentSessionId, workspacePath: parentWorkspacePath(ownBranch),
      } } : {}),
    };
  }

  if (isRunning) {
    return {
      key,
      session,
      category: "attention",
      reason: "running",
      heat,
      heatRatio,
      idleMs,
      selectable: false,
      defaultSelected: false,
    };
  }

  if (session.pinned) {
    return {
      key,
      session,
      category: "protected",
      reason: "pinned",
      heat,
      heatRatio,
      idleMs,
      selectable: true,
      defaultSelected: false,
    };
  }

  const awaitingConfirm = Boolean(
    state?.messages.some(
      (m) =>
        m.question?.status === "pending" ||
        m.grant?.status === "pending" ||
        ["awaiting_review", "deferred", "submitting"].includes(m.planReview?.status ?? ""),
    ),
  );
  if (awaitingConfirm) {
    return {
      key,
      session,
      category: "attention",
      reason: "awaiting_confirm",
      heat,
      heatRatio,
      idleMs,
      selectable: true,
      defaultSelected: false,
    };
  }

  if (state?.error) {
    return {
      key,
      session,
      category: "attention",
      reason: "last_error",
      heat,
      heatRatio,
      idleMs,
      selectable: true,
      defaultSelected: false,
    };
  }

  if (draftText && draftText.trim().length > 0) {
    return {
      key,
      session,
      category: "attention",
      reason: "unsent_draft",
      heat,
      heatRatio,
      idleMs,
      selectable: true,
      defaultSelected: false,
    };
  }

  if (unseen) {
    return {
      key,
      session,
      category: "attention",
      reason: "unseen",
      heat,
      heatRatio,
      idleMs,
      selectable: true,
      defaultSelected: false,
    };
  }

  if (idleMs === null) {
    return {
      key,
      session,
      category: "attention",
      reason: "unknown_activity",
      heat,
      heatRatio,
      idleMs,
      selectable: true,
      defaultSelected: false,
    };
  }

  const isLongIdle = idleMs >= CLEANUP_IDLE_RECOMMEND_MS;
  return {
    key,
    session,
    category: "recommend",
    reason: isLongIdle ? "settled_idle" : "settled_recent",
    heat,
    heatRatio,
    idleMs,
    selectable: true,
    defaultSelected: isLongIdle,
  };
}

const WRITE_TOOL_RE = /^(?:edit|write|multiedit|notebookedit|replace_file_content|multi_replace_file_content|write_to_file|apply_patch|create_file|str_replace_editor)$/i;

/**
 * Extract recently modified (or touched) files from the session's tool trajectory,
 * inspired by Amp /handoff and Aider trajectory folding (zero-token local pass).
 */
function extractTouchedFiles(state?: SessionState, limit = 6): string[] {
  const messages = state?.messages ?? [];
  const written: string[] = [];
  const touched: string[] = [];
  for (let i = messages.length - 1; i >= 0; i--) {
    const msg = messages[i];
    if (msg.role !== "tool") continue;
    const rawPath = typeof msg.path === "string" ? msg.path.trim() : "";
    if (!rawPath) continue;
    const toolName = (msg.text || "").trim();
    if (WRITE_TOOL_RE.test(toolName)) {
      if (!written.includes(rawPath)) written.push(rawPath);
    } else if (!touched.includes(rawPath)) {
      touched.push(rawPath);
    }
    if (written.length >= limit) break;
  }
  const merged = [...written];
  if (merged.length === 0) {
    for (const p of touched) {
      if (merged.length >= Math.min(3, limit)) break;
      merged.push(p);
    }
  }
  return merged.slice(0, limit);
}

/**
 * Markdown-aware conclusion pruning: collapses multi-line fenced code blocks
 * and selects complete trailing blocks/lines up to `maxChars` so code fences
 * and list items are never sliced in half.
 */
function extractMarkdownConclusion(raw: string, maxChars = 600): string {
  const trimmed = raw.trim();
  if (!trimmed) return "";
  if (trimmed.length <= maxChars) return trimmed;

  // Collapse long fenced code blocks (> 6 lines) into a compact 1-line summary
  const folded = trimmed.replace(/```([^\n]*)\n([\s\S]*?)```/g, (full, lang: string, body: string) => {
    const lines = body.trimEnd().split(/\r?\n/);
    if (lines.length <= 6) return full;
    const tag = lang.trim() || "code";
    return `\`[${tag}: ${lines.length} lines]\``;
  });

  if (folded.length <= maxChars) return folded;

  const paragraphs = folded.split(/\n{2,}/);
  const picked: string[] = [];
  let total = 0;
  for (let i = paragraphs.length - 1; i >= 0; i--) {
    const p = paragraphs[i].trim();
    if (!p) continue;
    const added = picked.length === 0 ? p.length : p.length + 2;
    if (total + added > maxChars && picked.length > 0) break;
    if (picked.length === 0 && p.length > maxChars) {
      const lines = p.split(/\r?\n/);
      const tailLines: string[] = [];
      let lineLen = 0;
      for (let j = lines.length - 1; j >= 0; j--) {
        const line = lines[j];
        const nextLen = tailLines.length === 0 ? line.length : line.length + 1;
        if (lineLen + nextLen > maxChars && tailLines.length > 0) break;
        tailLines.unshift(line);
        lineLen += nextLen;
      }
      const joined = tailLines.join("\n").trim();
      picked.unshift(joined.length <= maxChars ? joined : joined.slice(-maxChars).trim());
      break;
    }
    picked.unshift(p);
    total += added;
  }
  return picked.join("\n\n").trim();
}

export type HandoffCompressionMode = "grok" | "local" | "detailed";
export type HandoffGrokStatus = "idle" | "running" | "done" | "error" | "stale";

export const HANDOFF_SECTION_HEADINGS: Record<HandoffCompressionMode, string> = {
  grok: "上一会话交接摘要（模型提炼）：",
  local: "上一会话最后结论摘要：",
  detailed: "上一会话多轮对话摘录：",
};

export const HANDOFF_SECTION_HEADINGS_EN: Record<HandoffCompressionMode, string> = {
  grok: "Previous session handoff summary (model-distilled):",
  local: "Previous session latest conclusion:",
  detailed: "Previous session multi-turn excerpt:",
};

function isEnglishLocale(): boolean {
  return (i18n.language || "").toLowerCase().startsWith("en");
}

function handoffLocale(): "zh" | "en" {
  return isEnglishLocale() ? "en" : "zh";
}

function isEnglishDraftText(draft: string): boolean {
  return /(?:^|\n)Continuing from previous session "/.test(draft);
}

function sectionHeadingFor(mode: HandoffCompressionMode, english = isEnglishLocale()): string {
  return english ? HANDOFF_SECTION_HEADINGS_EN[mode] : HANDOFF_SECTION_HEADINGS[mode];
}

const ALL_HANDOFF_SECTION_HEADINGS: readonly string[] = [
  ...Object.values(HANDOFF_SECTION_HEADINGS),
  ...Object.values(HANDOFF_SECTION_HEADINGS_EN),
  "上一会话交接摘要（Grok 4.7 提炼）：",
];

const WORKFLOW_RECOVERY_RE = /<recovery>[\s\S]*?<\/recovery>/gi;
const TASK_NOTIFICATION_RE = /<task-notification>([\s\S]*?)<\/task-notification>/i;

/**
 * Strip same-session-only Claude workflow `<recovery>` instructions and unwrap
 * `<task-notification>` frames so workflow results are labelled distinctly
 * instead of being misattributed as human user turns.
 */
function sanitizeHandoffMessage(
  role: "user" | "assistant",
  rawText: string,
): { kind: "user" | "assistant" | "workflow"; text: string } {
  const withoutRecovery = rawText.replace(WORKFLOW_RECOVERY_RE, "").trim();
  if (role === "user" && TASK_NOTIFICATION_RE.test(withoutRecovery)) {
    const body = TASK_NOTIFICATION_RE.exec(withoutRecovery)?.[1] ?? withoutRecovery;
    const tagValue = (tag: string) =>
      new RegExp(`<${tag}>([\\s\\S]*?)<\\/${tag}>`, "i").exec(body)?.[1]?.trim() ?? "";
    const status = tagValue("status");
    const summary = tagValue("summary");
    const result = tagValue("result");
    const parts = [status ? `[status=${status}]` : "", summary, result].filter(Boolean);
    const cleaned = parts.length > 0
      ? parts.join("\n")
      : body.replace(/<\/?[a-z0-9_-]+>/gi, " ").replace(/\s+/g, " ").trim();
    return { kind: "workflow", text: cleaned };
  }
  return { kind: role, text: withoutRecovery };
}

const TRANSIENT_CLI_LIMIT_BANNER_RE =
  /^(?:>\s*)?(?:you['’]ve hit your (?:\d+-hour|weekly|daily|usage|rate) limit\b|claude ai usage limit reached\b|hit your (?:\d+-hour|usage) limit\b|rate limit reached\b)/i;

function isTransientCliLimitBanner(text: string): boolean {
  const trimmed = text.trim();
  if (!trimmed || trimmed.length > 280) return false;
  return TRANSIENT_CLI_LIMIT_BANNER_RE.test(trimmed);
}

function extractLastAssistantConclusion(state?: SessionState, maxChars = 600): string {
  const assistantMessages = [...(state?.messages ?? [])]
    .reverse()
    .filter((m) => m.role === "assistant" && m.text.trim().length > 0);
  const lastAssistant =
    assistantMessages.find((m) => !isTransientCliLimitBanner(m.text)) ?? assistantMessages[0];
  return lastAssistant ? extractMarkdownConclusion(lastAssistant.text.replace(WORKFLOW_RECOVERY_RE, ""), maxChars) : "";
}

/**
 * Build a multi-turn Markdown Q&A digest for the `detailed` handoff mode.
 */
export function buildDetailedHandoffSummary(state?: SessionState, maxTurns = 6): string {
  const messages = state?.messages ?? [];
  const hasRealAssistantReply = messages.some(
    (msg) => msg.role === "assistant" && msg.text.trim().length > 0 && !isTransientCliLimitBanner(msg.text),
  );
  const turns: { kind: "user" | "assistant" | "workflow"; text: string }[] = [];

  for (const msg of messages) {
    if (msg.role !== "user" && msg.role !== "assistant") continue;
    const raw = (msg.text || "").trim();
    if (!raw) continue;
    if (msg.role === "assistant" && hasRealAssistantReply && isTransientCliLimitBanner(raw)) {
      continue;
    }
    const sanitized = sanitizeHandoffMessage(msg.role, raw);
    if (!sanitized.text) continue;
    const maxLen = sanitized.kind === "user" ? 320 : 520;
    const compact = extractMarkdownConclusion(sanitized.text, maxLen);
    if (!compact) continue;
    if (turns.length > 0 && turns[turns.length - 1].kind === sanitized.kind && sanitized.kind === "assistant") {
      turns[turns.length - 1].text = compact;
    } else {
      turns.push({ kind: sanitized.kind, text: compact });
    }
  }

  const recent = turns.slice(-maxTurns);
  if (recent.length === 0) return "";
  const english = isEnglishLocale();
  return recent
    .map((turn) => {
      const label =
        turn.kind === "workflow"
          ? english ? "Workflow Result" : "工作流结果"
          : turn.kind === "user"
            ? english ? "User" : "用户"
            : "AI";
      return english ? `**[${label}]**: ${turn.text}` : `**[${label}]**：${turn.text}`;
    })
    .join("\n\n")
    .slice(0, 2400);
}

/**
 * Build a handoff draft for starting a fresh conversation in the same workspace.
 * Supports 3 compression modes:
 * - `grok`: Selected-model summary when available, falling back to local conclusion while in flight
 * - `local`: Zero-token touched files + last assistant conclusion
 * - `detailed`: Zero-token touched files + multi-turn Q&A trajectory digest
 */
export function buildSessionHandoffDraft({
  title,
  engine,
  sessionId,
  state,
  nextTask,
  mode = "local",
  grokSummary,
}: {
  title: string;
  engine: string;
  sessionId: string;
  state?: SessionState;
  nextTask?: string;
  mode?: HandoffCompressionMode;
  grokSummary?: string | null;
}): string {
  const english = isEnglishLocale();
  const localExcerpt = extractLastAssistantConclusion(state, 600);
  const detailedExcerpt = mode === "detailed" ? buildDetailedHandoffSummary(state, 6) : "";
  const touchedFiles = extractTouchedFiles(state);

  const lines = [
    english
      ? `Continuing from previous session "${title}" (${engine}/${sessionId.slice(0, 8)}):`
      : `承接上一会话「${title}」（${engine}/${sessionId.slice(0, 8)}）：`,
  ];
  if (touchedFiles.length > 0) {
    lines.push(
      english
        ? `Touched files: ${touchedFiles.map((f) => `\`${f}\``).join(", ")}`
        : `涉及文件：${touchedFiles.map((f) => `\`${f}\``).join("、")}`,
    );
  }

  let heading = sectionHeadingFor("local", english);
  let body = localExcerpt;
  if (mode === "grok" && grokSummary && grokSummary.trim()) {
    heading = sectionHeadingFor("grok", english);
    body = grokSummary.trim();
  } else if (mode === "detailed" && (detailedExcerpt || localExcerpt)) {
    heading = sectionHeadingFor("detailed", english);
    body = detailedExcerpt || localExcerpt;
  }

  if (body) {
    lines.push("", heading, `> ${body.replace(/\r?\n/g, "\n> ")}`);
  }
  const trailing = nextTask?.trim();
  if (english) {
    lines.push("", trailing ? `Next task: ${trailing}` : "Next task: ");
  } else {
    lines.push("", trailing ? `接下来请继续：${trailing}` : "接下来请继续：");
  }
  return lines.join("\n");
}

/**
 * Build a compact multi-turn trajectory excerpt from a session's in-memory messages
 * for background Cursor CLI distillation with the independent compression model.
 */
export function buildSessionHandoffExcerpt(state?: SessionState, maxTurns = 8): string {
  const messages = state?.messages ?? [];
  const touched = extractTouchedFiles(state, 8);
  const turns: { kind: "user" | "assistant" | "workflow"; text: string }[] = [];

  for (const msg of messages) {
    if (msg.role !== "user" && msg.role !== "assistant") continue;
    const raw = (msg.text || "").trim();
    if (!raw) continue;
    const sanitized = sanitizeHandoffMessage(msg.role, raw);
    if (!sanitized.text) continue;
    const compact = extractMarkdownConclusion(sanitized.text, 650);
    if (!compact) continue;
    if (turns.length > 0 && turns[turns.length - 1].kind === sanitized.kind && sanitized.kind === "assistant") {
      turns[turns.length - 1].text = compact;
    } else {
      turns.push({ kind: sanitized.kind, text: compact });
    }
  }

  const recent = turns.slice(-maxTurns);
  const english = isEnglishLocale();
  const parts: string[] = [];
  if (touched.length > 0) {
    parts.push(english ? `Touched files: ${touched.join(", ")}` : `涉及文件：${touched.join(", ")}`);
  }
  for (const turn of recent) {
    const label =
      turn.kind === "workflow"
        ? english ? "Workflow Result" : "工作流结果"
        : turn.kind === "user"
          ? english ? "User" : "用户"
          : "AI";
    parts.push(`[${label}]: ${turn.text}`);
  }
  return parts.join("\n\n").slice(0, 5500);
}

/**
 * Seamlessly splice a distilled or mode-switched summary into an existing handoff draft
 * while preserving the header, touched files list, and any user-typed text after `接下来请继续：` / `Next task:`.
 * Returns `null` if the user already sent or replaced the handoff draft structure.
 */
function findHandoffHeaderIndex(currentDraft: string): number {
  const headerRe = /(?:^|\n)(?:承接上一会话「[^\r\n]*」（[^/\r\n]+\/[^\r\n）]+）：|Continuing from previous session "[^\r\n]*" \([^/\r\n]+\/[^\r\n)]+\):)(?=\r?\n|$)/g;
  let lastIdx = -1;
  let match: RegExpExecArray | null;
  while ((match = headerRe.exec(currentDraft)) !== null) {
    lastIdx = match.index + (match[0].startsWith("\n") ? 1 : 0);
  }
  if (lastIdx !== -1) return lastIdx;
  const fallbackRe = /(?:^|\n)(?:承接上一会话「|Continuing from previous session ")/g;
  while ((match = fallbackRe.exec(currentDraft)) !== null) {
    lastIdx = match.index + (match[0].startsWith("\n") ? 1 : 0);
  }
  return lastIdx;
}

function handoffSummarySection(currentDraft: string) {
  const headerIdx = findHandoffHeaderIndex(currentDraft);
  if (headerIdx === -1) return null;
  const afterHeader = currentDraft.slice(headerIdx);
  // The next-task line is editable: deleting its colon must not disconnect the
  // draft from retry, summary replacement, child selection or send cleanup.
  const footerMatch = /(?:\r?\n){1,2}(?:接下来请继续|Next task\b)/.exec(afterHeader);
  if (!footerMatch || footerMatch.index <= 0) return null;
  const footerIdx = headerIdx + footerMatch.index;

  const section = currentDraft.slice(headerIdx, footerIdx);
  const lines = section.split("\n");
  const start = lines.findIndex((line) => ALL_HANDOFF_SECTION_HEADINGS.includes(line.replace(/\r$/, "")));
  let end = start + 1;
  if (start >= 0) {
    while (end < lines.length && /^>($| )/.test(lines[end].replace(/\r$/, ""))) end++;
  }
  return {
    headerIdx, footerIdx, lines, start, end,
    // Compare semantic quote lines across LF/CRLF and empty quote spelling,
    // without normalizing or replacing text outside the managed summary.
    snapshot: start < 0 ? "" : lines.slice(start, end)
      .map((line) => line.replace(/\r$/, "").replace(/^> $/, ">"))
      .join("\n"),
  };
}

const sameIdList = (a: readonly string[] = [], b: readonly string[] = []) =>
  a.length === b.length && a.every((id, index) => id === b[index]);

export const HANDOFF_GENERATED_RETURN_KEY = "ccgui.handoff.generated-returns.v1";
const GENERATED_RETURN_MAX_AGE_MS = 30 * 24 * 60 * 60 * 1000;
interface GeneratedReturnOrigin { id: string; workspacePath: string; branchIds: string[]; fingerprint: string; createdAt: number }
function generatedReturnOrigins(): GeneratedReturnOrigin[] {
  const raw = localStorage.getItem(HANDOFF_GENERATED_RETURN_KEY);
  if (!raw) return [];
  const values: unknown = JSON.parse(raw);
  if (!Array.isArray(values) || values.length > 128 || values.some((v) => !v || typeof v.id !== "string"
    || typeof v.workspacePath !== "string" || !Array.isArray(v.branchIds) || !v.branchIds.length || v.branchIds.length > 64
    || v.branchIds.some((id: unknown) => typeof id !== "string") || !/^[a-f0-9]{64}$/.test(v.fingerprint)
    || !Number.isFinite(v.createdAt))) throw new Error(i18n.t("chat.handoffReturnProvenanceUnavailable"));
  return values;
}
function saveGeneratedReturnOrigins(origins: GeneratedReturnOrigin[]) {
  if (origins.length) localStorage.setItem(HANDOFF_GENERATED_RETURN_KEY, JSON.stringify(origins));
  else localStorage.removeItem(HANDOFF_GENERATED_RETURN_KEY);
}
async function summaryFingerprint(summary: string): Promise<string> {
  const hash = await crypto.subtle.digest("SHA-256", new TextEncoder().encode(summary.trim().replace(/\r\n/g, "\n")));
  return Array.from(new Uint8Array(hash), byte => byte.toString(16).padStart(2, "0")).join("");
}
export function hasGeneratedHandoffReturn(workspacePath: string): boolean {
  try { return generatedReturnOrigins().some(origin => origin.workspacePath === workspacePath); }
  catch { return true; } // Invoke the admission path so corrupt provenance fails visibly.
}
export function forgetGeneratedHandoffReturn(id: string) {
  saveGeneratedReturnOrigins(generatedReturnOrigins().filter(origin => origin.id !== id));
}
function workspaceHasDraft(drafts: Record<string, string>, workspacePath: string) {
  return Object.entries(drafts).some(([key, text]) => parseDraftSessionKey(key)?.workspacePath === workspacePath && !!text.trim());
}
function rememberGeneratedReturn(origin: GeneratedReturnOrigin) {
  const drafts = useChatStore.getState().drafts;
  const origins = generatedReturnOrigins().filter(old => old.id !== origin.id
    && (Date.now() - old.createdAt <= GENERATED_RETURN_MAX_AGE_MS || workspaceHasDraft(drafts, old.workspacePath)));
  if (origins.length >= 128) throw new Error(i18n.t("chat.handoffReturnTooManyDrafts"));
  saveGeneratedReturnOrigins([...origins, origin]);
}

/** The native ledger binds this generated-source delivery to the actual run.
 * Edited summary blocks are explicitly human-owned; unrelated manual text is
 * never classified by its wording. */
export async function admitGeneratedHandoffReturn(entry: PendingHandoffSession | undefined, prompt: string, runId: string,
  workspacePath = entry?.workspacePath): Promise<string | undefined> {
  const origins = generatedReturnOrigins().filter(origin => origin.workspacePath === workspacePath);
  if (!entry && !origins.length) return;
  const section = handoffSummarySection(prompt);
  if (!section || section.start < 0) return;
  if (entry && (entry.mode !== "grok" || !entry.grokSummary || !entry.grokChildIds?.length || section.snapshot !== entry.managedSummary)) return;
  const summary = (entry?.grokSummary ?? section.lines.slice(section.start + 1, section.end)
    .map(line => line.replace(/^> ?/, "")).join("\n").trim()).replace(/\r\n/g, "\n");
  const fingerprint = await summaryFingerprint(summary);
  if (!entry && origins.filter(origin => origin.fingerprint === fingerprint).length > 1) {
    throw new Error(i18n.t("chat.handoffReturnAmbiguous"));
  }
  const origin = entry ? origins.find(origin => origin.id === entry.id && origin.fingerprint === fingerprint)
    : origins.find(origin => origin.fingerprint === fingerprint);
  if (!entry && !origin) return; // An explicitly edited/replaced draft no longer has this generated source.
  if (origin && Date.now() - origin.createdAt > GENERATED_RETURN_MAX_AGE_MS) throw new Error(i18n.t("chat.handoffReturnExpired"));
  const id = entry?.id ?? origin!.id;
  const payload = section.lines.slice(section.start, section.end).join("\n");
  await invoke("task_admit_handoff_return", {
    runId, requestId: id, branchIds: entry?.grokChildIds ?? origin!.branchIds,
    summary, payload,
  });
  return id;
}

export function spliceHandoffChildrenBlock(currentDraft: string, heading: string, nextBlock: string): string | null {
  const section = handoffSummarySection(currentDraft);
  if (!section) return null;
  const { headerIdx, footerIdx, lines } = section;
  const normalized = lines.map((line) => line.replace(/\r$/, ""));
  const start = normalized.indexOf(heading);
  const cleaned = nextBlock.trim();
  if (start < 0) {
    if (!cleaned) return currentDraft;
    return currentDraft.slice(0, footerIdx) + `\n\n${cleaned}` + currentDraft.slice(footerIdx);
  }
  let end = start + 1;
  while (end < normalized.length && normalized[end] === "") end++;
  while (end < normalized.length && /^>($| )/.test(normalized[end])) end++;
  const nextLines = [...lines];
  if (!cleaned && start > 0 && normalized[start - 1] === "") {
    nextLines.splice(start - 1, end - start + 1);
  } else {
    nextLines.splice(start, end - start, ...(cleaned ? cleaned.split(/\r?\n/) : []));
  }
  return currentDraft.slice(0, headerIdx) + nextLines.join("\n") + currentDraft.slice(footerIdx);
}

/** Child context is a separate quote block, outside the replaceable main summary. */
function handoffChildrenBlock(currentDraft: string, heading?: string): string {
  if (!heading) return "";
  const section = handoffSummarySection(currentDraft);
  if (!section) return "";
  const lines = section.lines.map((line) => line.replace(/\r$/, ""));
  const start = lines.indexOf(heading);
  if (start < 0) return "";
  let end = start + 1;
  while (end < lines.length && lines[end] === "") end++;
  while (end < lines.length && /^>($| )/.test(lines[end])) end++;
  return lines.slice(start, end).join("\n").trim();
}

export function replaceHandoffDraftSummary(
  currentDraft: string,
  distilledSummary: string,
  sectionHeading: string = HANDOFF_SECTION_HEADINGS.grok,
): string | null {
  const section = handoffSummarySection(currentDraft);
  if (!section) return null;
  const { headerIdx, footerIdx, lines, start, end } = section;
  const cleaned = distilledSummary.trim();
  const quoted = cleaned
    .split(/\r?\n/)
    .map((line) => `> ${line}`)
    .join("\n");
  if (start < 0) {
    if (!cleaned) return currentDraft;
    return currentDraft.slice(0, footerIdx) + `\n\n${sectionHeading}\n${quoted}` + currentDraft.slice(footerIdx);
  }
  if (!cleaned && start > 0 && lines[start - 1].replace(/\r$/, "") === "") {
    lines.splice(start - 1, end - start + 1);
  } else {
    lines.splice(start, end - start, ...(cleaned ? [sectionHeading, quoted] : []));
  }
  return currentDraft.slice(0, headerIdx) + lines.join("\n") + currentDraft.slice(footerIdx);
}

/**
 * Fire-and-forget Stage-2 handoff compression using independent provider routing.
 * Keeps the local draft on failure and reports status through the optional callbacks.
 */
export async function upgradeHandoffDraftWithGrok({
  requestId,
  engine,
  sessionId,
  title,
  compressionModel,
  compressionSelection,
  sourceWorkspacePath,
  childContext,
  childBranchIds,
  bypassCache,
  locale,
  getCurrentDraft,
  getExpectedSummary,
  applyDraft,
  onProgress,
  onSuccess,
  onError,
}: {
  requestId?: string;
  engine: string;
  sessionId: string;
  title: string;
  state?: SessionState;
  compressionModel?: string;
  compressionSelection?: HandoffCompressionSelection;
  sourceWorkspacePath?: string;
  childContext?: string;
  childBranchIds?: string[];
  bypassCache?: boolean;
  locale?: "zh" | "en";
  getCurrentDraft: () => string;
  getExpectedSummary?: () => string | undefined;
  applyDraft: (nextDraft: string) => void;
  onProgress?: HandoffProgressCallback;
  onSuccess?: (distilled: string) => void | Promise<void>;
  onError?: (reason: string) => void;
}): Promise<boolean> {
  try {
    runtimeCheckpoint.assertAllowed();
    const originalSummary = handoffSummarySection(getCurrentDraft())?.snapshot;
    const frozenSelection = compressionSelection ? { ...compressionSelection } : undefined;
    const frozenChildBranchIds = childBranchIds && childBranchIds.length > 0 ? [...childBranchIds] : undefined;
    // This is a real history handoff. A short local excerpt is only a draft
    // fallback, never the input for a purported complete model summary.
    if (await ipc.handoffFullHistorySupported().catch(() => false) !== true) throw new Error("Full-history Handoff requires an updated native host");
    runtimeCheckpoint.assertAllowed();
    const distilled = await ipc.summarizeSessionHandoff({
      ...(requestId ? { requestId } : {}),
      engine,
      sessionId,
      title,
      historyScope: "full",
      ...(frozenChildBranchIds && sourceWorkspacePath ? { sourceWorkspacePath } : {}),
      ...(childContext?.trim() ? { childContext } : {}),
      ...(frozenChildBranchIds ? { childBranchIds: frozenChildBranchIds } : {}),
      ...(compressionModel ? { compressionModel } : {}),
      ...(frozenSelection ? { compressionSelection: frozenSelection } : {}),
      ...(bypassCache ? { bypassCache: true } : {}),
      ...(locale ? { locale } : {}),
      ...(onProgress ? { onProgress } : {}),
    });
    if (!distilled || !distilled.trim()) {
      onError?.("Empty summary");
      return false;
    }
    const trimmed = distilled.trim();
    const afterSuccess = onSuccess?.(trimmed);
    if (afterSuccess) await afterSuccess;
    const current = getCurrentDraft();
    // A late model result must not replace a summary the user has edited.
    // Text outside the summary may change freely and is preserved by the splice.
    const expectedSummary = getExpectedSummary ? getExpectedSummary() : originalSummary;
    if (expectedSummary === undefined || handoffSummarySection(current)?.snapshot !== expectedSummary) return true;
    const heading = sectionHeadingFor("grok", isEnglishDraftText(current));
    const nextDraft = replaceHandoffDraftSummary(current, trimmed, heading);
    if (!nextDraft || nextDraft === current) return true;
    applyDraft(nextDraft);
    return true;
  } catch (err) {
    // Graceful fallback: keep the zero-token local handoff draft untouched
    const msg = formatHandoffError(err || "Unavailable");
    onError?.(msg);
    return false;
  }
}

export interface PendingHandoffSession {
  id: string;
  /** Source directory, never changed when the destination draft moves. */
  workspacePath: string;
  sourceEngine: string;
  sourceSessionId: string;
  sourceTitle: string;
  sourceMeta?: SessionMeta;
  sourceState?: SessionState;
  /** Engine of the pending destination chat tab that owns this handoff draft. */
  targetEngine: string;
  nextTask?: string;
  mode: HandoffCompressionMode;
  compressionModel: string;
  compressionSelection?: HandoffCompressionSelection;
  compressionPreferenceError?: boolean;
  /** True after compression route changes until the user re-distills. */
  compressionSelectionDirty?: boolean;
  /** Native remains active even when the user abandons its result. */
  compressionRunning?: boolean;
  /** Set when the user explicitly stops an in-flight compression without closing handoff. */
  compressionStopped?: boolean;
  /** True while waiting for a cancelling native flight to settle before launching a queued rerun. */
  queuedRerunPending: boolean;
  /** True when user edits removed the handoff header/footer structure from the draft. */
  draftStructureDetached: boolean;
  /** Read-only source preflight estimate (messages, visible bytes, segments, workflows). */
  preflight: HandoffPreflightInfo | null;
  preflightStatus: "idle" | "loading" | "ready" | "error";
  /** True when source session had a running/paused Claude `local_workflow` task. */
  activeWorkflowWarning: boolean;
  /** Per-handoff Claude Ultracode choice when targetEngine is `"claude"`; null otherwise. */
  targetClaudeUltracode: boolean | null;
  grokStatus: HandoffGrokStatus;
  grokSummary: string | null;
  /** Child block used by the cached summary, to prevent restoring removed content. */
  grokChildrenBlock?: string;
  grokChildIds?: string[];
  grokError: string | null;
  grokStartedAt: number | null;
  grokDurationMs: number | null;
  grokProgress?: NativeHandoffProgress | null;
  archiveSourceOnSend: boolean;
  sourceArchived: boolean;
  createdAt: number;
  sending?: boolean;
  /** Last program-authored summary block; manual changes leave this unchanged. */
  managedSummary?: string;
  childrenStatus?: "loading" | "ready" | "error";
  children?: HandoffChildrenDigest;
  childCandidates?: HandoffChildCandidate[];
  selectedChildIds?: string[];
  childrenSelectionModified?: boolean;
  childrenApplied?: boolean;
  childrenError?: string;
  /** Exact generated prefix; remove only this text, preserving user additions. */
  workspaceNotice?: string;
}

/**
 * Resolve the draft key for the active or pending new-chat tab in `workspacePath`.
 */
export function resolveHandoffTargetDraftKey(
  workspacePath: string,
  fallbackEngine?: string,
): string {
  const s = useChatStore.getState();
  const entry = useHandoffStore.getState().byWorkspace[workspacePath];
  const activeTab = s.active;
  if (activeTab && activeTab.sessionId === null && activeTab.workspacePath === workspacePath) {
    const activeKey = sessionKey(activeTab.engine, null, workspacePath);
    if (!entry || isHandoffDraft(s.drafts[activeKey] ?? "", entry)) {
      return activeKey;
    }
  }
  if (entry) {
    const matchingTab = s.openTabs.find(
      (t) =>
        t.sessionId === null &&
        t.workspacePath === workspacePath &&
        isHandoffDraft(s.drafts[sessionKey(t.engine, null, workspacePath)] ?? "", entry),
    );
    if (matchingTab) {
      return sessionKey(matchingTab.engine, null, workspacePath);
    }
    for (const [k, text] of Object.entries(s.drafts)) {
      if (parseDraftSessionKey(k)?.workspacePath === workspacePath && isHandoffDraft(text ?? "", entry)) {
        return k;
      }
    }
  }
  const eng =
    activeTab && activeTab.sessionId === null && activeTab.workspacePath === workspacePath
      ? activeTab.engine
      : s.openTabs.find((t) => t.sessionId === null && t.workspacePath === workspacePath)?.engine ||
        s.activeEngine ||
        fallbackEngine ||
        "claude";
  return sessionKey(eng, null, workspacePath);
}

export function isHandoffDraft(currentDraft: string, entry: PendingHandoffSession): boolean {
  const shortId = entry.sourceSessionId.slice(0, 8);
  const zhHeader = `承接上一会话「${entry.sourceTitle}」（${entry.sourceEngine}/${shortId}）：`;
  const enHeader = `Continuing from previous session "${entry.sourceTitle}" (${entry.sourceEngine}/${shortId}):`;
  return (currentDraft.includes(zhHeader) || currentDraft.includes(enHeader))
    && handoffSummarySection(currentDraft) !== null;
}

function applyHandoffModeDraft(
  currentDraft: string,
  entry: PendingHandoffSession,
  mode: HandoffCompressionMode,
): string {
  if (entry.sending || !isHandoffDraft(currentDraft, entry)) return currentDraft;
  const english = isEnglishDraftText(currentDraft);
  const localBody = extractLastAssistantConclusion(entry.sourceState, 600);
  const detailedBody = buildDetailedHandoffSummary(entry.sourceState, 6);
  const grokBody = (entry.grokChildrenBlock ?? "") === handoffChildrenBlock(currentDraft, entry.children?.heading)
    && sameIdList(entry.grokChildIds ?? entry.selectedChildIds ?? [], entry.selectedChildIds ?? [])
    ? entry.grokSummary?.trim() || "" : "";

  let heading = sectionHeadingFor("local", english);
  let body = localBody;
  if (mode === "grok") {
    if (grokBody) {
      heading = sectionHeadingFor("grok", english);
      body = grokBody;
    } else {
      heading = sectionHeadingFor("local", english);
      body = localBody;
    }
  } else if (mode === "detailed") {
    heading = sectionHeadingFor("detailed", english);
    body = detailedBody || localBody;
  }

  const spliced = replaceHandoffDraftSummary(currentDraft, body, heading);
  if (spliced) return spliced;

  return currentDraft;
}

export interface HandoffStoreState {
  byWorkspace: Record<string, PendingHandoffSession>;
  moveHandoffToWorkspace: (workspacePath: string, targetWorkspacePath: string) => boolean;
  startHandoff: (args: {
    workspacePath: string;
    sourceEngine: string;
    sourceSessionId: string;
    sourceTitle: string;
    sourceMeta?: SessionMeta;
    sourceState?: SessionState;
    targetEngine?: string;
    nextTask?: string;
    archiveSourceOnSend?: boolean;
    initialMode?: HandoffCompressionMode;
    activeWorkflowWarning?: boolean;
  }) => void;
  setCompressionMode: (workspacePath: string, mode: HandoffCompressionMode) => void;
  setCompressionModel: (workspacePath: string, model: string) => void;
  setCompressionSelection: (workspacePath: string, selection: HandoffCompressionSelection) => void;
  lowerCompressionEffort: (workspacePath: string, effort?: "low" | "medium") => void;
  setSelectedChildIds: (workspacePath: string, branchIds: string[]) => void;
  stopCompression: (workspacePath: string) => void;
  recompressSelectedChildren: (workspacePath: string) => void;
  retryGrok: (workspacePath: string, options?: { bypassCache?: boolean }) => void;
  reinsertSummary: (workspacePath: string) => void;
  fallbackToDetailed: (workspacePath: string) => void;
  setTargetClaudeUltracode: (workspacePath: string, enabled: boolean) => void;
  refreshPreflight: (workspacePath: string) => Promise<void>;
  setArchiveSourceOnSend: (workspacePath: string, enabled: boolean) => void;
  archiveSourceNow: (workspacePath: string) => Promise<void>;
  restoreSourceNow: (workspacePath: string) => Promise<void>;
  dismissHandoff: (workspacePath: string) => void;
  setSending: (workspacePath: string, id: string, sending: boolean) => void;
  completeHandoffOnSend: (workspacePath: string, id: string) => void;
}

export const HANDOFF_PENDING_STORAGE_KEY = "ccgui.handoff.pending:v1";
export const HANDOFF_LINEAGE_RECORDED_EVENT = "ccgui:handoff-lineage-recorded";

export interface PendingHandoffLineageRecord {
  sourceSessionId: string;
  sourceEngine: string;
  sourceWorkspacePath: string;
  sourceTitle: string;
  targetEngine: string;
  targetWorkspacePath: string;
  pendingKey: string;
  runId?: string;
}

const pendingLineageByKey = new Map<string, PendingHandoffLineageRecord>();

function persistHandoffLineageAndNotify(
  record: PendingHandoffLineageRecord,
  targetSessionId: string,
): void {
  if (typeof ipc.recordSessionHandoffLineage !== "function") return;
  void Promise.resolve(
    ipc.recordSessionHandoffLineage({
      sourceSessionId: record.sourceSessionId,
      sourceEngine: record.sourceEngine,
      sourceWorkspacePath: record.sourceWorkspacePath,
      sourceTitle: record.sourceTitle,
      targetSessionId,
      targetEngine: record.targetEngine,
      targetWorkspacePath: record.targetWorkspacePath,
    }),
  )
    .then(() => {
      if (typeof window !== "undefined") {
        window.dispatchEvent(
          new CustomEvent(HANDOFF_LINEAGE_RECORDED_EVENT, {
            detail: {
              sourceSessionId: record.sourceSessionId,
              targetSessionId,
            },
          }),
        );
      }
    })
    .catch(() => {});
}

/**
 * Record bidirectional session lineage (`source -> target`). When the backend
 * has not assigned `targetSessionId` yet (Claude/Codex async session events),
 * keep a lightweight watcher until the pending tab adopts its real session ID.
 */
export function recordPendingHandoffLineage(
  record: PendingHandoffLineageRecord,
  immediateTargetSessionId?: string | null,
): void {
  if (typeof ipc.recordSessionHandoffLineage !== "function") return;
  if (immediateTargetSessionId) {
    pendingLineageByKey.delete(record.pendingKey);
    persistHandoffLineageAndNotify(record, immediateTargetSessionId);
    return;
  }
  pendingLineageByKey.set(record.pendingKey, record);
}

function serializePendingHandoffEntry(entry: PendingHandoffSession): Omit<PendingHandoffSession, "sourceState"> {
  const { sourceState: _omitState, ...rest } = entry;
  return {
    ...rest,
    sending: false,
    compressionRunning: false,
    queuedRerunPending: false,
    grokStatus: rest.grokStatus === "running" ? "idle" : rest.grokStatus,
    grokStartedAt: rest.grokStatus === "running" ? null : rest.grokStartedAt,
    grokProgress: null,
    preflightStatus: rest.preflightStatus === "loading" ? "idle" : rest.preflightStatus,
    childrenStatus: rest.childrenStatus === "loading" ? "ready" : rest.childrenStatus,
  };
}

function deserializePendingHandoffs(raw: unknown): Record<string, PendingHandoffSession> {
  if (!raw || typeof raw !== "object" || Array.isArray(raw)) return {};
  const result: Record<string, PendingHandoffSession> = {};
  for (const [workspacePath, value] of Object.entries(raw as Record<string, unknown>)) {
    if (!workspacePath || !value || typeof value !== "object" || Array.isArray(value)) continue;
    const item = value as Partial<PendingHandoffSession>;
    if (
      typeof item.id !== "string" ||
      typeof item.workspacePath !== "string" ||
      typeof item.sourceEngine !== "string" ||
      typeof item.sourceSessionId !== "string" ||
      typeof item.sourceTitle !== "string" ||
      typeof item.compressionModel !== "string" ||
      !["grok", "local", "detailed"].includes(String(item.mode))
    ) {
      continue;
    }
    const targetEngine = typeof item.targetEngine === "string" && item.targetEngine
      ? item.targetEngine
      : item.sourceEngine;
    result[workspacePath] = {
      ...(item as PendingHandoffSession),
      sourceState: undefined,
      targetEngine,
      sending: false,
      compressionRunning: false,
      queuedRerunPending: false,
      draftStructureDetached: Boolean(item.draftStructureDetached),
      preflight: item.preflight ?? null,
      preflightStatus: item.preflight ? "ready" : "idle",
      activeWorkflowWarning: Boolean(item.activeWorkflowWarning),
      targetClaudeUltracode:
        targetEngine === "claude"
          ? typeof item.targetClaudeUltracode === "boolean"
            ? item.targetClaudeUltracode
            : false
          : null,
      grokStatus: item.grokStatus === "running" ? "idle" : (item.grokStatus ?? "idle"),
      grokStartedAt: null,
      grokProgress: null,
    };
  }
  return result;
}

function persistPendingHandoffsToSessionStorage(byWorkspace: Record<string, PendingHandoffSession>): void {
  if (typeof sessionStorage === "undefined") return;
  try {
    const entries = Object.entries(byWorkspace);
    if (entries.length === 0) {
      sessionStorage.removeItem(HANDOFF_PENDING_STORAGE_KEY);
      return;
    }
    const serialized = Object.fromEntries(
      entries.map(([workspacePath, entry]) => [workspacePath, serializePendingHandoffEntry(entry)]),
    );
    sessionStorage.setItem(HANDOFF_PENDING_STORAGE_KEY, JSON.stringify(serialized));
  } catch {
    // Restricted WebView or quota limits are non-fatal.
  }
}

function readPendingHandoffsFromSessionStorage(): Record<string, PendingHandoffSession> {
  if (typeof sessionStorage === "undefined") return {};
  try {
    const raw = sessionStorage.getItem(HANDOFF_PENDING_STORAGE_KEY);
    if (!raw) return {};
    return deserializePendingHandoffs(JSON.parse(raw));
  } catch {
    return {};
  }
}

let handoffSeq = 0;
let handoffRequestSeq = 0;
const movingHandoffs = new Set<string>();
const ultracodeUserToggled = new Set<string>();

function applyPendingTabUltracode(workspacePath: string, enabled: boolean): void {
  const key = sessionKey("claude", null, workspacePath);
  useChatStore.setState((s) => {
    const hasTab = s.openTabs.some(
      (t) => t.engine === "claude" && t.sessionId === null && t.workspacePath === workspacePath,
    );
    if (!hasTab) return {};
    const openTabs = s.openTabs.map((t) =>
      t.engine === "claude" && t.sessionId === null && t.workspacePath === workspacePath
        ? { ...t, claudeUltracode: enabled }
        : t,
    );
    const active =
      s.active && s.active.engine === "claude" && s.active.sessionId === null && s.active.workspacePath === workspacePath
        ? { ...s.active, claudeUltracode: enabled }
        : s.active;
    persistTabs(openTabs, active);
    const existingSession = s.bySession[key];
    return {
      openTabs,
      active,
      ...(existingSession
        ? { bySession: { ...s.bySession, [key]: { ...existingSession, claudeUltracode: enabled } } }
        : {}),
    };
  });
}

export const useHandoffStore = create<HandoffStoreState>((set, get) => {
  const requests = new Map<string, number>();
  const nativeFlights = new Set<string>();
  const activeFlightRequests = new Map<string, string>();
  const queuedReruns = new Map<string, { handoffId: string; bypassCache?: boolean }>();
  runtimeCheckpoint.registerBlocker("session-handoff-compression", () => nativeFlights.size ? ["handoff-native-submission"] : []);
  const sourceIdentity = (entry: Pick<PendingHandoffSession, "workspacePath" | "sourceEngine" | "sourceSessionId">) =>
    JSON.stringify([entry.workspacePath, entry.sourceEngine, entry.sourceSessionId]);
  const cancelSourceFlight = (source: string) => {
    const reqId = activeFlightRequests.get(source);
    if (reqId && typeof ipc.cancelSessionHandoff === "function") {
      void Promise.resolve(ipc.cancelSessionHandoff(reqId)).catch(() => false);
    }
  };
  const insertCapturedChildren = (workspacePath: string, handoffId: string) => {
    const entry = get().byWorkspace[workspacePath];
    if (!entry || entry.id !== handoffId || entry.sending || entry.childrenApplied || !entry.children?.block) return;
    const key = resolveHandoffTargetDraftKey(workspacePath, entry.targetEngine || entry.sourceEngine);
    const draft = useChatStore.getState().drafts[key] ?? "";
    const section = handoffSummarySection(draft);
    if (!isHandoffDraft(draft, entry) || !section
      || section.lines.some((line) => line.replace(/\r$/, "") === entry.children?.heading)) return;
    useChatStore.getState().setDraft(key,
      draft.slice(0, section.footerIdx) + `\n\n${entry.children.block}` + draft.slice(section.footerIdx));
    set((s) => {
      const cur = s.byWorkspace[workspacePath];
      return cur?.id === handoffId
        ? { byWorkspace: { ...s.byWorkspace, [workspacePath]: { ...cur, childrenApplied: true } } }
        : s;
    });
  };
  const runGrokDistillation = (
    workspacePath: string,
    handoffId: string,
    options?: { bypassCache?: boolean; queueIfBusy?: boolean },
  ) => {
    const entry = get().byWorkspace[workspacePath];
    if (!entry || entry.id !== handoffId || entry.mode !== "grok" || entry.sending || entry.childrenStatus === "loading") return;
    const source = sourceIdentity(entry);
    const draftKey = resolveHandoffTargetDraftKey(workspacePath, entry.targetEngine || entry.sourceEngine);
    const initialDraft = useChatStore.getState().drafts[draftKey] ?? "";
    if (!isHandoffDraft(initialDraft, entry)) {
      set((s) => ({
        byWorkspace: {
          ...s.byWorkspace,
          [workspacePath]: {
            ...entry,
            compressionRunning: nativeFlights.has(source),
            queuedRerunPending: false,
            draftStructureDetached: true,
            grokStatus: "error",
            grokError: i18n.t("chat.handoffDraftStructureChanged"),
            grokStartedAt: null,
            grokProgress: null,
          },
        },
      }));
      return;
    }
    if (nativeFlights.has(source)) {
      if (!options?.queueIfBusy) return;
      cancelSourceFlight(source);
      queuedReruns.set(source, { handoffId, bypassCache: options.bypassCache });
      const managedSummary = handoffSummarySection(initialDraft)?.snapshot;
      set((s) => {
        const cur = s.byWorkspace[workspacePath];
        if (!cur || cur.id !== handoffId) return s;
        return {
          byWorkspace: {
            ...s.byWorkspace,
            [workspacePath]: {
              ...cur,
              compressionRunning: true,
              compressionStopped: false,
              compressionSelectionDirty: false,
              queuedRerunPending: true,
              draftStructureDetached: false,
              grokStatus: "running",
              grokStartedAt: cur.grokStartedAt ?? Date.now(),
              grokDurationMs: null,
              grokProgress: null,
              grokError: null,
              managedSummary,
            },
          },
        };
      });
      return;
    }
    const expectedChildren = handoffChildrenBlock(initialDraft, entry.children?.heading);
    // Only the untouched generated block can use the longer source excerpt.
    // Explicit re-distillation after an edit uses exactly the visible child text.
    const untouchedChildren = expectedChildren === (entry.children?.block.trim() ?? "");
    const selectedChildIds = untouchedChildren && (entry.selectedChildIds?.length ?? 0) > 0
      ? [...entry.selectedChildIds!] : undefined;
    const childContext = expectedChildren && expectedChildren === entry.children?.block.trim()
      ? entry.children.context : expectedChildren;
    const startedAt = Date.now();
    const requestId = `handoff-req-${startedAt}-${++handoffRequestSeq}`;
    nativeFlights.add(source);
    activeFlightRequests.set(source, requestId);
    queuedReruns.delete(source);
    const request = (requests.get(handoffId) ?? 0) + 1;
    requests.set(handoffId, request);
    set((s) => ({
      byWorkspace: {
        ...s.byWorkspace,
        [workspacePath]: {
          ...entry,
          compressionRunning: true,
          compressionStopped: false,
          compressionSelectionDirty: false,
          queuedRerunPending: false,
          draftStructureDetached: false,
          grokStatus: "running",
          grokStartedAt: startedAt,
          grokDurationMs: null,
          grokProgress: null,
          grokError: null,
        },
      },
    }));
    const isCurrent = () => {
      const currentPath = Object.keys(get().byWorkspace).find((path) => get().byWorkspace[path]?.id === handoffId);
      if (currentPath === undefined || requests.get(handoffId) !== request) return false;
      workspacePath = currentPath;
      return true;
    };
    const childrenUnchanged = () => {
      const curTargetEngine = get().byWorkspace[workspacePath]?.targetEngine || entry.targetEngine || entry.sourceEngine;
      const key = resolveHandoffTargetDraftKey(workspacePath, curTargetEngine);
      return handoffChildrenBlock(useChatStore.getState().drafts[key] ?? "", entry.children?.heading) === expectedChildren
        && sameIdList(get().byWorkspace[workspacePath]?.selectedChildIds ?? [], entry.selectedChildIds ?? []);
    };
    void upgradeHandoffDraftWithGrok({
      requestId,
      engine: entry.sourceEngine,
      sessionId: entry.sourceSessionId,
      title: entry.sourceTitle,
      state: entry.sourceState,
      sourceWorkspacePath: entry.sourceMeta?.workspacePath || entry.workspacePath,
      childContext,
      childBranchIds: selectedChildIds,
      compressionModel: entry.compressionModel,
      compressionSelection: entry.compressionSelection ?? legacyHandoffSelection(entry.compressionModel),
      bypassCache: options?.bypassCache,
      locale: handoffLocale(),
      getCurrentDraft: () => {
        if (!isCurrent() || get().byWorkspace[workspacePath]?.sending || !childrenUnchanged()) return "";
        const curTargetEngine = get().byWorkspace[workspacePath]?.targetEngine || entry.targetEngine || entry.sourceEngine;
        const key = resolveHandoffTargetDraftKey(workspacePath, curTargetEngine);
        const draft = useChatStore.getState().drafts[key] ?? "";
        return isHandoffDraft(draft, entry) ? draft : "";
      },
      getExpectedSummary: () => isCurrent() ? get().byWorkspace[workspacePath]?.managedSummary : undefined,
      applyDraft: (nextDraft) => {
        if (!isCurrent()) return;
        const latest = get().byWorkspace[workspacePath];
        if (!latest || latest.sending || latest.mode !== "grok") return;
        const key = resolveHandoffTargetDraftKey(workspacePath, latest.targetEngine || entry.sourceEngine);
        useChatStore.getState().setDraft(key, nextDraft);
        set((s) => {
          const cur = s.byWorkspace[workspacePath];
          if (!cur || cur.id !== handoffId) return s;
          return { byWorkspace: { ...s.byWorkspace, [workspacePath]: { ...cur, managedSummary: handoffSummarySection(nextDraft)?.snapshot } } };
        });
      },
      onProgress: (progress) => {
        if (!isCurrent()) return;
        set((s) => {
          const cur = s.byWorkspace[workspacePath];
          if (!cur || cur.id !== handoffId || cur.grokStatus !== "running") return s;
          if (!nativeHandoffProgressAdvances(cur.grokProgress ?? undefined, progress)) return s;
          return {
            byWorkspace: {
              ...s.byWorkspace,
              [workspacePath]: { ...cur, grokProgress: progress },
            },
          };
        });
      },
      onSuccess: (distilled) => {
        if (!isCurrent()) return;
        const publish = (fingerprint?: string) => {
          if (!isCurrent()) return;
          const unchanged = childrenUnchanged();
          if (unchanged && fingerprint && selectedChildIds) {
            rememberGeneratedReturn({ id: handoffId, workspacePath, branchIds: selectedChildIds, fingerprint, createdAt: Date.now() });
          }
          const durationMs = Math.max(100, Date.now() - startedAt);
          set((s) => {
            const cur = s.byWorkspace[workspacePath];
            if (!cur || cur.id !== handoffId) return s;
            return {
              byWorkspace: {
                ...s.byWorkspace,
                [workspacePath]: {
                  ...cur,
                  grokStatus: unchanged ? "done" : "stale",
                  grokSummary: unchanged ? distilled : null,
                  grokChildrenBlock: unchanged ? expectedChildren : undefined,
                  grokChildIds: unchanged ? [...(selectedChildIds ?? [])] : undefined,
                  childrenSelectionModified: unchanged ? false : cur.childrenSelectionModified,
                  compressionSelectionDirty: false,
                  grokError: null,
                  grokDurationMs: durationMs,
                },
              },
            };
          });
        };
        if (selectedChildIds?.length && childrenUnchanged()) return summaryFingerprint(distilled).then(publish);
        publish();
      },
      onError: (reason) => {
        if (!isCurrent()) return;
        set((s) => {
          const cur = s.byWorkspace[workspacePath];
          if (!cur || cur.id !== handoffId) return s;
          return {
            byWorkspace: {
              ...s.byWorkspace,
              [workspacePath]: {
                ...cur,
                grokStatus: "error",
                grokError: reason,
              },
            },
          };
        });
      },
    }).finally(() => {
      nativeFlights.delete(source);
      if (activeFlightRequests.get(source) === requestId) activeFlightRequests.delete(source);
      const queued = queuedReruns.get(source);
      queuedReruns.delete(source);
      set(s => {
        const byWorkspace = { ...s.byWorkspace };
        for (const [path, candidate] of Object.entries(byWorkspace)) {
          if (sourceIdentity(candidate) === source && (candidate.compressionRunning || candidate.queuedRerunPending)) {
            byWorkspace[path] = { ...candidate, compressionRunning: false, queuedRerunPending: false };
          }
        }
        return { byWorkspace };
      });
      if (queued) {
        const nextPath = Object.keys(get().byWorkspace).find((path) => get().byWorkspace[path]?.id === queued.handoffId);
        if (nextPath !== undefined) {
          runGrokDistillation(nextPath, queued.handoffId, { bypassCache: queued.bypassCache });
        }
      }
    });
  };

  return {
    byWorkspace: readPendingHandoffsFromSessionStorage(),

    moveHandoffToWorkspace: (workspacePath, targetWorkspacePath) => {
      const entry = get().byWorkspace[workspacePath];
      const chat = useChatStore.getState();
      if (!entry || entry.sending || (!chat.workspaces.some((w) => w.path === targetWorkspacePath)
        && targetWorkspacePath !== entry.workspacePath)) return false;
      if (workspacePath !== targetWorkspacePath && get().byWorkspace[targetWorkspacePath]) return false;
      if (workspacePath !== targetWorkspacePath && Object.entries(chat.drafts).some(([key, text]) =>
        parseDraftSessionKey(key)?.workspacePath === targetWorkspacePath && text.trim())) return false;
      const key = resolveHandoffTargetDraftKey(workspacePath, entry.targetEngine || entry.sourceEngine);
      const parsed = parseDraftSessionKey(key);
      const draft = chat.drafts[key] ?? "";
      if (!parsed || !isHandoffDraft(draft, entry)) return false;
      let nextDraft = draft;
      if (entry.workspaceNotice && nextDraft.includes(entry.workspaceNotice)) {
        nextDraft = nextDraft.replace(entry.workspaceNotice, "");
      }
      const workspaceNotice = targetWorkspacePath === entry.workspacePath ? undefined
        : `${i18n.t("chat.handoffWorkspaceNotice", { source: entry.workspacePath, target: targetWorkspacePath })}\n\n`;
      if (workspaceNotice) nextDraft = workspaceNotice + nextDraft;
      movingHandoffs.add(entry.id);
      try {
        const origins = generatedReturnOrigins();
        saveGeneratedReturnOrigins(origins.map(origin => origin.id === entry.id ? { ...origin, workspacePath: targetWorkspacePath } : origin));
        if (!chat.moveDraftToWorkspace(parsed.engine, workspacePath, targetWorkspacePath, nextDraft)) {
          saveGeneratedReturnOrigins(origins);
          return false;
        }
        if (workspacePath === targetWorkspacePath) return true;
        set((s) => {
          const byWorkspace = { ...s.byWorkspace };
          delete byWorkspace[workspacePath];
          byWorkspace[targetWorkspacePath] = { ...entry, targetEngine: parsed.engine, workspaceNotice };
          return { byWorkspace };
        });
        return true;
      } finally {
        movingHandoffs.delete(entry.id);
      }
    },

    startHandoff: ({
      workspacePath,
      sourceEngine,
      sourceSessionId,
      sourceTitle,
      sourceMeta,
      sourceState,
      targetEngine: requestedTargetEngine,
      nextTask,
      archiveSourceOnSend = false,
      initialMode: requestedMode,
      activeWorkflowWarning: requestedActiveWorkflowWarning,
    }) => {
      const preferences = readHandoffCompressionPreferences();
      const previous = get().byWorkspace[workspacePath];
      if (previous) {
        requests.delete(previous.id);
        ultracodeUserToggled.delete(previous.id);
        const prevSource = sourceIdentity(previous);
        queuedReruns.delete(prevSource);
        cancelSourceFlight(prevSource);
      }
      const initialMode = requestedMode ?? (preferences.enabled ? "grok" : "local");
      const id = `handoff-${++handoffSeq}-${Date.now()}`;
      const now = Date.now();
      const handoffText = buildSessionHandoffDraft({
        title: sourceTitle,
        engine: sourceEngine,
        sessionId: sourceSessionId,
        state: sourceState,
        nextTask,
        mode: initialMode,
      });

      const chatBefore = useChatStore.getState();
      const sourceTab =
        chatBefore.openTabs.find(
          (t) =>
            t.engine === sourceEngine &&
            t.sessionId === sourceSessionId &&
            t.workspacePath === workspacePath,
        ) ??
        (chatBefore.active &&
        chatBefore.active.engine === sourceEngine &&
        chatBefore.active.sessionId === sourceSessionId &&
        chatBefore.active.workspacePath === workspacePath
          ? chatBefore.active
          : undefined);

      // Open the destination pending tab FIRST so workspace engine restrictions
      // resolve before reading/merging any existing draft on that exact key.
      chatBefore.startNewChat(workspacePath, requestedTargetEngine);
      const chatAfter = useChatStore.getState();
      const activeAfterStart = chatAfter.active;
      const resolvedTargetEngine =
        activeAfterStart &&
        activeAfterStart.sessionId === null &&
        activeAfterStart.workspacePath === workspacePath
          ? activeAfterStart.engine
          : requestedTargetEngine || chatBefore.activeEngine || sourceEngine;
      const targetDraftKey = sessionKey(resolvedTargetEngine, null, workspacePath);

      // Inherit source session configuration onto the pending tab when matching
      // engine; for Claude destinations, explicitly set `claudeUltracode`
      // (inheriting `true` only when source enabled it, otherwise `false` so
      // quoted history containing "ultracode" cannot accidentally trigger workflows).
      const sourceUltracode =
        sourceEngine === "claude"
          ? Boolean(sourceState?.claudeUltracode ?? sourceMeta?.claudeUltracode ?? sourceTab?.claudeUltracode)
          : false;
      const targetClaudeUltracode = resolvedTargetEngine === "claude" ? sourceUltracode : null;
      const inheritedPatch: Partial<ActiveSession> = {};
      if (resolvedTargetEngine === sourceEngine) {
        const inheritedModel =
          sourceTab?.model ||
          resolveSessionModel(sourceTab ?? null, sourceState, undefined) ||
          sourceMeta?.model ||
          undefined;
        if (inheritedModel) inheritedPatch.model = inheritedModel;
        const inheritedEffort =
          sourceTab?.effort ||
          resolveSessionEffort(sourceTab ?? null, sourceState, undefined) ||
          (sourceMeta?.effort as EffortLevel | undefined) ||
          undefined;
        if (inheritedEffort) inheritedPatch.effort = inheritedEffort as EffortLevel;
        const inheritedProvider =
          sourceTab?.provider ||
          resolveSessionProvider(sourceTab ?? null, sourceState, undefined) ||
          sourceMeta?.provider ||
          undefined;
        if (inheritedProvider) inheritedPatch.provider = inheritedProvider;
        if (sourceTab?.claudeHaikuAssist !== undefined) {
          inheritedPatch.claudeHaikuAssist = sourceTab.claudeHaikuAssist;
        }
      }
      if (resolvedTargetEngine === "claude") {
        inheritedPatch.claudeUltracode = targetClaudeUltracode === true;
      }
      const inheritedPermission = sourceState?.permissionOverride;
      if (Object.keys(inheritedPatch).length > 0 || inheritedPermission) {
        useChatStore.setState((s) => {
          const matchesTarget = (t: ActiveSession) =>
            t.engine === resolvedTargetEngine &&
            t.sessionId === null &&
            t.workspacePath === workspacePath;
          const openTabs = Object.keys(inheritedPatch).length > 0
            ? s.openTabs.map((t) => (matchesTarget(t) ? { ...t, ...inheritedPatch } : t))
            : s.openTabs;
          const active =
            Object.keys(inheritedPatch).length > 0 && s.active && matchesTarget(s.active)
              ? { ...s.active, ...inheritedPatch }
              : s.active;
          if (Object.keys(inheritedPatch).length > 0) persistTabs(openTabs, active);
          const sessionPatch: Partial<SessionState> = {
            ...(resolvedTargetEngine === "claude" ? { claudeUltracode: targetClaudeUltracode === true } : {}),
            ...(inheritedPermission ? { permissionOverride: inheritedPermission } : {}),
          };
          const existingSession = s.bySession[targetDraftKey];
          return {
            openTabs,
            active,
            ...(Object.keys(sessionPatch).length > 0
              ? {
                  bySession: {
                    ...s.bySession,
                    [targetDraftKey]: { ...(existingSession ?? EMPTY_SESSION), ...sessionPatch },
                  },
                }
              : {}),
          };
        });
      }

      const existingDraft = useChatStore.getState().drafts[targetDraftKey]?.trim() ?? "";
      const existingHeaderIdx = findHandoffHeaderIndex(existingDraft);
      const prefixDraft =
        existingHeaderIdx > 0
          ? existingDraft.slice(0, existingHeaderIdx).trim()
          : existingHeaderIdx === -1
            ? existingDraft
            : "";
      const mergedDraft = prefixDraft ? `${prefixDraft}\n\n${handoffText}` : handoffText;
      useChatStore.getState().setDraft(targetDraftKey, mergedDraft);

      // When the user has never explicitly chosen a compression engine and
      // Cursor is not installed, recommend an available installed engine without
      // mutating global preferences or auto-enabling compression.
      let compressionSelection = preferences.selection;
      let compressionModel = preferences.model;
      if (!hasExplicitHandoffPreferences() && compressionSelection.engine === "cursor") {
        const installed = chatBefore.engines ?? [];
        const cursorReady = installed.some((e) => e.id === "cursor" && e.enabled && e.available);
        if (installed.length > 0 && !cursorReady) {
          const recommended = recommendHandoffCompressionSelection(installed);
          if (recommended) {
            compressionSelection = recommended;
            compressionModel = recommended.model;
          }
        }
      }

      const source = sourceIdentity({ workspacePath, sourceEngine, sourceSessionId });
      const existingFlight = nativeFlights.has(source);
      const willQueue = existingFlight && initialMode === "grok";
      const activeWorkflowWarning =
        requestedActiveWorkflowWarning ??
        Boolean(
          sourceState?.nativeTasks?.some(
            (task) => task.kind === "local_workflow" && (task.status === "running" || task.status === "paused"),
          ),
        );

      const entry: PendingHandoffSession = {
        id,
        workspacePath,
        sourceEngine,
        sourceSessionId,
        sourceTitle,
        sourceMeta,
        sourceState,
        targetEngine: resolvedTargetEngine,
        nextTask,
        mode: initialMode,
        compressionModel,
        compressionSelection,
        compressionSelectionDirty: false,
        compressionRunning: existingFlight,
        queuedRerunPending: willQueue,
        draftStructureDetached: false,
        preflight: null,
        preflightStatus: "idle",
        activeWorkflowWarning,
        targetClaudeUltracode,
        grokStatus: willQueue ? "running" : "idle",
        grokSummary: null,
        grokError: null,
        grokStartedAt: willQueue ? now : null,
        grokDurationMs: null,
        grokProgress: null,
        archiveSourceOnSend,
        sourceArchived: false,
        createdAt: now,
        managedSummary: handoffSummarySection(mergedDraft)?.snapshot,
        childrenStatus: "loading",
      };

      set((s) => ({
        byWorkspace: {
          ...s.byWorkspace,
          [workspacePath]: entry,
        },
      }));

      // Kick off lightweight read-only preflight estimate in parallel.
      void get().refreshPreflight(workspacePath);

      // If in-memory messages were empty, hydrate from SQLite so local/detailed modes also have rich content
      if ((!sourceState || sourceState.messages.length === 0) && typeof ipc.loadSessionPage === "function") {
        void ipc
          .loadSessionPage(sourceEngine, sourceSessionId, 40)
          .then((page) => {
            if (!page?.messages?.length) return;
            const hydratedState: SessionState = {
              ...(sourceState ?? EMPTY_SESSION),
              messages: page.messages,
            };
            set((s) => {
              const curWorkspacePath = Object.keys(s.byWorkspace).find((path) => s.byWorkspace[path]?.id === id);
              if (curWorkspacePath === undefined) return s;
              const cur = s.byWorkspace[curWorkspacePath];
              if (!cur || cur.id !== id) return s;
              const updated: PendingHandoffSession = { ...cur, sourceState: hydratedState };
              const key = resolveHandoffTargetDraftKey(curWorkspacePath, cur.targetEngine || sourceEngine);
              const currentDraft = useChatStore.getState().drafts[key] ?? "";
              if (!cur.sending && (updated.mode !== "grok" || !updated.grokSummary)
                && cur.managedSummary !== undefined
                && handoffSummarySection(currentDraft)?.snapshot === cur.managedSummary) {
                const nextDraft = applyHandoffModeDraft(currentDraft, updated, updated.mode);
                if (nextDraft && nextDraft !== currentDraft) {
                  useChatStore.getState().setDraft(key, nextDraft);
                  updated.managedSummary = handoffSummarySection(nextDraft)?.snapshot;
                }
              }
              return {
                byWorkspace: {
                  ...s.byWorkspace,
                  [curWorkspacePath]: updated,
                },
              };
            });
          })
          .catch(() => {});
      }

      // Read once for both entry points. Compression waits for this read so it
      // sees child results on its first call, including those absent from the parent.
      void (async () => {
        let discovery: ReturnType<typeof discoverHandoffChildren> | undefined;
        let error: string | undefined;
        try {
          const snapshot = await ipc.taskSnapshot();
          discovery = discoverHandoffChildren(snapshot, {
            engine: sourceEngine, sessionId: sourceSessionId, workspacePath: sourceMeta?.workspacePath || workspacePath,
          }, Date.now());
        } catch (reason) {
          error = reason instanceof Error ? reason.message : String(reason);
        }
        const targetPath = Object.keys(get().byWorkspace).find((path) => get().byWorkspace[path]?.id === id);
        if (targetPath === undefined) return;
        set((s) => {
          const latest = s.byWorkspace[targetPath];
          if (latest?.id !== id) return s;
          return { byWorkspace: { ...s.byWorkspace, [targetPath]: {
            ...latest,
            childrenStatus: discovery ? "ready" : "error",
            children: discovery?.initialDigest,
            childCandidates: discovery?.candidates,
            selectedChildIds: discovery?.defaultSelectedIds,
            childrenSelectionModified: false,
            childrenApplied: !discovery?.initialDigest.total,
            childrenError: error,
          } } };
        });
        insertCapturedChildren(targetPath, id);
        runGrokDistillation(targetPath, id, { queueIfBusy: true });
      })();
    },

    setSelectedChildIds: (workspacePath, branchIds) => {
      const entry = get().byWorkspace[workspacePath];
      if (!entry || entry.sending || !entry.childCandidates?.length) return;
      const validIds = new Set(entry.childCandidates.map((c) => c.branch.id));
      const seen = new Set<string>();
      const nextSelectedIds: string[] = [];
      for (const rawId of branchIds) {
        if (validIds.has(rawId) && !seen.has(rawId)) {
          seen.add(rawId);
          nextSelectedIds.push(rawId);
        }
      }
      if (sameIdList(entry.selectedChildIds ?? [], nextSelectedIds)) return;

      const heading = entry.children?.heading ?? i18n.t("chat.handoffChildrenHeading");
      const nextChildren = buildHandoffChildrenForSelection(entry.childCandidates, nextSelectedIds, Date.now());
      const key = resolveHandoffTargetDraftKey(workspacePath, entry.targetEngine || entry.sourceEngine);
      const currentDraft = useChatStore.getState().drafts[key] ?? "";
      let nextDraft = currentDraft;
      let childrenApplied = !nextChildren.block;
      if (isHandoffDraft(currentDraft, entry)) {
        const spliced = spliceHandoffChildrenBlock(currentDraft, heading, nextChildren.block);
        if (spliced !== null) {
          nextDraft = spliced;
          childrenApplied = true;
        }
      }

      const source = sourceIdentity(entry);
      queuedReruns.delete(source);
      requests.set(entry.id, (requests.get(entry.id) ?? 0) + 1);
      if (entry.compressionRunning || entry.grokStatus === "running") {
        cancelSourceFlight(source);
      }
      const updated: PendingHandoffSession = {
        ...entry,
        selectedChildIds: nextSelectedIds,
        childrenSelectionModified: true,
        compressionStopped: false,
        queuedRerunPending: false,
        children: nextChildren,
        childrenApplied,
        grokSummary: null,
        grokChildrenBlock: undefined,
        grokChildIds: undefined,
        grokError: null,
        grokStatus: entry.mode === "grok" ? "idle" : entry.grokStatus,
        grokStartedAt: null,
        grokProgress: null,
      };

      if (nextDraft !== currentDraft) {
        useChatStore.getState().setDraft(key, nextDraft);
        updated.managedSummary = handoffSummarySection(nextDraft)?.snapshot;
      }

      set((s) => ({
        byWorkspace: {
          ...s.byWorkspace,
          [workspacePath]: updated,
        },
      }));
      void get().refreshPreflight(workspacePath);
    },

    setCompressionMode: (workspacePath, mode) => {
      const entry = get().byWorkspace[workspacePath];
      if (!entry || entry.sending || (mode === "grok" && nativeFlights.has(sourceIdentity(entry)) && !entry.compressionStopped)) return;
      const source = sourceIdentity(entry);
      const updated: PendingHandoffSession = {
        ...entry,
        mode,
        compressionStopped: false,
        compressionSelectionDirty: false,
      };
      updated.compressionPreferenceError = !saveHandoffCompressionPreferences({
        enabled: mode === "grok", model: entry.compressionModel,
        selection: entry.compressionSelection ?? legacyHandoffSelection(entry.compressionModel),
      });
      if (mode !== "grok") {
        queuedReruns.delete(source);
        requests.set(entry.id, (requests.get(entry.id) ?? 0) + 1);
        cancelSourceFlight(source);
        updated.queuedRerunPending = false;
        updated.grokStatus = "idle";
        if (!nativeFlights.has(source)) updated.grokStartedAt = null;
        updated.grokProgress = null;
        updated.grokError = null;
      } else if (entry.grokSummary) {
        updated.grokStatus = "done";
      }
      const key = resolveHandoffTargetDraftKey(workspacePath, entry.targetEngine || entry.sourceEngine);
      const currentDraft = useChatStore.getState().drafts[key] ?? "";
      if (entry.grokSummary && ((entry.grokChildrenBlock ?? "") !== handoffChildrenBlock(currentDraft, entry.children?.heading)
        || !sameIdList(entry.grokChildIds ?? entry.selectedChildIds ?? [], entry.selectedChildIds ?? []))) {
        updated.grokSummary = null;
        updated.grokStatus = "idle";
      }
      const shouldRun = mode === "grok" && !updated.grokSummary && entry.grokStatus !== "running";
      const canReplaceSummary = entry.managedSummary !== undefined
        && handoffSummarySection(currentDraft)?.snapshot === entry.managedSummary;
      const nextDraft = canReplaceSummary ? applyHandoffModeDraft(currentDraft, updated, mode) : currentDraft;
      if (canReplaceSummary) updated.managedSummary = handoffSummarySection(nextDraft)?.snapshot;
      set((s) => ({
        byWorkspace: {
          ...s.byWorkspace,
          [workspacePath]: updated,
        },
      }));

      if (nextDraft && nextDraft !== currentDraft) {
        useChatStore.getState().setDraft(key, nextDraft);
      }

      if (shouldRun) runGrokDistillation(workspacePath, entry.id, { queueIfBusy: entry.compressionStopped === true });
    },

    setCompressionModel: (workspacePath, rawModel) => {
      const entry = get().byWorkspace[workspacePath];
      const model = rawModel.trim();
      if (!entry || entry.sending || !isHandoffCompressionModel(model) || model === entry.compressionModel) return;
      get().setCompressionSelection(workspacePath, { ...(entry.compressionSelection ?? legacyHandoffSelection(model)), model });
    },

    setCompressionSelection: (workspacePath, selection) => {
      const entry = get().byWorkspace[workspacePath];
      if (!entry || entry.sending || !isHandoffCompressionSelection(selection)) return;
      const source = sourceIdentity(entry);
      // Lock model changes during an active running flight, but allow picking a
      // new model immediately after the user explicitly stopped compression.
      if (nativeFlights.has(source) && !entry.compressionStopped) return;
      const current = entry.compressionSelection ?? legacyHandoffSelection(entry.compressionModel);
      if (current.engine === selection.engine && current.model === selection.model
        && current.providerId === selection.providerId && current.effort === selection.effort) return;
      const compressionPreferenceError = !saveHandoffCompressionPreferences({ selection, enabled: entry.mode === "grok" });
      requests.set(entry.id, (requests.get(entry.id) ?? 0) + 1);
      set((s) => ({
        byWorkspace: {
          ...s.byWorkspace,
          [workspacePath]: {
            ...entry,
            compressionModel: selection.model,
            compressionSelection: { ...selection },
            compressionPreferenceError,
            compressionSelectionDirty: entry.mode === "grok",
            grokStatus: "idle",
            grokSummary: null,
            grokError: null,
            grokStartedAt: null,
            grokDurationMs: null,
            grokProgress: null,
          },
        },
      }));
      // Selecting a model does not authorize overwriting a hand-edited summary.
      // Keep managedSummary, unlike the explicit "refine again" action.
      // A changed route takes effect only on explicit generation/retry.
    },

    lowerCompressionEffort: (workspacePath, effort = "medium") => {
      const entry = get().byWorkspace[workspacePath];
      if (!entry || entry.sending || entry.mode !== "grok") return;
      const current = entry.compressionSelection ?? legacyHandoffSelection(entry.compressionModel);
      if (current.engine === "cursor" || current.effort === effort) return;
      const nextSelection: HandoffCompressionSelection = { ...current, effort };
      if (!isHandoffCompressionSelection(nextSelection)) return;
      const compressionPreferenceError = !saveHandoffCompressionPreferences({
        selection: nextSelection,
        enabled: true,
      });
      const source = sourceIdentity(entry);
      const key = resolveHandoffTargetDraftKey(workspacePath, entry.targetEngine || entry.sourceEngine);
      const managedSummary = handoffSummarySection(useChatStore.getState().drafts[key] ?? "")?.snapshot;
      requests.set(entry.id, (requests.get(entry.id) ?? 0) + 1);
      if (nativeFlights.has(source)) {
        cancelSourceFlight(source);
        queuedReruns.set(source, { handoffId: entry.id, bypassCache: false });
        set((s) => {
          const cur = s.byWorkspace[workspacePath];
          if (!cur || cur.id !== entry.id) return s;
          return {
            byWorkspace: {
              ...s.byWorkspace,
              [workspacePath]: {
                ...cur,
                compressionModel: nextSelection.model,
                compressionSelection: { ...nextSelection },
                compressionPreferenceError,
                compressionSelectionDirty: false,
                compressionStopped: false,
                queuedRerunPending: true,
                grokStatus: "running",
                grokSummary: null,
                grokError: null,
                grokStartedAt: Date.now(),
                grokDurationMs: null,
                grokProgress: null,
                managedSummary,
              },
            },
          };
        });
        return;
      }
      queuedReruns.delete(source);
      set((s) => {
        const cur = s.byWorkspace[workspacePath];
        if (!cur || cur.id !== entry.id) return s;
        return {
          byWorkspace: {
            ...s.byWorkspace,
            [workspacePath]: {
              ...cur,
              compressionModel: nextSelection.model,
              compressionSelection: { ...nextSelection },
              compressionPreferenceError,
              compressionSelectionDirty: false,
              compressionStopped: false,
              queuedRerunPending: false,
              grokStatus: "idle",
              grokSummary: null,
              grokError: null,
              grokStartedAt: null,
              grokDurationMs: null,
              grokProgress: null,
              managedSummary,
            },
          },
        };
      });
      runGrokDistillation(workspacePath, entry.id);
    },

    stopCompression: (workspacePath) => {
      const entry = get().byWorkspace[workspacePath];
      if (!entry || entry.sending || (!entry.compressionRunning && entry.grokStatus !== "running")) return;
      const source = sourceIdentity(entry);
      queuedReruns.delete(source);
      requests.set(entry.id, (requests.get(entry.id) ?? 0) + 1);
      cancelSourceFlight(source);
      set((s) => {
        const cur = s.byWorkspace[workspacePath];
        if (!cur || cur.id !== entry.id) return s;
        return {
          byWorkspace: {
            ...s.byWorkspace,
            [workspacePath]: {
              ...cur,
              compressionStopped: true,
              queuedRerunPending: false,
              grokStatus: "idle",
              grokError: null,
              grokStartedAt: null,
              grokProgress: null,
            },
          },
        };
      });
    },

    recompressSelectedChildren: (workspacePath) => {
      const entry = get().byWorkspace[workspacePath];
      if (!entry || entry.sending || entry.mode !== "grok") return;
      const source = sourceIdentity(entry);
      const key = resolveHandoffTargetDraftKey(workspacePath, entry.targetEngine || entry.sourceEngine);
      const managedSummary = handoffSummarySection(useChatStore.getState().drafts[key] ?? "")?.snapshot;
      if (nativeFlights.has(source)) {
        requests.set(entry.id, (requests.get(entry.id) ?? 0) + 1);
        cancelSourceFlight(source);
        queuedReruns.set(source, { handoffId: entry.id, bypassCache: false });
        set((s) => {
          const cur = s.byWorkspace[workspacePath];
          if (!cur || cur.id !== entry.id) return s;
          return {
            byWorkspace: {
              ...s.byWorkspace,
              [workspacePath]: {
                ...cur,
                compressionStopped: false,
                compressionSelectionDirty: false,
                queuedRerunPending: true,
                grokStatus: "running",
                grokError: null,
                grokStartedAt: Date.now(),
                grokProgress: null,
                managedSummary,
              },
            },
          };
        });
        return;
      }
      set((s) => {
        const cur = s.byWorkspace[workspacePath];
        if (!cur || cur.id !== entry.id) return s;
        return {
          byWorkspace: {
            ...s.byWorkspace,
            [workspacePath]: {
              ...cur,
              compressionStopped: false,
              compressionSelectionDirty: false,
              queuedRerunPending: false,
              grokStatus: "idle",
              grokError: null,
              grokStartedAt: null,
              grokProgress: null,
              managedSummary,
            },
          },
        };
      });
      runGrokDistillation(workspacePath, entry.id);
    },

    retryGrok: (workspacePath, options) => {
      const entry = get().byWorkspace[workspacePath];
      if (!entry || entry.sending || entry.mode !== "grok") return;
      const source = sourceIdentity(entry);
      const bypassCache = options?.bypassCache ?? true;
      // Preserve single-flight guard while the active generation is running normally.
      if (nativeFlights.has(source)) {
        if (entry.grokStatus === "running" && !entry.compressionStopped && !entry.queuedRerunPending) return;
        runGrokDistillation(workspacePath, entry.id, { bypassCache, queueIfBusy: true });
        return;
      }
      const key = resolveHandoffTargetDraftKey(workspacePath, entry.targetEngine || entry.sourceEngine);
      const managedSummary = handoffSummarySection(useChatStore.getState().drafts[key] ?? "")?.snapshot;
      set((s) => {
        const cur = s.byWorkspace[workspacePath];
        if (!cur || cur.id !== entry.id) return s;
        return {
          byWorkspace: {
            ...s.byWorkspace,
            [workspacePath]: {
              ...cur,
              mode: "grok",
              compressionStopped: false,
              compressionSelectionDirty: false,
              queuedRerunPending: false,
              grokStatus: "idle",
              grokError: null,
              grokStartedAt: null,
              grokProgress: null,
              managedSummary,
            },
          },
        };
      });
      runGrokDistillation(workspacePath, entry.id, { bypassCache });
    },

    reinsertSummary: (workspacePath) => {
      const entry = get().byWorkspace[workspacePath];
      if (!entry || entry.sending) return;
      const key = resolveHandoffTargetDraftKey(workspacePath, entry.targetEngine || entry.sourceEngine);
      const currentDraft = useChatStore.getState().drafts[key] ?? "";
      let nextDraft: string;
      if (isHandoffDraft(currentDraft, entry)) {
        nextDraft = applyHandoffModeDraft(currentDraft, entry, entry.mode);
      } else {
        let rebuilt = buildSessionHandoffDraft({
          title: entry.sourceTitle,
          engine: entry.sourceEngine,
          sessionId: entry.sourceSessionId,
          state: entry.sourceState,
          nextTask: currentDraft.trim() || entry.nextTask,
          mode: entry.mode,
          grokSummary: entry.grokSummary,
        });
        if (entry.children?.block) {
          const spliced = spliceHandoffChildrenBlock(rebuilt, entry.children.heading, entry.children.block);
          if (spliced) rebuilt = spliced;
        }
        nextDraft = entry.workspaceNotice ? `${entry.workspaceNotice}${rebuilt}` : rebuilt;
      }
      useChatStore.getState().setDraft(key, nextDraft);
      const managedSummary = handoffSummarySection(nextDraft)?.snapshot;
      set((s) => {
        const cur = s.byWorkspace[workspacePath];
        if (!cur || cur.id !== entry.id) return s;
        const clearStructureErr = cur.grokError === i18n.t("chat.handoffDraftStructureChanged");
        return {
          byWorkspace: {
            ...s.byWorkspace,
            [workspacePath]: {
              ...cur,
              draftStructureDetached: false,
              managedSummary,
              ...(clearStructureErr ? { grokStatus: cur.grokSummary ? "done" : "idle", grokError: null } : {}),
            },
          },
        };
      });
    },

    fallbackToDetailed: (workspacePath) => {
      const entry = get().byWorkspace[workspacePath];
      if (!entry || entry.sending) return;
      if (entry.draftStructureDetached) {
        get().reinsertSummary(workspacePath);
      }
      get().setCompressionMode(workspacePath, "detailed");
    },

    setTargetClaudeUltracode: (workspacePath, enabled) => {
      const entry = get().byWorkspace[workspacePath];
      if (!entry || entry.sending || entry.targetEngine !== "claude") return;
      ultracodeUserToggled.add(entry.id);
      applyPendingTabUltracode(workspacePath, enabled);
      set((s) => {
        const cur = s.byWorkspace[workspacePath];
        if (!cur || cur.id !== entry.id) return s;
        return {
          byWorkspace: {
            ...s.byWorkspace,
            [workspacePath]: {
              ...cur,
              targetClaudeUltracode: enabled,
            },
          },
        };
      });
    },

    refreshPreflight: async (workspacePath) => {
      const entry = get().byWorkspace[workspacePath];
      if (!entry || typeof ipc.inspectSessionHandoff !== "function") return;
      const handoffId = entry.id;
      set((s) => {
        const cur = s.byWorkspace[workspacePath];
        if (!cur || cur.id !== handoffId) return s;
        return {
          byWorkspace: {
            ...s.byWorkspace,
            [workspacePath]: { ...cur, preflightStatus: "loading" },
          },
        };
      });
      try {
        const preflight = await ipc.inspectSessionHandoff({
          engine: entry.sourceEngine,
          sessionId: entry.sourceSessionId,
          workspacePath: entry.sourceMeta?.workspacePath || entry.workspacePath,
          ...(entry.selectedChildIds?.length ? { childBranchIds: entry.selectedChildIds } : {}),
        });
        if (!preflight || typeof preflight !== "object") {
          const currentPath = Object.keys(get().byWorkspace).find((path) => get().byWorkspace[path]?.id === handoffId);
          if (currentPath !== undefined) {
            set((s) => {
              const latest = s.byWorkspace[currentPath];
              if (!latest || latest.id !== handoffId) return s;
              return { byWorkspace: { ...s.byWorkspace, [currentPath]: { ...latest, preflightStatus: "idle" } } };
            });
          }
          return;
        }
        const currentPath = Object.keys(get().byWorkspace).find((path) => get().byWorkspace[path]?.id === handoffId);
        if (currentPath === undefined) return;
        const cur = get().byWorkspace[currentPath];
        if (!cur || cur.id !== handoffId) return;
        const shouldInheritUltracode =
          preflight.sourceClaudeUltracode === true &&
          cur.targetEngine === "claude" &&
          cur.targetClaudeUltracode === false &&
          !ultracodeUserToggled.has(handoffId);
        if (shouldInheritUltracode) {
          applyPendingTabUltracode(currentPath, true);
        }
        set((s) => {
          const latest = s.byWorkspace[currentPath];
          if (!latest || latest.id !== handoffId) return s;
          return {
            byWorkspace: {
              ...s.byWorkspace,
              [currentPath]: {
                ...latest,
                preflight,
                preflightStatus: "ready",
                ...(shouldInheritUltracode ? { targetClaudeUltracode: true } : {}),
              },
            },
          };
        });
      } catch {
        const currentPath = Object.keys(get().byWorkspace).find((path) => get().byWorkspace[path]?.id === handoffId);
        if (currentPath === undefined) return;
        set((s) => {
          const latest = s.byWorkspace[currentPath];
          if (!latest || latest.id !== handoffId) return s;
          return {
            byWorkspace: {
              ...s.byWorkspace,
              [currentPath]: { ...latest, preflightStatus: "error" },
            },
          };
        });
      }
    },

    setArchiveSourceOnSend: (workspacePath, enabled) => {
      set((s) => {
        const cur = s.byWorkspace[workspacePath];
        if (!cur) return s;
        return {
          byWorkspace: {
            ...s.byWorkspace,
            [workspacePath]: {
              ...cur,
              archiveSourceOnSend: enabled,
            },
          },
        };
      });
    },

    archiveSourceNow: async (workspacePath) => {
      const entry = get().byWorkspace[workspacePath];
      if (!entry || entry.sourceArchived) return;
      const chatStore = useChatStore.getState();
      const meta =
        chatStore.sessions.find(
          (item) => item.engine === entry.sourceEngine && item.sessionId === entry.sourceSessionId
            && item.workspacePath === entry.workspacePath,
        ) ?? entry.sourceMeta;
      if (!meta) return;
      await chatStore.archiveSession(meta);
      if (!useChatStore.getState().archivedSessionKeys[sessionKey(meta.engine, meta.sessionId, meta.workspacePath)]) return;
      set((s) => {
        const curPath = Object.keys(s.byWorkspace).find((path) => s.byWorkspace[path]?.id === entry.id);
        if (curPath === undefined) return s;
        const cur = s.byWorkspace[curPath];
        if (!cur || cur.id !== entry.id) return s;
        return {
          byWorkspace: {
            ...s.byWorkspace,
            [curPath]: {
              ...cur,
              sourceArchived: true,
              sourceMeta: meta,
            },
          },
        };
      });
    },

    restoreSourceNow: async (workspacePath) => {
      const entry = get().byWorkspace[workspacePath];
      if (!entry || !entry.sourceArchived || !entry.sourceMeta) return;
      await useChatStore.getState().restoreSession(entry.sourceMeta);
      if (useChatStore.getState().archivedSessionKeys[sessionKey(entry.sourceEngine, entry.sourceSessionId, entry.workspacePath)]) return;
      set((s) => {
        const curPath = Object.keys(s.byWorkspace).find((path) => s.byWorkspace[path]?.id === entry.id);
        if (curPath === undefined) return s;
        const cur = s.byWorkspace[curPath];
        if (!cur || cur.id !== entry.id) return s;
        return {
          byWorkspace: {
            ...s.byWorkspace,
            [curPath]: {
              ...cur,
              sourceArchived: false,
            },
          },
        };
      });
    },

    dismissHandoff: (workspacePath) => {
      const entry = get().byWorkspace[workspacePath];
      if (entry) {
        requests.delete(entry.id);
        ultracodeUserToggled.delete(entry.id);
        const source = sourceIdentity(entry);
        queuedReruns.delete(source);
        cancelSourceFlight(source);
      }
      set((s) => {
        if (!(workspacePath in s.byWorkspace)) return s;
        const next = { ...s.byWorkspace };
        delete next[workspacePath];
        return { byWorkspace: next };
      });
    },

    setSending: (workspacePath, id, sending) => {
      const entry = get().byWorkspace[workspacePath];
      if (entry?.id !== id) return;
      const updated = { ...entry, sending };
      set((s) => ({ byWorkspace: { ...s.byWorkspace, [workspacePath]: updated } }));
      if (entry.sending && !sending) {
        // A failed launch releases the draft. Finish the single deferred read /
        // compression attempt instead of leaving it permanently parked by the lock.
        insertCapturedChildren(workspacePath, id);
        const latest = get().byWorkspace[workspacePath];
        if (latest?.id === id && latest.grokStatus === "idle" && !latest.grokSummary && !latest.compressionStopped) {
          runGrokDistillation(workspacePath, id);
        }
      }
    },

    completeHandoffOnSend: (workspacePath, id) => {
      const entry = get().byWorkspace[workspacePath];
      if (!entry || entry.id !== id) return;
      requests.delete(entry.id);
      ultracodeUserToggled.delete(entry.id);
      set((s) => {
        const next = { ...s.byWorkspace };
        delete next[workspacePath];
        return { byWorkspace: next };
      });
      if (entry.archiveSourceOnSend && !entry.sourceArchived) {
        const chatStore = useChatStore.getState();
        const meta =
          chatStore.sessions.find(
            (item) => item.engine === entry.sourceEngine && item.sessionId === entry.sourceSessionId
              && item.workspacePath === entry.workspacePath,
          ) ?? entry.sourceMeta;
        if (meta) {
          void chatStore.archiveSession(meta);
        }
      }
    },
  };
});

/** Convenience entry point for sidebar/header buttons to hand off any settled session. */
export function startHandoffFromSession(
  meta: SessionMeta,
  options?: {
    nextTask?: string;
    archiveSourceOnSend?: boolean;
    initialMode?: HandoffCompressionMode;
    targetEngine?: string;
  },
): void {
  const stateNow = useChatStore.getState();
  const key = sessionKey(meta.engine, meta.sessionId, meta.workspacePath);
  const sourceState = stateNow.bySession[key];
  const activeWorkflowWarning = Boolean(
    sourceState?.nativeTasks?.some(
      (task) => task.kind === "local_workflow" && (task.status === "running" || task.status === "paused"),
    ),
  );
  const title = meta.customTitle || meta.title || meta.sessionId.slice(0, 8);
  useHandoffStore.getState().startHandoff({
    workspacePath: meta.workspacePath,
    sourceEngine: meta.engine,
    sourceSessionId: meta.sessionId,
    sourceTitle: title,
    sourceMeta: meta,
    sourceState,
    targetEngine: options?.targetEngine,
    nextTask: options?.nextTask,
    archiveSourceOnSend: options?.archiveSourceOnSend ?? false,
    initialMode: options?.initialMode,
    activeWorkflowWarning,
  });
}

// Keep sessionStorage synced so reloads restore the overlay card metadata.
useHandoffStore.subscribe((state) => {
  persistPendingHandoffsToSessionStorage(state.byWorkspace);
});

// Participate in live-update runtime checkpoints so pending handoffs survive renderer swaps.
const unregisterHandoffCheckpoint = registerRuntimeCheckpointParticipant({
  id: "session-handoff",
  readiness: () => [],
  capture: () => ({
    version: 1,
    byWorkspace: Object.fromEntries(
      Object.entries(useHandoffStore.getState().byWorkspace).map(([path, entry]) => [
        path,
        serializePendingHandoffEntry(entry),
      ]),
    ),
  }),
  restore(value) {
    const snapshot = value as { version?: unknown; byWorkspace?: unknown } | null;
    if (snapshot?.version !== 1) return;
    useHandoffStore.setState({ byWorkspace: deserializePendingHandoffs(snapshot.byWorkspace) });
  },
});
if (import.meta.hot) import.meta.hot.dispose(unregisterHandoffCheckpoint);

registerPendingHandoffTabGuard((workspacePath, engine) => {
  const entry = useHandoffStore.getState().byWorkspace[workspacePath];
  if (!entry) return false;
  return engine === undefined || entry.targetEngine === engine;
});

registerHandoffResendInterceptor((tab, text) => {
  if (tab.sessionId !== null) return null;
  const entry = useHandoffStore.getState().byWorkspace[tab.workspacePath];
  if (!entry || (entry.targetEngine !== tab.engine && !isHandoffDraft(text, entry))) return null;
  const pendingKey = sessionKey(tab.engine, null, tab.workspacePath);
  let admittedOriginId: string | undefined;
  useHandoffStore.getState().setSending(tab.workspacePath, entry.id, true);
  return {
    hostUserRow: async (row) => {
      admittedOriginId = await admitGeneratedHandoffReturn(entry, row.text, row.runId, tab.workspacePath);
    },
    onRunStarted: (result) => {
      if (admittedOriginId) {
        try { forgetGeneratedHandoffReturn(admittedOriginId); } catch { /* Best-effort cleanup. */ }
      }
      if (useHandoffStore.getState().byWorkspace[tab.workspacePath]?.id !== entry.id) return;
      recordPendingHandoffLineage(
        {
          sourceSessionId: entry.sourceSessionId,
          sourceEngine: entry.sourceEngine,
          sourceWorkspacePath: entry.sourceMeta?.workspacePath || entry.workspacePath,
          sourceTitle: entry.sourceTitle,
          targetEngine: tab.engine,
          targetWorkspacePath: tab.workspacePath,
          pendingKey,
          runId: result.runId,
        },
        result.sessionId,
      );
      useHandoffStore.getState().completeHandoffOnSend(tab.workspacePath, entry.id);
      useChatStore.getState().setDraft(pendingKey, "");
    },
    onFinally: () => {
      useHandoffStore.getState().setSending(tab.workspacePath, entry.id, false);
    },
  };
});

useChatStore.subscribe?.((state, prevState) => {
  // Flush deferred handoff lineage records once a pending tab adopts its native sessionId.
  if (pendingLineageByKey.size > 0 && state.openTabs !== prevState.openTabs) {
    for (const [pendingKey, rec] of [...pendingLineageByKey.entries()]) {
      const resolved = resolveLiveSessionKey(pendingKey, state.openTabs);
      if (resolved !== pendingKey && !resolved.startsWith("new:")) {
        const slash = resolved.indexOf("/");
        if (slash > 0) {
          const targetSessionId = resolved.slice(slash + 1);
          pendingLineageByKey.delete(pendingKey);
          persistHandoffLineageAndNotify(rec, targetSessionId);
        }
      }
    }
  }

  if (state.drafts !== prevState.drafts) {
    try {
      const origins = generatedReturnOrigins();
      const retained = origins.filter(origin => movingHandoffs.has(origin.id) || !workspaceHasDraft(prevState.drafts, origin.workspacePath)
        || workspaceHasDraft(state.drafts, origin.workspacePath));
      if (retained.length !== origins.length) saveGeneratedReturnOrigins(retained);
    } catch { /* Keep corrupt provenance so send admission reports the failure. */ }

    const byWorkspace = useHandoffStore.getState().byWorkspace;
    let patches: Record<string, PendingHandoffSession> | null = null;
    for (const [workspacePath, entry] of Object.entries(byWorkspace)) {
      if (!entry || entry.sending || movingHandoffs.has(entry.id)) continue;
      const key = sessionKey(entry.targetEngine || entry.sourceEngine, null, workspacePath);
      const draft = state.drafts[key] ?? "";
      const detached = draft.length > 0 && !isHandoffDraft(draft, entry);
      if (detached !== entry.draftStructureDetached) {
        patches ??= { ...byWorkspace };
        patches[workspacePath] = { ...entry, draftStructureDetached: detached };
      }
    }
    if (patches) useHandoffStore.setState({ byWorkspace: patches });
  }

  if (state.openTabs === prevState.openTabs && state.active === prevState.active) return;
  const byWorkspace = useHandoffStore.getState().byWorkspace;
  for (const [workspacePath, entry] of Object.entries(byWorkspace)) {
    if (!entry || entry.sending || movingHandoffs.has(entry.id)) continue;
    const prevPendingTabs = prevState.openTabs.filter(
      (t) => t.sessionId === null && t.workspacePath === workspacePath,
    );
    const nextPendingTabs = state.openTabs.filter(
      (t) => t.sessionId === null && t.workspacePath === workspacePath,
    );
    if (prevPendingTabs.length > 0 && nextPendingTabs.length === 0) {
      useHandoffStore.getState().dismissHandoff(workspacePath);
      const promotedToSession =
        state.openTabs.length === prevState.openTabs.length &&
        state.openTabs.some((t) => t.sessionId !== null && t.workspacePath === workspacePath);
      if (!promotedToSession) {
        for (const closedTab of prevPendingTabs) {
          const closedKey = sessionKey(closedTab.engine, null, workspacePath);
          const closedDraft = useChatStore.getState().drafts[closedKey] ?? "";
          if (isHandoffDraft(closedDraft, entry)) {
            useChatStore.getState().setDraft(closedKey, "");
          }
        }
      }
      continue;
    } else if (prevPendingTabs.length === 0 && nextPendingTabs.length > 0) {
      useHandoffStore.getState().dismissHandoff(workspacePath);
      continue;
    }

    // Sync targetEngine & targetClaudeUltracode when the pending handoff tab is
    // retargeted via CliMenu (`setActiveEngine`) or its Ultracode flag changes.
    const ownerTab =
      nextPendingTabs.find((t) => isHandoffDraft(state.drafts[sessionKey(t.engine, null, workspacePath)] ?? "", entry)) ??
      nextPendingTabs.find((t) => t.engine === entry.targetEngine) ??
      (nextPendingTabs.length === 1 ? nextPendingTabs[0] : undefined);
    if (ownerTab) {
      const nextEngine = ownerTab.engine;
      const nextUltracode =
        nextEngine === "claude"
          ? typeof ownerTab.claudeUltracode === "boolean"
            ? ownerTab.claudeUltracode
            : entry.targetClaudeUltracode ?? false
          : null;
      if (nextEngine !== entry.targetEngine || nextUltracode !== entry.targetClaudeUltracode) {
        if (nextEngine === "claude" && ownerTab.claudeUltracode === undefined) {
          applyPendingTabUltracode(workspacePath, nextUltracode === true);
        }
        useHandoffStore.setState((s) => {
          const cur = s.byWorkspace[workspacePath];
          if (!cur || cur.id !== entry.id) return s;
          return {
            byWorkspace: {
              ...s.byWorkspace,
              [workspacePath]: {
                ...cur,
                targetEngine: nextEngine,
                targetClaudeUltracode: nextUltracode,
              },
            },
          };
        });
      }
    }
  }
});
