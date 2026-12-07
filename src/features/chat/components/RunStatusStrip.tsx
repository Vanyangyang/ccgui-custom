import { memo, useEffect, useMemo, useRef, useState } from "react";
import { useTranslation } from "react-i18next";
import type { TFunction } from "i18next";
import Network from "lucide-react/dist/esm/icons/network";
import { cx } from "@/utils/cx";
import { Button } from "@/components/base/buttons/button";
import { useGitStore } from "@/features/git/store";
import { ipc, type GitStatus, type Message, type SwarmSnapshot, type TodoItem } from "@/lib/ipc";
import { useSwarmBoardStore, useSwarmSnapshotCache } from "@/features/swarm/store";
import { shouldShowSwarmStatusPill } from "@/features/swarm/presentation";
import { useChatStore } from "../store";
import { applyConfirmedNativeTaskStop, readNativeTaskStopResult, supportsNativeTasks } from "../store/native-tasks";
import {
  deriveAgentTaskSteps,
  deriveNativeTaskSteps,
  deriveEditedFiles,
  deriveTodoList,
  getNativeStepSilence,
  type AgentTaskStep,
} from "./agent-task-steps";
import { createEditLineStatsBuilder, type EditLineStat } from "./edit-line-stats";
import { formatNativeTaskDisplayLabel } from "./native-command-label";
import { RollingStat } from "./RollingStat";

const EMPTY_MESSAGES: Message[] = [];

/**
 * Run-status strip above the composer, ported from the reference app's
 * Composer run-status interaction contract:
 *
 * - Data surfaces as dashed pills (子代理 / 已编辑) on a toolbar row, not
 *   stacked cards; the right edge holds a chrome toggle that hides the whole
 *   pill row (persisted in localStorage).
 * - Clicking a pill floats its panel ABOVE the strip (absolute, never pushes
 *   the message list). Single-open: clicking another pill switches, clicking
 *   the same pill or pressing Esc collapses.
 * - Pills never auto-hide after a turn completes — counts freeze until a
 *   newer turn contributes fresh data. A panel auto-collapses when its
 *   section's data disappears.
 * - The 已编辑 pill carries line stats (+/−) aggregated over the files this
 *   session edited, counted from the session's own edit tool payloads with
 *   workspace git status as a fallback. Each number rolls like an odometer as
 *   the tally grows (see RollingStat) instead of swapping text.
 */

const CHROME_OPEN_KEY = "ccgui.chat.runStatusChromeOpen";

function readChromeOpen(): boolean {
  try {
    return localStorage.getItem(CHROME_OPEN_KEY) !== "0";
  } catch {
    return true; // storage unavailable (private mode) — default to open
  }
}

function writeChromeOpen(open: boolean) {
  try {
    localStorage.setItem(CHROME_OPEN_KEY, open ? "1" : "0");
  } catch {
    // preference simply doesn't persist
  }
}

type SectionId = "todo" | "subagent" | "files";

function baseName(path: string): string {
  const trimmed = path.replace(/[/\\]+$/, "");
  const idx = Math.max(trimmed.lastIndexOf("/"), trimmed.lastIndexOf("\\"));
  return idx < 0 ? trimmed : trimmed.slice(idx + 1);
}

/** Same shape as the session-derived stat; the two sources are interchangeable
 * at the render layer. */
type FileStat = EditLineStat;

function normalizeSlashes(path: string): string {
  return path.replace(/\\/g, "/");
}

/** Strip the workspace prefix; tool-call paths may be absolute while git
 * status paths are workspace-relative. */
function toWorkspaceRel(path: string, workspacePath: string): string {
  const norm = normalizeSlashes(path);
  const ws = normalizeSlashes(workspacePath).replace(/\/+$/, "");
  if (ws && norm.startsWith(ws + "/")) return norm.slice(ws.length + 1);
  return norm;
}

/** Line stats for the session-edited files. The session's own edit payloads
 * are authoritative: git status misses gitignored targets (`.omp/**`),
 * non-repo workspaces and files already committed mid-session, which is why
 * the pill used to show no numbers at all. Git status is the fallback for
 * files the transcript recorded without usable args. One file may appear in
 * several git status lists (staged + unstaged) — take the per-side max
 * instead of double-counting. `total` is null only when no file resolved a
 * stat from either source, so stats stay hidden rather than showing zeros. */
function collectFileStats(
  files: string[],
  sessionStats: Map<string, FileStat>,
  status: GitStatus | undefined,
  workspacePath: string,
): { perFile: Map<string, FileStat>; total: FileStat | null } {
  const perFile = new Map<string, FileStat>();
  const byRel = new Map<string, FileStat>();
  for (const entry of status
    ? [...status.staged, ...status.unstaged, ...status.untracked]
    : []) {
    const rel = normalizeSlashes(entry.path);
    const prev = byRel.get(rel);
    byRel.set(rel, {
      additions: Math.max(prev?.additions ?? 0, entry.additions ?? 0),
      deletions: Math.max(prev?.deletions ?? 0, entry.deletions ?? 0),
    });
  }
  const total: FileStat = { additions: 0, deletions: 0 };
  let matched = false;
  for (const file of files) {
    const stat = sessionStats.get(file) ?? byRel.get(toWorkspaceRel(file, workspacePath));
    if (!stat) continue;
    matched = true;
    perFile.set(file, stat);
    total.additions += stat.additions;
    total.deletions += stat.deletions;
  }
  return { perFile, total: matched ? total : null };
}

function LineStats({ stat }: { stat: FileStat }) {
  // min-w + justify-end: one-digit values keep the pill from twitching, and a
  // growing digit count pushes leftward instead of shifting the label.
  return (
    <span className="inline-flex items-center gap-1 tabular-nums">
      <RollingStat
        className="min-w-[1.5ch] justify-end text-[var(--color-status-unseen)]"
        prefix="+"
        value={stat.additions}
        data-testid="run-status-edit-additions"
      />
      <RollingStat
        className="min-w-[1.5ch] justify-end text-text-error-primary"
        prefix="−"
        value={stat.deletions}
        data-testid="run-status-edit-deletions"
      />
    </span>
  );
}

function BotIcon() {
  return (
    <svg aria-hidden viewBox="0 0 16 16" className="size-3.5 shrink-0" fill="none" stroke="currentColor" strokeWidth="1.5">
      <rect x="3" y="5" width="10" height="8" rx="2" />
      <path d="M8 2v3M5.5 9h.01M10.5 9h.01" strokeLinecap="round" />
    </svg>
  );
}

function ListChecksIcon() {
  return (
    <svg aria-hidden viewBox="0 0 16 16" className="size-3.5 shrink-0" fill="none" stroke="currentColor" strokeWidth="1.5" strokeLinecap="round" strokeLinejoin="round">
      <path d="M6 4h8M6 8h8M6 12h8" />
      <path d="M2 4l1 1 1.5-1.5M2 8l1 1 1.5-1.5M2 12l1 1 1.5-1.5" />
    </svg>
  );
}

function PencilIcon() {
  return (
    <svg aria-hidden viewBox="0 0 16 16" className="size-3.5 shrink-0" fill="currentColor">
      <path d="M11.013 1.427a1.75 1.75 0 0 1 2.474 0l1.086 1.086a1.75 1.75 0 0 1 0 2.474l-8.61 8.61c-.21.21-.47.364-.756.445l-3.251.93a.75.75 0 0 1-.927-.928l.929-3.25c.081-.286.235-.547.445-.758l8.61-8.61Zm.176 1.237-8.61 8.61a.25.25 0 0 0-.063.108l-.62 2.168 2.168-.62a.25.25 0 0 0 .108-.064l8.61-8.61a.25.25 0 0 0 0-.354l-1.086-1.086a.25.25 0 0 0-.354 0Z" />
    </svg>
  );
}

function PanelTopIcon() {
  return (
    <svg aria-hidden viewBox="0 0 16 16" className="size-3.5" fill="none" stroke="currentColor" strokeWidth="1.5">
      <rect x="2" y="2" width="12" height="12" rx="3" />
      <path d="M2 6h12" />
    </svg>
  );
}

function PanelTopCloseIcon() {
  return (
    <svg aria-hidden viewBox="0 0 16 16" className="size-3.5" fill="none" stroke="currentColor" strokeWidth="1.5">
      <rect x="2" y="2" width="12" height="12" rx="3" />
      <path d="M2 6h12M6.5 12.5 8 11l1.5 1.5" strokeLinecap="round" strokeLinejoin="round" />
    </svg>
  );
}

export function StalledTaskDot({
  testId,
  className,
}: {
  testId?: string;
  className?: string;
}) {
  return (
    <span
      aria-hidden="true"
      data-testid={testId}
      className={cx("inline-flex size-2.5 shrink-0 items-center justify-center", className)}
    >
      <span className="size-1.5 rounded-full bg-amber-500" />
    </span>
  );
}

function formatTaskDuration(ms: number): string {
  const seconds = Math.max(0, Math.floor(ms / 1000));
  if (seconds < 60) return `${seconds}s`;
  const minutes = Math.floor(seconds / 60);
  if (minutes < 60) return `${minutes}m${String(seconds % 60).padStart(2, "0")}s`;
  const hours = Math.floor(minutes / 60);
  return `${hours}h${String(minutes % 60).padStart(2, "0")}m`;
}

function formatWallClockTime(epochMs: number): string {
  const d = new Date(epochMs);
  return `${String(d.getHours()).padStart(2, "0")}:${String(d.getMinutes()).padStart(2, "0")}:${String(d.getSeconds()).padStart(2, "0")}`;
}

export function BreathingDot({
  active = true,
  className,
}: {
  active?: boolean;
  className?: string;
}) {
  if (!active) {
    return (
      <span
        aria-hidden="true"
        className={cx("inline-flex size-2.5 shrink-0 items-center justify-center", className)}
      >
        <span className="size-1.5 rounded-full bg-[var(--color-status-unseen)]" />
      </span>
    );
  }

  return (
    <span
      aria-hidden="true"
      className={cx("relative inline-flex size-2.5 shrink-0 items-center justify-center", className)}
    >
      <span className="absolute inline-flex size-full animate-ping rounded-full bg-blue-400 opacity-75 duration-1000" />
      <span className="relative inline-flex size-1.5 rounded-full bg-blue-500 shadow-[0_0_6px_rgba(59,130,246,0.9)]" />
    </span>
  );
}

function Pill({
  selected,
  running,
  stalled,
  warning,
  label,
  count,
  stats,
  title,
  onClick,
  icon,
}: {
  selected: boolean;
  running?: boolean;
  stalled?: boolean;
  warning?: string;
  label: string;
  count?: string;
  stats?: React.ReactNode;
  title?: string;
  onClick: () => void;
  icon: React.ReactNode;
}) {
  return (
    <button
      type="button"
      role="tab"
      aria-selected={selected}
      title={title}
      onClick={onClick}
      className={cx(
        "flex h-[26px] cursor-pointer items-center gap-1.5 rounded-[5px] border border-dashed px-2 text-caption-1-medium transition-colors duration-150",
        selected
          ? "border-foreground-icon-secondary bg-background-tertiary-default/60 text-text-primary"
          : stalled && !running
            ? "border-amber-500/50 text-text-secondary hover:bg-background-tertiary-default/60"
            : "border-border-button-default text-text-secondary hover:bg-background-tertiary-default/60",
      )}
    >
      {running ? (
        <BreathingDot active={true} className="mr-0.5" />
      ) : stalled ? (
        <StalledTaskDot testId="pill-glyph-stalled" className="mr-0.5" />
      ) : null}
      {icon}
      <span>{label}</span>
      {count ? <span className="tabular-nums text-text-tertiary">{count}</span> : null}
      {warning ? (
        <span data-testid="run-status-stalled-badge" className="text-text-warning-primary">
          {warning}
        </span>
      ) : null}
      {stats}
    </button>
  );
}

function BackIcon() {
  return (
    <svg aria-hidden viewBox="0 0 16 16" className="size-3.5" fill="none" stroke="currentColor" strokeWidth="1.5" strokeLinecap="round" strokeLinejoin="round">
      <path d="M9.5 4 6 8l3.5 4" />
    </svg>
  );
}

/** One task's full assignment, overlaid on the list inside the same panel:
 *  allows drilling down into task details and execution status. */
function TodoStatusGlyph({
  status,
  live,
  wrap = false,
}: {
  status: TodoItem["status"];
  live: boolean;
  /** Row layout wraps the small glyphs in a sized grid cell; the detail
   *  header places them inline. */
  wrap?: boolean;
}) {
  const glyph =
    status === "complete" ? (
      <svg aria-hidden viewBox="0 0 14 14" className="size-3.5">
        <circle cx="7" cy="7" r="7" fill="var(--color-status-unseen)" />
        <path d="M4 7.5 5.646 9.146a.5.5 0 0 0 .708 0L10 5.5" fill="none" stroke="#fff" strokeWidth="1.5" strokeLinecap="round" />
      </svg>
    ) : status === "active" ? (
      <BreathingDot active={live} />
    ) : status === "blocked" ? (
      <span className="size-1.5 rounded-full bg-text-error-primary" />
    ) : (
      <span className="size-3.5 rounded-full border border-dashed border-border-checkbox-default" />
    );
  return wrap ? <span className="grid size-3.5 place-items-center">{glyph}</span> : glyph;
}

/** Status label for the todo list and detail header; `live` decides whether an
 *  active row reads "running" or is still waiting. */
function todoStatusLabel(
  t: TFunction,
  status: TodoItem["status"],
  live: boolean,
): string {
  if (status === "complete") return t("chat.agentStatusDone");
  if (status === "active") return live ? t("chat.agentStatusRunning") : t("chat.todoStatusPending");
  if (status === "blocked") return t("chat.todoStatusBlocked");
  if (status === "dropped") return "";
  return t("chat.todoStatusPending");
}

/** Text tone shared by the todo status label in both layouts. */
function todoStatusTone(status: TodoItem["status"], live: boolean): string {
  if (status === "complete") return "text-[var(--color-status-unseen)]";
  if (status === "blocked") return "text-text-error-primary";
  if (status === "active" && live) return "text-blue-500";
  return "text-text-secondary";
}

/** The detail body: the assignment, phase, live status, and long payloads. */
function TodoDetailFields({
  item,
  statusLabel,
  statusTone,
  native,
}: {
  item: TodoItem;
  statusLabel: string;
  statusTone: string;
  native: boolean;
}) {
  const { t } = useTranslation();
  return (
    <div className="flex flex-col gap-1.5 rounded bg-background-secondary-default p-2 text-caption-1-medium text-text-secondary">
      <div>
        <span className="text-text-tertiary">{t(native ? "chat.nativeTodoPill" : "chat.todoPill")}: </span>
        <span className="text-text-primary select-text font-medium">{item.content}</span>
      </div>
      {item.phase && (
        <div>
          <span className="text-text-tertiary">{t("chat.todoPhase")}: </span>
          <span className="text-text-primary select-text">{item.phase}</span>
        </div>
      )}
      <div>
        <span className="text-text-tertiary">{t("chat.todoExecutionStatus")}: </span>
        <span className={cx("font-medium", statusTone)}>{statusLabel}</span>
      </div>
      {item.reason && (
        <div className="rounded border border-red-500/20 bg-red-500/10 p-1.5 text-text-error-primary">
          <span className="font-medium">{t("chat.todoBlockReason")}: </span>
          <span className="select-text">{item.reason}</span>
        </div>
      )}
      {item.detail && (
        <pre className="max-h-40 overflow-y-auto rounded bg-background-tertiary-default/60 p-1.5 text-[12px] break-words whitespace-pre-wrap text-text-secondary select-text">
          {item.detail}
        </pre>
      )}
    </div>
  );
}

function TodoDetail({
  item,
  live,
  native,
  onBack,
}: {
  item: TodoItem;
  live: boolean;
  native: boolean;
  onBack: () => void;
}) {
  const { t } = useTranslation();
  // Native mode renames the pill to 待办清单 and gives 任务 to the native task
  // list, so this back button must not also read "back to tasks".
  const backLabel = t(native ? "chat.nativeTodoDetailBack" : "chat.todoDetailBack");
  const backRef = useRef<HTMLButtonElement>(null);
  useEffect(() => backRef.current?.focus(), []);

  const statusLabel = todoStatusLabel(t, item.status, live);
  const statusTone = todoStatusTone(item.status, live);
  const running = item.status === "active" && live;

  return (
    <div data-testid="todo-detail-overlay" className="flex flex-col gap-1 p-1">
      <div className="flex items-center gap-1.5 px-1">
        <button
          ref={backRef}
          type="button"
          onClick={onBack}
          aria-label={backLabel}
          title={backLabel}
          className="grid size-6 shrink-0 cursor-pointer place-items-center rounded text-foreground-icon-tertiary hover:bg-background-tertiary-hover hover:text-foreground-icon-primary"
        >
          <BackIcon />
        </button>
        <div className="flex min-w-0 items-center gap-1.5">
          {item.phase && (
            <span className="shrink-0 rounded border border-border-button-default bg-background-tertiary-default px-1.5 py-0.5 text-[11px] font-medium text-text-secondary">
              {item.phase}
            </span>
          )}
          <span className="truncate text-caption-1-medium text-text-primary">{item.content}</span>
        </div>
        <span
          className={cx(
            "ml-auto flex shrink-0 items-center gap-1 text-caption-2-medium",
            statusTone,
            running && "font-medium",
          )}
        >
          <TodoStatusGlyph status={item.status} live={live} />
          <span>{statusLabel}</span>
        </span>
      </div>

      <TodoDetailFields item={item} statusLabel={statusLabel} statusTone={statusTone} native={native} />
    </div>
  );
}

function TodoRows({ items, live, native }: { items: TodoItem[]; live: boolean; native: boolean }) {
  const { t } = useTranslation();
  const [openKey, setOpenKey] = useState<string | null>(null);
  const restoreKey = useRef<string | null>(null);

  useEffect(() => {
    if (openKey !== null) {
      restoreKey.current = openKey;
      return;
    }
    const key = restoreKey.current;
    if (key === null) return;
    restoreKey.current = null;
    for (const button of document.querySelectorAll<HTMLButtonElement>("[data-todo-item-key]")) {
      if (button.dataset.todoItemKey === key) {
        button.focus();
        break;
      }
    }
  }, [openKey]);

  const openItem = openKey ? items.find((item) => (item.id ?? item.content) === openKey) : undefined;
  if (openItem) {
    return (
      <div data-testid="run-status-todos">
        <TodoDetail item={openItem} live={live} native={native} onBack={() => setOpenKey(null)} />
      </div>
    );
  }

  const statusText: Record<TodoItem["status"], string> = {
    pending: t("chat.todoStatusPending"),
    active: live ? t("chat.agentStatusRunning") : t("chat.todoStatusPending"),
    complete: t("chat.agentStatusDone"),
    blocked: t("chat.todoStatusBlocked"),
    dropped: "",
  };
  return (
    <ul className="flex flex-col gap-0.5 p-1" data-testid="run-status-todos">
      {items.map((item) => {
        const itemKey = item.id ?? item.content;
        return (
          <li key={itemKey}>
            <button
              type="button"
              data-todo-item-key={itemKey}
              onClick={() => setOpenKey(itemKey)}
              title={item.content}
              className="grid w-full cursor-pointer grid-cols-[14px_minmax(0,1fr)_auto] items-center gap-2 rounded px-2 py-1.5 text-left transition-colors hover:bg-background-tertiary-default/50"
            >
              <TodoStatusGlyph status={item.status} live={live} wrap />
              <div className="flex min-w-0 items-center gap-1.5">
                {item.phase && (
                  <span className="shrink-0 rounded border border-border-button-default bg-background-tertiary-default px-1 py-0.2 text-[10px] text-text-tertiary">
                    {item.phase}
                  </span>
                )}
                <span
                  className={cx(
                    "truncate text-caption-1-medium",
                    item.status === "complete" ? "text-text-tertiary" : "text-text-primary",
                  )}
                >
                  {item.content}
                </span>
              </div>
              <span
                className={cx(
                  "text-caption-2-medium shrink-0",
                  todoStatusTone(item.status, live),
                  item.status === "active" && live && "font-medium",
                )}
              >
                {statusText[item.status]}
              </span>
            </button>
          </li>
        );
      })}
    </ul>
  );
}

/** One agent's full assignment, overlaid on the list inside the same panel:
 *  task briefs run long, and leaving the strip to read one loses the panel. */
function taskStatusLabel(t: TFunction, step: AgentTaskStep): string {
  if (step.nativeStatus) return t(`chat.nativeTaskStatus.${step.nativeStatus}`);
  return t(step.state === "complete" ? "chat.agentStatusDone" : "chat.agentStatusRunning");
}

function taskStatusTone(step: AgentTaskStep): string {
  if (step.nativeStatus === "failed") return "text-text-error-primary";
  if (step.nativeStatus === "unknown" || step.nativeStatus === "stopped" || step.nativeStatus === "paused") return "text-text-secondary";
  return step.state === "complete" ? "text-[var(--color-status-unseen)]" : "font-medium text-blue-500";
}

/** Native `task_type` values (the CLI's own set, plus the aliases earlier
 * builds emitted) -> i18n key. A Map, so a kind named like an Object.prototype
 * member can never resolve to something that is not a label. */
const NATIVE_TASK_KIND_KEYS = new Map<string, string>([
  ...["bash", "command", "local_bash", "background_command"].map((k) => [k, "chat.nativeTaskCommand"] as const),
  ...["agent", "subagent", "local_agent", "background_agent"].map((k) => [k, "chat.nativeTaskAgent"] as const),
  ...["workflow", "local_workflow"].map((k) => [k, "chat.nativeTaskWorkflow"] as const),
  ...["monitor", "monitor_mcp", "monitor_ws", "local_monitor"].map((k) => [k, "chat.nativeTaskMonitor"] as const),
  ["swarm", "chat.nativeTaskSwarm"],
  ["in_process_teammate", "chat.nativeTaskTeammate"],
  ["remote_agent", "chat.nativeTaskCloudSession"],
  ["mcp_task", "chat.nativeTaskMcp"],
]);

function nativeTaskKindKey(kind: string): string | undefined {
  return NATIVE_TASK_KIND_KEYS.get(kind.trim().toLowerCase().replace(/[\s-]+/g, "_"));
}

interface WorkflowStatsLike {
  totalPhases?: number;
  currentPhase?: number;
  totalAgents: number;
  completedAgents: number;
  failedAgents: number;
  runningAgents: number;
  rateLimited?: boolean;
  workflowName?: string;
}

function readWorkflowStats(task: unknown): WorkflowStatsLike | undefined {
  if (!task || typeof task !== "object") return undefined;
  const stats = (task as { workflowStats?: unknown }).workflowStats;
  if (!stats || typeof stats !== "object") return undefined;
  const candidate = stats as Partial<WorkflowStatsLike>;
  if (
    typeof candidate.totalAgents !== "number" ||
    typeof candidate.completedAgents !== "number" ||
    typeof candidate.failedAgents !== "number" ||
    typeof candidate.runningAgents !== "number"
  ) {
    return undefined;
  }
  return candidate as WorkflowStatsLike;
}

function formatWorkflowStatsInline(t: TFunction, stats: WorkflowStatsLike): string {
  const parts: string[] = [];
  if (stats.currentPhase !== undefined && stats.totalPhases !== undefined && stats.totalPhases > 0) {
    parts.push(
      t("chat.nativeWorkflowPhase", {
        current: stats.currentPhase,
        total: stats.totalPhases,
      }),
    );
  }
  if (stats.totalAgents > 0) {
    parts.push(
      t("chat.nativeWorkflowAgents", {
        completed: stats.completedAgents,
        total: stats.totalAgents,
      }),
    );
  } else if (stats.runningAgents > 0) {
    parts.push(t("chat.nativeWorkflowRunningAgents", { count: stats.runningAgents }));
  }
  if (stats.failedAgents > 0) {
    parts.push(t("chat.nativeWorkflowFailedAgents", { count: stats.failedAgents }));
  }
  if (stats.rateLimited) {
    parts.push(t("chat.nativeWorkflowRateLimited"));
  }
  return parts.join(" · ");
}

function isWorkflowStep(step: AgentTaskStep): boolean {
  return step.nativeKind !== undefined && nativeTaskKindKey(step.nativeKind) === "chat.nativeTaskWorkflow";
}

function taskTypeLabel(t: TFunction, step: AgentTaskStep): string | undefined {
  if (step.nativeKind === undefined) return step.subagentType;
  // Default ("task") and not-yet-mapped kinds share one label: a raw protocol
  // identifier is never shown, and no kind needs a code change to render.
  return t(nativeTaskKindKey(step.nativeKind) ?? "chat.nativeTaskUnknownKind");
}

function TaskStatusGlyph({ step, stalled }: { step: AgentTaskStep; stalled?: boolean }) {
  if (step.nativeStatus === "paused") return <span aria-hidden className="text-caption-1-medium text-text-secondary">Ⅱ</span>;
  if (step.nativeStatus === "failed" || step.nativeStatus === "stopped" || step.nativeStatus === "unknown") {
    return <span aria-hidden className={cx("text-caption-1-medium", taskStatusTone(step))}>
      {step.nativeStatus === "failed" ? "!" : step.nativeStatus === "stopped" ? "■" : "?"}
    </span>;
  }
  // A running ambient observer is neither "in progress" (no ping) nor done
  // (the static dot is the completed green): a neutral hollow ring.
  if (step.state === "active" && step.nativeAmbient) {
    return (
      <span aria-hidden="true" data-testid="task-glyph-ambient" className="inline-flex size-2.5 shrink-0 items-center justify-center">
        <span className="size-1.5 rounded-full border border-text-secondary" />
      </span>
    );
  }
  if (step.state === "active" && stalled) {
    return <StalledTaskDot testId="task-glyph-stalled" />;
  }
  return <BreathingDot active={step.state === "active"} />;
}

type NativeTaskStopState = { pending: boolean; error?: string };
type NativeTaskStopActions = {
  stateFor: (step: AgentTaskStep) => NativeTaskStopState | undefined;
  stop: (step: AgentTaskStep) => void;
};

/** Request feedback survives panel/detail unmounts, but never crosses a
 * session or run. Only native events/confirmed results own task status. */
function useNativeTaskStop(
  sessionKey: string,
  engine: string,
  runId: string | undefined,
  steps: AgentTaskStep[],
): NativeTaskStopActions {
  const { t } = useTranslation();
  const scope = useMemo(() => ({ sessionKey, engine, runId }), [sessionKey, engine, runId]);
  const currentScope = useRef(scope);
  currentScope.current = scope;
  const mounted = useRef(true);
  type Request = NativeTaskStopState & { scope: typeof scope };
  const requestsRef = useRef(new Map<string, Request>());
  const [requests, setRequests] = useState(new Map<string, Request>());
  useEffect(() => {
    mounted.current = true;
    return () => { mounted.current = false; };
  }, []);
  useEffect(() => {
    requestsRef.current.clear();
    setRequests(new Map());
  }, [scope]);

  const eligible = (step: AgentTaskStep) =>
    engine === "claude" && !!sessionKey && !!runId?.trim() && !!step.nativeTaskId?.trim() &&
    (step.nativeStatus === "running" || step.nativeStatus === "paused");
  // Removing a task or receiving a native terminal invalidates its request
  // identity too, so even a subsequent status update cannot revive an old error.
  useEffect(() => {
    let changed = false;
    for (const [taskId, request] of requestsRef.current) {
      if (request.scope !== scope || !steps.some((step) => step.nativeTaskId === taskId && eligible(step))) {
        requestsRef.current.delete(taskId);
        changed = true;
      }
    }
    if (changed) setRequests(new Map(requestsRef.current));
  }, [scope, steps]);

  const liveTask = (taskId: string) => {
    const session = useChatStore.getState().bySession[sessionKey];
    return session?.nativeTaskRunId === runId && session.nativeTasks?.some((task) =>
      task.id === taskId && (task.status === "running" || task.status === "paused"));
  };
  return {
    stateFor: (step) => {
      if (!eligible(step)) return undefined;
      const request = requests.get(step.nativeTaskId!);
      return request?.scope === scope ? request : { pending: false };
    },
    stop: (step) => {
      const taskId = step.nativeTaskId;
      if (!eligible(step) || !taskId || currentScope.current !== scope || !liveTask(taskId)) return;
      // The ref closes the gap before React commits disabled, including a
      // second click delivered in the same event batch.
      const previous = requestsRef.current.get(taskId);
      if (previous?.scope === scope && previous.pending) return;
      const request: Request = { scope, pending: true };
      requestsRef.current.set(taskId, request);
      setRequests(new Map(requestsRef.current));
      const finish = (failed: boolean, error?: unknown) => {
        if (!mounted.current || currentScope.current !== scope || requestsRef.current.get(taskId) !== request) return;
        // Read the store as well as rendered props: a terminal event may have
        // arrived before React commits the corresponding detail update.
        const live = liveTask(taskId);
        if (failed && live) {
          const reason = error instanceof Error ? error.message : error == null ? "" : String(error);
          requestsRef.current.set(taskId, { scope, pending: false, error: reason.trim() || t("chat.nativeTaskStopUnknownError") });
        } else {
          requestsRef.current.delete(taskId);
        }
        setRequests(new Map(requestsRef.current));
      };
      void ipc.stopNativeTask({ runId: runId!, taskId }).then((data) => {
        if (!mounted.current || currentScope.current !== scope || requestsRef.current.get(taskId) !== request) return;
        const result = readNativeTaskStopResult(data, taskId);
        if (!result) {
          finish(true, t("chat.nativeTaskStopInvalidResult"));
          return;
        }
        applyConfirmedNativeTaskStop(useChatStore.setState, sessionKey, runId!, result);
        finish(false);
      }, (error: unknown) => finish(true, error));
    },
  };
}

function SubagentDetail({ step, native, now, taskStop, workflowStats, onOpenSwarmBoard, onBack }: {
  step: AgentTaskStep;
  native: boolean;
  now: number;
  taskStop: NativeTaskStopActions;
  workflowStats?: WorkflowStatsLike;
  onOpenSwarmBoard?: () => void;
  onBack: () => void;
}) {
  const { t, i18n } = useTranslation();
  const displayLabel = native ? formatNativeTaskDisplayLabel(step, i18n.language) : step.label;
  const detailSummary =
    displayLabel !== step.label
      ? step.nativeSummary && step.nativeSummary !== step.label
        ? `${step.label}\n${step.nativeSummary}`
        : step.label
      : step.nativeSummary;
  const backLabel = t(native ? "chat.nativeTaskDetailBack" : "chat.agentDetailBack");
  const typeLabel = taskTypeLabel(t, step);
  const stopState = taskStop.stateFor(step);
  const silence = native ? getNativeStepSilence(step, now) : { stalled: false, quietMs: 0, quietMinutes: 0 };
  const hasTiming = native && (step.nativeStartedAt !== undefined || step.nativeLastProgressAt !== undefined);
  const elapsedEnd = step.nativeStatus === "running" ? now : (step.nativeLastProgressAt ?? now);
  // The row that opened this overlay unmounted with the list; move focus
  // into the overlay instead of dropping it on document.body.
  const backRef = useRef<HTMLButtonElement>(null);
  useEffect(() => backRef.current?.focus(), []);
  return (
    <div data-testid="subagent-detail-overlay" className="flex flex-col gap-1.5 p-1">
      <div className="flex items-center gap-1.5 px-1">
        <button
          ref={backRef}
          type="button"
          onClick={onBack}
          aria-label={backLabel}
          title={backLabel}
          className="grid size-6 shrink-0 cursor-pointer place-items-center rounded text-foreground-icon-tertiary hover:bg-background-tertiary-hover hover:text-foreground-icon-primary"
        >
          <BackIcon />
        </button>
        <div className="flex min-w-0 items-center gap-1.5">
          {typeLabel && (
            <span title={typeLabel} className="max-w-[40%] shrink-0 truncate rounded border border-border-button-default bg-background-tertiary-default px-1.5 py-0.5 text-[11px] font-medium text-text-secondary">
              {typeLabel}
            </span>
          )}
          <span className="truncate text-caption-1-medium text-text-primary">{displayLabel}</span>
        </div>
        <div className="ml-auto flex shrink-0 items-center gap-1.5">
          {silence.stalled && (
            <span data-testid="detail-stalled-badge" className="text-caption-2-medium text-text-warning-primary">
              {t("chat.nativeTaskStalledPill")}
            </span>
          )}
          <span
            className={cx(
              "text-caption-2-medium",
              taskStatusTone(step),
            )}
          >
            {taskStatusLabel(t, step)}
          </span>
        </div>
      </div>
      {hasTiming && (
        <div
          data-testid="native-task-timing"
          className="flex flex-wrap items-center gap-x-3 gap-y-1 px-1 text-caption-1-regular text-text-tertiary tabular-nums"
        >
          {step.nativeStartedAt !== undefined && (
            <span>
              {t("chat.nativeTaskElapsed", {
                duration: formatTaskDuration(Math.max(0, elapsedEnd - step.nativeStartedAt)),
              })}
            </span>
          )}
          {step.nativeLastProgressAt !== undefined && (
            <span>
              {step.nativeStatus === "running"
                ? t("chat.nativeTaskLastOutput", {
                    time: formatWallClockTime(step.nativeLastProgressAt),
                    ago: formatTaskDuration(Math.max(0, now - step.nativeLastProgressAt)),
                  })
                : t("chat.nativeTaskLastOutputAt", {
                    time: formatWallClockTime(step.nativeLastProgressAt),
                  })}
            </span>
          )}
          {silence.stalled && (
            <span className="text-text-warning-primary">
              {t("chat.nativeTaskSilentFor", { minutes: silence.quietMinutes })}
            </span>
          )}
        </div>
      )}
      {workflowStats && (
        <div
          data-testid="workflow-stats-detail"
          className="flex flex-wrap items-center gap-x-2.5 gap-y-1 rounded bg-background-secondary-default px-2 py-1.5 text-caption-1-medium text-text-secondary tabular-nums"
        >
          {workflowStats.workflowName && (
            <span className="font-mono text-text-primary">{workflowStats.workflowName}</span>
          )}
          {workflowStats.currentPhase !== undefined &&
            workflowStats.totalPhases !== undefined &&
            workflowStats.totalPhases > 0 && (
              <span>
                {t("chat.nativeWorkflowPhase", {
                  current: workflowStats.currentPhase,
                  total: workflowStats.totalPhases,
                })}
              </span>
            )}
          {workflowStats.totalAgents > 0 && (
            <span>
              {t("chat.nativeWorkflowAgents", {
                completed: workflowStats.completedAgents,
                total: workflowStats.totalAgents,
              })}
            </span>
          )}
          {workflowStats.runningAgents > 0 && (
            <span className="text-blue-500">
              {t("chat.nativeWorkflowRunningAgents", { count: workflowStats.runningAgents })}
            </span>
          )}
          {workflowStats.failedAgents > 0 && (
            <span className="text-text-error-primary">
              {t("chat.nativeWorkflowFailedAgents", { count: workflowStats.failedAgents })}
            </span>
          )}
          {workflowStats.rateLimited && (
            <span
              data-testid="workflow-rate-limit-notice"
              className="rounded bg-background-tertiary-warning px-1.5 py-0.5 text-caption-2-medium text-text-warning-primary"
            >
              {t("chat.nativeWorkflowRateLimited")}
            </span>
          )}
        </div>
      )}
      {native && (detailSummary || step.nativeProgress || silence.stalled) ? (
        <div className="flex flex-col gap-1.5">
          <pre className="max-h-32 overflow-y-auto rounded bg-background-secondary-default px-2 py-1.5 text-caption-1-medium break-words whitespace-pre-wrap text-text-secondary">
            {detailSummary ?? step.label}
          </pre>
          {step.nativeProgress ? (
            <div className="flex flex-col gap-1">
              <span className="px-1 text-[11px] font-medium text-text-tertiary">
                {t("chat.nativeTaskLogTail")}
              </span>
              <pre
                data-testid="native-task-log-tail"
                className="max-h-40 overflow-y-auto rounded bg-background-secondary-default px-2 py-1.5 text-caption-1-medium break-words whitespace-pre-wrap text-text-secondary"
              >
                {step.nativeProgress}
              </pre>
            </div>
          ) : silence.stalled ? (
            <p className="rounded bg-background-secondary-default px-2 py-1.5 text-caption-1-regular text-text-tertiary">
              {t("chat.nativeTaskNoOutputYet")}
            </p>
          ) : null}
        </div>
      ) : (
        <pre className="max-h-52 overflow-y-auto rounded bg-background-secondary-default px-2 py-1.5 text-caption-1-medium break-words whitespace-pre-wrap text-text-secondary">
          {step.detail ?? step.label}
        </pre>
      )}
      {silence.stalled && (
        <p
          data-testid="native-task-stalled-hint"
          className="rounded border border-amber-500/30 bg-amber-500/10 px-2 py-1.5 text-caption-1-regular text-text-warning-primary"
        >
          {t(stopState ? "chat.nativeTaskStalledHintStopTask" : "chat.nativeTaskStalledHintStopRun", {
            minutes: silence.quietMinutes,
          })}
        </p>
      )}
      {step.nativeKind === "swarm" && onOpenSwarmBoard && (
        <div className="flex items-center px-1 pt-0.5">
          <Button
            size="xs"
            variant="secondary"
            leadingIcon={Network}
            onClick={onOpenSwarmBoard}
          >
            {t("swarm.openFullBoard")}
          </Button>
        </div>
      )}
      {stopState && (
        <div className="flex flex-col items-start gap-1.5 px-1 py-1">
          <Button
            size="xs"
            variant="secondary"
            disabled={stopState.pending}
            aria-busy={stopState.pending}
            className="min-w-28 disabled:opacity-60"
            onClick={() => taskStop.stop(step)}
          >
            {t(stopState.pending ? "chat.nativeTaskStopping" : "chat.nativeTaskStop")}
          </Button>
          {stopState.error && (
            <p role="alert" className="text-caption-1-medium break-words text-text-error-primary select-text">
              {t("chat.nativeTaskStopError", { error: stopState.error })}
            </p>
          )}
        </div>
      )}
    </div>
  );
}

function SubagentRows({ steps, native, now, taskStop, workflowStatsByTaskId, onOpenSwarmBoard }: {
  steps: AgentTaskStep[];
  native: boolean;
  now: number;
  taskStop: NativeTaskStopActions;
  workflowStatsByTaskId: Map<string, WorkflowStatsLike>;
  onOpenSwarmBoard?: () => void;
}) {
  const { t, i18n } = useTranslation();
  // Open detail lives here, not in the strip: closing the panel unmounts this
  // component, so reopening always starts on the list.
  const [openKey, setOpenKey] = useState<string | null>(null);
  // Hand focus back to the row that opened the detail once the list returns.
  const restoreKey = useRef<string | null>(null);
  useEffect(() => {
    if (openKey !== null) {
      restoreKey.current = openKey;
      return;
    }
    const key = restoreKey.current;
    if (key === null) return;
    restoreKey.current = null;
    // No CSS.escape in every webview/jsdom: match by dataset instead.
    for (const button of document.querySelectorAll<HTMLButtonElement>("[data-agent-step-key]")) {
      if (button.dataset.agentStepKey === key) {
        button.focus();
        break;
      }
    }
  }, [openKey]);
  const open = openKey ? steps.find((step) => step.key === openKey) : undefined;
  if (open) return (
    <div data-testid="run-status-subagents">
      <SubagentDetail
        step={open}
        native={native}
        now={now}
        taskStop={taskStop}
        workflowStats={open.nativeTaskId ? workflowStatsByTaskId.get(open.nativeTaskId) : undefined}
        onOpenSwarmBoard={onOpenSwarmBoard}
        onBack={() => setOpenKey(null)}
      />
    </div>
  );
  return (
    <div data-testid="run-status-subagents">
      <ul className="flex flex-col gap-0.5 p-1">
        {steps.map((step) => {
          const complete = step.state === "complete";
          const displayLabel = native ? formatNativeTaskDisplayLabel(step, i18n.language) : step.label;
          const typeLabel = taskTypeLabel(t, step);
          const silence = native ? getNativeStepSilence(step, now) : { stalled: false, quietMs: 0, quietMinutes: 0 };
          const workflow = isWorkflowStep(step);
          const wfStats = workflow && step.nativeTaskId ? workflowStatsByTaskId.get(step.nativeTaskId) : undefined;
          const wfInline = wfStats ? formatWorkflowStatsInline(t, wfStats) : "";
          const progress = native && (step.nativeKind === "subagent" || workflow)
            ? step.nativeProgress ?? (workflow ? step.nativeSummary : undefined)
            : undefined;
          const subagentPreview = wfInline || progress?.split(/\r?\n/).map((line) => line.trim()).find(Boolean);
          return (
            <li key={step.key}>
              <button
                type="button"
                data-agent-step-key={step.key}
                onClick={() => setOpenKey(step.key)}
                title={displayLabel === step.label ? step.label : `${displayLabel} (${step.label})`}
                className="grid w-full cursor-pointer grid-cols-[14px_minmax(0,1fr)_auto] items-center gap-2 rounded px-2 py-1.5 text-left transition-colors hover:bg-background-tertiary-default/50"
              >
                <div className="flex items-center justify-center">
                  <TaskStatusGlyph step={step} stalled={silence.stalled} />
                </div>
                <div className="flex min-w-0 items-center gap-1.5">
                  {typeLabel && (
                    <span title={typeLabel} className="max-w-[40%] shrink-0 truncate rounded border border-border-button-default bg-background-tertiary-default px-1.5 py-0.5 text-[11px] font-medium text-text-secondary">
                      {typeLabel}
                    </span>
                  )}
                  <span
                    className={cx(
                      "truncate text-caption-1-medium",
                      complete ? "text-text-secondary" : "text-text-primary",
                    )}
                  >
                    {wfStats?.workflowName ? `${wfStats.workflowName} · ${displayLabel}` : displayLabel}
                  </span>
                </div>
                <span
                  className={cx(
                    "text-caption-2-medium flex shrink-0 items-center gap-1.5",
                    silence.stalled ? "text-text-warning-primary" : taskStatusTone(step),
                  )}
                >
                  {wfStats?.rateLimited && (
                    <span data-testid="workflow-rate-limit-badge" className="text-text-warning-primary">
                      {t("chat.nativeWorkflowRateLimited")} ·
                    </span>
                  )}
                  {silence.stalled && (
                    <span data-testid="task-row-silent">
                      {t("chat.nativeTaskSilentFor", { minutes: silence.quietMinutes })} ·
                    </span>
                  )}
                  <span className={silence.stalled ? taskStatusTone(step) : undefined}>
                    {taskStatusLabel(t, step)}
                  </span>
                </span>
                {subagentPreview && (
                  <span
                    data-testid={wfInline ? "workflow-stats-preview" : "task-row-progress-preview"}
                    className={cx(
                      "col-span-2 col-start-2 truncate text-caption-2-regular",
                      wfStats && wfStats.failedAgents > 0 ? "text-text-warning-primary" : "text-text-tertiary",
                    )}
                  >
                    {subagentPreview}
                  </span>
                )}
              </button>
            </li>
          );
        })}
      </ul>
    </div>
  );
}

function FileRows({
  files,
  perFile,
  total,
  live,
}: {
  files: string[];
  perFile: Map<string, FileStat>;
  total: FileStat | null;
  live: boolean;
}) {
  const { t } = useTranslation();
  return (
    <div data-testid="run-status-files">
      <div className="flex h-8 items-center gap-1.5 px-2.5 text-caption-1-medium text-text-secondary">
        <span>{t("chat.editedFiles", { count: files.length })}</span>
        {total ? <LineStats stat={total} /> : null}
        {live ? (
          <span className="size-1.5 animate-pulse rounded-full bg-foreground-icon-secondary" />
        ) : null}
      </div>
      <ul className="flex flex-col gap-0.5 px-1 pb-1">
        {files.map((file) => {
          const stat = perFile.get(file);
          return (
            <li
              key={file}
              title={file}
              className="flex h-7 items-center gap-2 rounded px-2 text-caption-1-medium"
            >
              <span className="size-1.5 shrink-0 rounded-full bg-background-quaternary-default" />
              <span className="min-w-0 flex-1 truncate text-text-primary">{baseName(file)}</span>
              {stat && <LineStats stat={stat} />}
            </li>
          );
        })}
      </ul>
    </div>
  );
}

/** Floating panel anchored above the toolbar so it overlays the message
 * list instead of pushing it; collapses via grid-rows animation. */
function RunStatusPanel({
  section,
  steps,
  todos,
  files,
  perFile,
  total,
  live,
  native,
  now,
  taskStop,
  workflowStatsByTaskId,
  onOpenSwarmBoard,
}: {
  section: SectionId | null;
  steps: AgentTaskStep[];
  todos: TodoItem[];
  files: string[];
  perFile: Map<string, FileStat>;
  total: FileStat | null;
  live: boolean;
  native: boolean;
  now: number;
  taskStop: NativeTaskStopActions;
  workflowStatsByTaskId: Map<string, WorkflowStatsLike>;
  onOpenSwarmBoard?: () => void;
}) {
  return (
    <div
      className={cx(
        "absolute inset-x-0 bottom-full z-20 grid transition-[grid-template-rows,opacity] duration-200 ease-out",
        section ? "grid-rows-[1fr] opacity-100" : "pointer-events-none grid-rows-[0fr] opacity-0",
      )}
    >
      <div className="min-h-0 overflow-hidden">
        <div
          role="tabpanel"
          className="mb-1.5 max-h-[min(40vh,280px)] overflow-y-auto rounded-md border border-dashed border-border-button-default bg-background-primary-default shadow-[0_8px_24px_rgba(0,0,0,0.08)]"
        >
          {section === "subagent" && <SubagentRows steps={steps} native={native} now={now} taskStop={taskStop} workflowStatsByTaskId={workflowStatsByTaskId} onOpenSwarmBoard={onOpenSwarmBoard} />}
          {section === "todo" && <TodoRows items={todos} live={live} native={native} />}
          {section === "files" && (
            <FileRows files={files} perFile={perFile} total={total} live={live} />
          )}
        </div>
      </div>
    </div>
  );
}

/** The dashed pill row: one pill per data section, hidden entirely when the
 * section has no data. Counts freeze after a turn completes. */
function RunStatusPills({
  section,
  steps,
  todos,
  files,
  stats,
  streaming,
  native,
  now,
  workflowStatsByTaskId,
  swarmSnapshot,
  swarmTaskRunning,
  onOpenSwarmBoard,
  onToggle,
}: {
  section: SectionId | null;
  steps: AgentTaskStep[];
  todos: TodoItem[];
  files: string[];
  stats: FileStat | null;
  streaming: boolean;
  native: boolean;
  now: number;
  workflowStatsByTaskId: Map<string, WorkflowStatsLike>;
  swarmSnapshot: SwarmSnapshot | null;
  swarmTaskRunning: boolean;
  onOpenSwarmBoard?: () => void;
  onToggle: (id: SectionId) => void;
}) {
  const { t } = useTranslation();
  const completedCount = steps.filter((step) => step.nativeStatus ? step.nativeStatus === "completed" : step.state === "complete").length;
  const nativeRunningCount = native ? steps.filter((step) => step.nativeStatus === "running" && !step.nativeAmbient).length : 0;
  const stalledCount = native ? steps.filter((step) => getNativeStepSilence(step, now).stalled).length : 0;
  const allRunningStalled = nativeRunningCount > 0 && stalledCount === nativeRunningCount;
  const workflows = native ? steps.filter(isWorkflowStep) : [];
  const latestWorkflow = workflows.at(-1);
  const activeWorkflow = workflows.find((step) => step.nativeStatus === "running" && !step.nativeAmbient) ?? latestWorkflow;
  const activeWorkflowStats = activeWorkflow?.nativeTaskId ? workflowStatsByTaskId.get(activeWorkflow.nativeTaskId) : undefined;
  const activeWorkflowInline = activeWorkflowStats ? formatWorkflowStatsInline(t, activeWorkflowStats) : "";
  const workflowRunningCount = workflows.filter((step) => step.nativeStatus === "running" && !step.nativeAmbient).length;
  const workflowPausedCount = workflows.filter((step) => step.nativeStatus === "paused").length;
  let workflowStatus: string | undefined;
  if (workflowRunningCount > 0) {
    const base = t("chat.nativeWorkflowRunningCount", { count: workflowRunningCount });
    workflowStatus = activeWorkflowInline ? `${base} · ${activeWorkflowInline}` : base;
  } else if (workflowPausedCount > 0) {
    workflowStatus = workflowPausedCount === 1
      ? t("chat.nativeTaskStatus.paused")
      : t("chat.nativeWorkflowPausedCount", { count: workflowPausedCount });
  } else if (latestWorkflow) {
    const status = taskStatusLabel(t, latestWorkflow);
    const base = workflows.length === 1 ? status : t("chat.nativeWorkflowLatestStatus", { status });
    workflowStatus = activeWorkflowInline ? `${base} · ${activeWorkflowInline}` : base;
  }
  const workflowOnly = workflows.length > 0 && workflows.length === steps.length;
  const taskCount = nativeRunningCount > 0
    ? `${t("chat.nativeTaskRunningCount", { count: nativeRunningCount })} · ${completedCount}/${steps.length}`
    : `${completedCount}/${steps.length}`;
  // Legacy mode keys off step.state, not completedCount: a historical async
  // launch of unknown status is state "complete" but never counts as completed,
  // so completedCount < steps.length would pulse the pill all turn for a step
  // that is settled history.
  const anyRunning = native
    ? nativeRunningCount > 0 && !allRunningStalled
    : streaming && steps.some((step) => step.state === "active");
  const todosDone = todos.filter((item) => item.status === "complete").length;
  const todosRunning = streaming && todos.some((item) => item.status === "active");
  const swarmActive = Boolean(swarmSnapshot?.summary.isActive || swarmTaskRunning);
  const swarmCount = swarmSnapshot
    ? swarmSnapshot.summary.isActive
      ? t("swarm.pillActive", {
          active: swarmSnapshot.summary.activeWorkers,
          posts: swarmSnapshot.summary.postCount,
        })
      : swarmSnapshot.summary.isDone
        ? t("swarm.pillDone", { posts: swarmSnapshot.summary.postCount })
        : t("swarm.pillPosts", { posts: swarmSnapshot.summary.postCount })
    : undefined;
  return (
    <div className="flex min-w-0 flex-1 flex-wrap items-center gap-1.5" role="tablist">
      {swarmSnapshot && onOpenSwarmBoard && (
        <Pill
          selected={false}
          running={swarmActive}
          stalled={Boolean(swarmSnapshot.summary.stalled && !swarmActive)}
          warning={swarmSnapshot.summary.stalled ? t("swarm.statusStalled") : undefined}
          label={t("chat.nativeTaskSwarm")}
          count={swarmCount}
          title={`${swarmSnapshot.title} · ${t("swarm.openBoard")}`}
          icon={<Network aria-hidden className="size-3.5 shrink-0" />}
          onClick={onOpenSwarmBoard}
        />
      )}
      {todos.length > 0 && (
        <Pill
          selected={section === "todo"}
          running={todosRunning}
          label={t(native ? "chat.nativeTodoPill" : "chat.todoPill")}
          count={`${todosDone}/${todos.length}`}
          icon={<ListChecksIcon />}
          onClick={() => onToggle("todo")}
        />
      )}
      {steps.length > 0 && (
        <Pill
          selected={section === "subagent"}
          running={anyRunning}
          stalled={allRunningStalled}
          warning={stalledCount > 0 ? t("chat.nativeTaskStalledPill") : undefined}
          label={t(workflowOnly ? "chat.nativeTaskWorkflow" : native ? "chat.nativeTasksPill" : "chat.subagentPill")}
          count={workflowOnly
            ? workflowStatus
            : workflowStatus ? `${taskCount} · ${t("chat.nativeTaskWorkflow")} · ${workflowStatus}` : taskCount}
          icon={<BotIcon />}
          onClick={() => onToggle("subagent")}
        />
      )}
      {files.length > 0 && (
        <Pill
          selected={section === "files"}
          label={t("chat.editedPill")}
          title={t("chat.editedFiles", { count: files.length })}
          icon={<PencilIcon />}
          stats={stats ? <LineStats stat={stats} /> : undefined}
          onClick={() => onToggle("files")}
        />
      )}
    </div>
  );
}

/** Right-edge chrome toggle: hides/shows the whole pill row. */
function ChromeToggle({ open, onToggle }: { open: boolean; onToggle: () => void }) {
  const { t } = useTranslation();
  const label = open ? t("chat.runStatusCollapse") : t("chat.runStatusExpand");
  return (
    <button
      type="button"
      onClick={onToggle}
      aria-label={label}
      title={label}
      className="grid size-7 shrink-0 cursor-pointer place-items-center rounded-[5px] border border-dashed border-border-button-default text-foreground-icon-tertiary transition-colors hover:bg-background-tertiary-default/60 hover:text-foreground-icon-secondary"
    >
      {open ? <PanelTopCloseIcon /> : <PanelTopIcon />}
    </button>
  );
}

export const RunStatusStrip = memo(function RunStatusStrip({
  sessionKey,
  engine,
  workspacePath,
  sessionId,
}: {
  sessionKey: string;
  engine: string;
  workspacePath: string;
  sessionId?: string | null;
}) {
  const resolvedSessionId =
    sessionId ??
    (engine === "agy" && sessionKey.startsWith("agy/") ? sessionKey.slice(4) : null);
  const messages = useChatStore((s) =>
    sessionKey ? (s.bySession[sessionKey]?.messages ?? EMPTY_MESSAGES) : EMPTY_MESSAGES,
  );
  const subagentHistory = useChatStore((s) =>
    sessionKey ? (s.bySession[sessionKey]?.subagentHistory ?? EMPTY_MESSAGES) : EMPTY_MESSAGES,
  );
  const streaming = useChatStore((s) =>
    sessionKey ? (s.bySession[sessionKey]?.streaming ?? false) : false,
  );
  const nativeTasks = useChatStore((s) => sessionKey ? s.bySession[sessionKey]?.nativeTasks : undefined);
  const nativeRunId = useChatStore((s) => sessionKey ? s.bySession[sessionKey]?.nativeTaskRunId : undefined);
  const native = supportsNativeTasks(engine) && (nativeTasks !== undefined || Boolean(nativeRunId));
  const swarmCached = useSwarmSnapshotCache((s) =>
    engine === "agy" && resolvedSessionId ? s.bySessionId[resolvedSessionId] : undefined,
  );
  const refreshSwarm = useSwarmSnapshotCache((s) => s.refresh);
  const swarmSnapshot = engine === "agy" ? (swarmCached?.snapshot ?? null) : null;
  const swarmTask = useMemo(
    () => nativeTasks?.find((t) => t.kind === "swarm") ?? null,
    [nativeTasks],
  );
  const swarmTaskProgress = swarmTask?.progress ?? null;
  const swarmTaskStatus = swarmTask?.status ?? null;
  useEffect(() => {
    if (engine !== "agy" || !resolvedSessionId) return;
    void refreshSwarm(resolvedSessionId).catch(() => undefined);
  }, [engine, resolvedSessionId, refreshSwarm, swarmTaskStatus, swarmTaskProgress, streaming]);
  const openSwarmBoard = useMemo(
    () =>
      engine === "agy" && resolvedSessionId
        ? () =>
            useSwarmBoardStore.getState().openBoard({
              sessionId: resolvedSessionId,
              workspacePath,
              engine,
            })
        : undefined,
    [engine, resolvedSessionId, workspacePath],
  );
  const allHistory = useMemo(
    () => (subagentHistory.length ? [...subagentHistory, ...messages] : messages),
    [subagentHistory, messages],
  );
  const steps = useMemo(
    () => native ? deriveNativeTaskSteps(nativeTasks ?? [], nativeRunId ?? "") : deriveAgentTaskSteps(allHistory, streaming, engine),
    [allHistory, streaming, engine, native, nativeTasks, nativeRunId],
  );
  const workflowStatsByTaskId = useMemo(() => {
    const map = new Map<string, WorkflowStatsLike>();
    for (const task of nativeTasks ?? []) {
      const stats = readWorkflowStats(task);
      if (stats) map.set(task.id, stats);
    }
    return map;
  }, [nativeTasks]);
  const hasRunningNativeTask = useMemo(
    () => native && steps.some((step) => step.nativeStatus === "running" && !step.nativeAmbient),
    [native, steps],
  );
  const [now, setNow] = useState(() => Date.now());
  useEffect(() => {
    if (!hasRunningNativeTask) return;
    setNow(Date.now());
    const timer = window.setInterval(() => setNow(Date.now()), 1000);
    return () => window.clearInterval(timer);
  }, [hasRunningNativeTask]);

  const taskStop = useNativeTaskStop(sessionKey, engine, nativeRunId, steps);
  const files = useMemo(() => deriveEditedFiles(messages), [messages]);
  const todos = useMemo(() => deriveTodoList(allHistory), [allHistory]);
  const buildEditLineStats = useMemo(createEditLineStatsBuilder, [sessionKey]);
  const sessionStats = useMemo(() => buildEditLineStats(messages), [buildEditLineStats, messages]);

  // git line stats are the fallback for files the session recorded without an
  // edit payload; force-refresh when the turn settles.
  const gitStatus = useGitStore((s) =>
    workspacePath ? s.statusByWorkspace[workspacePath] : undefined,
  );
  const refreshGit = useGitStore((s) => s.refresh);
  useEffect(() => {
    if (!workspacePath || files.length === 0) return;
    void refreshGit(workspacePath, !streaming).catch(() => undefined);
  }, [workspacePath, streaming, files.length, refreshGit]);
  const { perFile, total } = useMemo(
    () => collectFileStats(files, sessionStats, gitStatus, workspacePath),
    [files, sessionStats, gitStatus, workspacePath],
  );

  const [chromeOpen, setChromeOpen] = useState(readChromeOpen);
  const [section, setSection] = useState<SectionId | null>(null);

  // A section whose data vanished collapses itself.
  // Render-time adjustment (React re-renders before paint): an effect would
  // flash the stale panel for a frame first.
  const sectionData: Record<SectionId, number> = {
    todo: todos.length,
    subagent: steps.length,
    files: files.length,
  };
  if (section && sectionData[section] === 0) setSection(null);

  // Esc collapses the open panel.
  useEffect(() => {
    if (!section) return;
    const onKey = (event: KeyboardEvent) => {
      if (event.key === "Escape") setSection(null);
    };
    window.addEventListener("keydown", onKey);
    return () => window.removeEventListener("keydown", onKey);
  }, [section]);

  const hasOtherStripItems = steps.length > 0 || files.length > 0 || todos.length > 0;
  const showSwarmPill = shouldShowSwarmStatusPill({
    swarmSnapshot,
    hasCurrentTurnSwarmTask: swarmTask !== null,
    hasOtherStripItems,
  });

  if (!hasOtherStripItems && !showSwarmPill) return null;

  const toggleSection = (id: SectionId) =>
    setSection((current) => (current === id ? null : id));
  const toggleChrome = () => {
    setSection(null);
    const next = !chromeOpen;
    writeChromeOpen(next);
    setChromeOpen(next);
  };

  return (
    <div className="relative" data-testid="run-status-strip">
      <RunStatusPanel
        section={section}
        steps={steps}
        todos={todos}
        files={files}
        perFile={perFile}
        total={total}
        live={streaming}
        native={native}
        now={now}
        taskStop={taskStop}
        workflowStatsByTaskId={workflowStatsByTaskId}
        onOpenSwarmBoard={openSwarmBoard}
      />
      <div className="flex min-h-7 items-center gap-1.5">
        {chromeOpen ? (
          <RunStatusPills
            section={section}
            steps={steps}
            todos={todos}
            files={files}
            stats={total}
            streaming={streaming}
            native={native}
            now={now}
            workflowStatsByTaskId={workflowStatsByTaskId}
            swarmSnapshot={showSwarmPill ? swarmSnapshot : null}
            swarmTaskRunning={swarmTaskStatus === "running"}
            onOpenSwarmBoard={openSwarmBoard}
            onToggle={toggleSection}
          />
        ) : (
          <div className="flex-1" />
        )}
        <ChromeToggle open={chromeOpen} onToggle={toggleChrome} />
      </div>
    </div>
  );
});
