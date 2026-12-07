import { useEffect, useState } from "react";
import { useTranslation } from "react-i18next";
import Archive from "lucide-react/dist/esm/icons/archive";
import ArchiveRestore from "lucide-react/dist/esm/icons/archive-restore";
import ArrowRight from "lucide-react/dist/esm/icons/arrow-right";
import Check from "lucide-react/dist/esm/icons/check";
import CircleAlert from "lucide-react/dist/esm/icons/circle-alert";
import Copy from "lucide-react/dist/esm/icons/copy";
import ExternalLink from "lucide-react/dist/esm/icons/external-link";
import Loader2 from "lucide-react/dist/esm/icons/loader-2";
import RefreshCw from "lucide-react/dist/esm/icons/refresh-cw";
import RotateCcw from "lucide-react/dist/esm/icons/rotate-ccw";
import Square from "lucide-react/dist/esm/icons/square";
import X from "lucide-react/dist/esm/icons/x";
import { Button } from "@/components/base/buttons/button";
import { Switch } from "@/components/base/switch/switch";
import { requestCliMenuOpen } from "@/components/application/ai-chat/cli-menu";
import { EFFORT_LABEL_KEYS, type EffortLevel } from "@/components/application/ai-chat/effort-levels";
import { CLI_DISPLAY_NAMES } from "@/components/foundations/icons/engine-brands";
import { EngineIcon } from "@/components/foundations/icons/engine-icon";
import { useCopied } from "@/hooks/use-copied";
import { cx } from "@/utils/cx";
import { sessionKey, useChatStore, type ActiveSession } from "../store";
import { useHandoffStore } from "../session-cleanup";
import { HandoffCompressionControls } from "./HandoffCompressionControls";
import { HandoffChildrenControl } from "./HandoffChildrenControl";
import { HandoffWorkspaceControl } from "./HandoffWorkspaceControl";

const PROGRESS_PHASES = ["reading", "segments", "merging", "verifying"] as const;
const PHASE_INDEX: Record<(typeof PROGRESS_PHASES)[number], number> = {
  reading: 0,
  segments: 1,
  merging: 2,
  verifying: 3,
};

const ERROR_MARKER_RE = /\n\n\[handoff-[a-z0-9_-]+\]\n/;

function splitHandoffError(raw: string): { summary: string; detail: string | null } {
  const match = ERROR_MARKER_RE.exec(raw);
  if (!match || match.index === undefined) return { summary: raw, detail: null };
  const summary = raw.slice(0, match.index).trim();
  const detail = raw.slice(match.index + match[0].length).trim();
  return {
    summary: summary || raw,
    detail: detail || null,
  };
}

function formatHandoffDuration(ms: number): string {
  const safe = Math.max(0, ms);
  if (safe < 60_000) return `${(safe / 1000).toFixed(1)}s`;
  const totalSec = Math.floor(safe / 1000);
  const minutes = Math.floor(totalSec / 60);
  const seconds = totalSec % 60;
  return `${minutes}:${String(seconds).padStart(2, "0")}`;
}

function formatBytesCompact(bytes: number): string {
  if (!Number.isFinite(bytes) || bytes < 0) return "0 B";
  if (bytes < 1024) return `${bytes} B`;
  if (bytes < 1024 * 1024) return `${(bytes / 1024).toFixed(bytes < 10 * 1024 ? 1 : 0)} KB`;
  return `${(bytes / (1024 * 1024)).toFixed(2)} MB`;
}

export function HandoffOverlayCard({
  active,
  model,
  effort,
  claudeUltracode,
}: {
  active: ActiveSession | null;
  model?: string;
  effort?: string;
  claudeUltracode?: boolean;
}) {
  const { t } = useTranslation();
  const workspacePath = active?.sessionId === null ? active.workspacePath : "";
  const entry = useHandoffStore((s) => (workspacePath ? s.byWorkspace[workspacePath] : undefined));
  const retryGrok = useHandoffStore((s) => s.retryGrok);
  const stopCompression = useHandoffStore((s) => s.stopCompression);
  const recompressSelectedChildren = useHandoffStore((s) => s.recompressSelectedChildren);
  const lowerCompressionEffort = useHandoffStore((s) => s.lowerCompressionEffort);
  const setCompressionMode = useHandoffStore((s) => s.setCompressionMode);
  const fallbackToDetailed = useHandoffStore((s) => s.fallbackToDetailed);
  const reinsertSummary = useHandoffStore((s) => s.reinsertSummary);
  const setTargetClaudeUltracode = useHandoffStore((s) => s.setTargetClaudeUltracode);
  const setArchiveSourceOnSend = useHandoffStore((s) => s.setArchiveSourceOnSend);
  const archiveSourceNow = useHandoffStore((s) => s.archiveSourceNow);
  const restoreSourceNow = useHandoffStore((s) => s.restoreSourceNow);
  const dismissHandoff = useHandoffStore((s) => s.dismissHandoff);
  const activeEngine = useChatStore((s) => s.activeEngine);

  const [elapsedMs, setElapsedMs] = useState(0);
  const { copied: diagnosticCopied, copy: copyDiagnostic } = useCopied();

  const isQueuedRerun = Boolean(entry?.queuedRerunPending);
  const isActivelyCompressing = Boolean(
    entry &&
      !isQueuedRerun &&
      (entry.grokStatus === "running" ||
        (entry.compressionRunning === true &&
          entry.mode === "grok" &&
          !entry.compressionStopped &&
          !entry.childrenSelectionModified &&
          entry.grokStartedAt != null)),
  );

  useEffect(() => {
    if (!entry || !isActivelyCompressing || !entry.grokStartedAt) {
      setElapsedMs(0);
      return;
    }
    const start = entry.grokStartedAt;
    setElapsedMs(Math.max(0, Date.now() - start));
    const timer = window.setInterval(() => {
      setElapsedMs(Math.max(0, Date.now() - start));
    }, 200);
    return () => window.clearInterval(timer);
  }, [entry?.id, isActivelyCompressing, entry?.grokStartedAt]);

  if (!active || active.sessionId !== null || !entry) return null;
  // Strict pending-tab ownership: never mount a workspace's handoff card onto
  // an unrelated pending tab of a different engine in the same workspace.
  if (entry.targetEngine && entry.targetEngine !== active.engine) return null;

  const targetEngine = active.engine || activeEngine || entry.sourceEngine;
  const sourceEngineName = CLI_DISPLAY_NAMES[entry.sourceEngine] ?? entry.sourceEngine;
  const targetEngineName = CLI_DISPLAY_NAMES[targetEngine] ?? targetEngine;
  const shortId = entry.sourceSessionId.slice(0, 8);
  const paneScopeKey = sessionKey(active.engine, active.sessionId, active.workspacePath);
  const hasRealDuration =
    entry.grokDurationMs != null && Number.isFinite(entry.grokDurationMs) && entry.grokDurationMs > 0;
  const doneDuration = hasRealDuration ? formatHandoffDuration(entry.grokDurationMs!) : null;
  const runningDuration = formatHandoffDuration(elapsedMs);
  const progress = entry.grokProgress;
  const currentPhaseIdx = progress ? PHASE_INDEX[progress.phase] : -1;
  const progressLabel =
    progress?.phase === "reading"
      ? t("chat.handoffProgressReading")
      : progress?.phase === "segments"
        ? t("chat.handoffProgressSegments", {
            completed: progress.completed ?? 0,
            total: progress.total ?? 0,
          })
        : progress?.phase === "merging"
          ? t("chat.handoffProgressMerging", {
              round: progress.round ?? 1,
              completed: progress.completed ?? 0,
              total: progress.total ?? 0,
            })
          : progress?.phase === "verifying"
            ? t("chat.handoffProgressVerifying")
            : t("chat.handoffGrokRunning");
  const timing = progress?.timing;
  const callsTooltip =
    timing && timing.modelCalls > 0
      ? t("chat.handoffProgressCallsTooltip", {
          completed: timing.completedModelCalls,
          started: timing.modelCalls,
          active: timing.activeModelCalls,
        })
      : undefined;

  const isHighEffort =
    entry.mode === "grok" &&
    entry.compressionSelection?.engine !== "cursor" &&
    (entry.compressionSelection?.effort === "xhigh" ||
      entry.compressionSelection?.effort === "max" ||
      entry.compressionSelection?.effort === "ultra");

  const parsedError =
    entry.mode === "grok" && entry.grokStatus === "error" && entry.grokError
      ? splitHandoffError(entry.grokError)
      : null;

  const preflight = entry.preflight ?? null;
  const budgetRatioPct =
    preflight && preflight.budgetBytes > 0
      ? Math.min(999, Math.round((preflight.visibleBytes / preflight.budgetBytes) * 100))
      : null;

  const sourceUsedUltracode = Boolean(
    entry.sourceMeta?.claudeUltracode ||
      entry.sourceState?.claudeUltracode ||
      preflight?.sourceClaudeUltracode ||
      preflight?.hasWorkflowRuns,
  );
  const targetUltracodeEnabled = Boolean(
    entry.targetClaudeUltracode ?? active.claudeUltracode ?? claudeUltracode ?? false,
  );

  const effortLabelKey =
    effort && effort in EFFORT_LABEL_KEYS ? EFFORT_LABEL_KEYS[effort as EffortLevel] : undefined;
  const effortDisplay = effortLabelKey ? t(effortLabelKey) : effort;

  const childrenLoading = entry.childrenStatus === "loading";
  const selectionDirty = Boolean(
    entry.compressionSelectionDirty &&
      entry.mode === "grok" &&
      !isActivelyCompressing &&
      !isQueuedRerun &&
      entry.grokStatus === "idle",
  );

  const handleRetry = (bypassCache = false) => {
    if (entry.sending || childrenLoading) return;
    if (entry.compressionStopped || entry.childrenSelectionModified) {
      recompressSelectedChildren(workspacePath);
    } else {
      retryGrok(workspacePath, bypassCache ? { bypassCache: true } : undefined);
    }
  };

  const handleFallbackDetailed = () => {
    if (entry.sending) return;
    if (fallbackToDetailed) fallbackToDetailed(workspacePath);
    else setCompressionMode(workspacePath, "detailed");
  };

  const handleViewSource = async () => {
    if (entry.sourceArchived) {
      await restoreSourceNow(workspacePath);
      if (useHandoffStore.getState().byWorkspace[workspacePath]?.sourceArchived) return;
    }
    void useChatStore
      .getState()
      .selectSession(entry.sourceEngine, entry.sourceSessionId, entry.workspacePath);
  };

  return (
    <div className="mx-auto w-full max-w-3xl">
      <section
        data-testid="handoff-overlay-card"
        aria-label={t("chat.handoffBannerTitle")}
        aria-busy={childrenLoading || isActivelyCompressing || isQueuedRerun}
        className="flex min-w-0 flex-col gap-2 rounded-xl border border-border-button-default bg-background-secondary-default px-3 py-2.5 shadow-xs"
      >
        {/* Top Row: Source session identity + Live model compression status + Dismiss */}
        <header className="flex min-w-0 flex-wrap items-center justify-between gap-2">
          <div className="flex min-w-0 flex-1 items-center gap-2">
            <span className="shrink-0 rounded-md bg-background-tertiary-default px-1.5 py-0.5 font-mono text-caption-1-medium text-text-secondary">
              /handoff
            </span>
            <span className="min-w-0 truncate text-body-2-medium text-text-primary">
              {t("chat.handoffFromSession", { title: entry.sourceTitle })}
            </span>
            <span className="shrink-0 rounded-sm bg-background-tertiary-default px-1.5 py-px font-mono text-caption-2-medium text-text-tertiary">
              {entry.sourceEngine}/{shortId}
            </span>
            <button
              type="button"
              data-testid="handoff-view-source-btn"
              onClick={() => void handleViewSource()}
              className="inline-flex shrink-0 cursor-pointer items-center gap-1 rounded-md px-1.5 py-0.5 text-caption-1-medium text-text-secondary transition-colors duration-150 hover:bg-background-primary-hover hover:text-text-primary"
            >
              <ExternalLink className="size-3" aria-hidden />
              <span>{t("chat.handoffViewSource")}</span>
            </button>
          </div>

          <div className="flex min-w-0 max-w-full flex-wrap items-center gap-1.5">
            <div
              data-testid="handoff-grok-status"
              data-grok-status={entry.grokStatus}
              className="flex min-w-0 max-w-full flex-wrap items-center gap-1.5"
            >
              {isQueuedRerun ? (
                <span
                  data-testid="handoff-queued-rerun-status"
                  className="inline-flex items-center gap-1.5 rounded-full bg-background-tertiary-warning px-2 py-0.5 text-caption-1-medium text-text-warning-primary"
                >
                  <Loader2 className="size-3 animate-spin" aria-hidden />
                  <span>{t("chat.handoffQueuedRerunPending")}</span>
                </span>
              ) : isActivelyCompressing ? (
                <>
                  <span
                    title={callsTooltip}
                    className="inline-flex items-center gap-1.5 rounded-full bg-background-tertiary-warning px-2 py-0.5 text-caption-1-medium text-text-warning-primary tabular-nums"
                  >
                    <Loader2 className="size-3 animate-spin" aria-hidden />
                    <span>
                      {progressLabel} ({runningDuration})
                    </span>
                  </span>
                  {timing && timing.modelCalls > 0 && (
                    <span
                      data-testid="handoff-calls-count"
                      title={callsTooltip}
                      className="inline-flex items-center rounded-full bg-background-tertiary-default px-2 py-0.5 text-caption-2-medium text-text-secondary tabular-nums"
                    >
                      {t("chat.handoffProgressCallsInline", {
                        completed: timing.completedModelCalls,
                        started: timing.modelCalls,
                        active: timing.activeModelCalls,
                      })}
                    </span>
                  )}
                  <button
                    type="button"
                    data-testid="handoff-grok-stop-btn"
                    disabled={entry.sending === true}
                    onClick={() => stopCompression(workspacePath)}
                    title={t(entry.sending ? "chat.handoffSendingLock" : "chat.handoffGrokStopDesc")}
                    className="inline-flex cursor-pointer items-center gap-1 rounded-md border border-border-button-default bg-background-primary-default px-2 py-0.5 text-caption-1-medium text-text-secondary transition-colors duration-150 hover:bg-background-secondary-hover hover:text-text-primary disabled:cursor-wait disabled:opacity-60"
                  >
                    <Square className="size-2.5 fill-current" aria-hidden />
                    <span>{t("chat.handoffGrokStop")}</span>
                  </button>
                </>
              ) : entry.mode !== "grok" ? null : entry.grokStatus === "done" ? (
                <>
                  <span className="inline-flex items-center gap-1 rounded-full bg-background-tertiary-default px-2 py-0.5 text-caption-1-medium text-notification-success-foreground tabular-nums">
                    <Check className="size-3" aria-hidden />
                    <span>
                      {doneDuration
                        ? t("chat.handoffGrokDone", { seconds: doneDuration.replace(/s$/, "") })
                        : t("chat.handoffGrokDoneNoDuration")}
                    </span>
                  </span>
                  <button
                    type="button"
                    data-testid="handoff-grok-retry-btn"
                    disabled={entry.sending || childrenLoading}
                    onClick={() => handleRetry(true)}
                    title={t(entry.sending ? "chat.handoffSendingLock" : "chat.handoffGrokRetry")}
                    className="inline-flex cursor-pointer items-center gap-1 rounded-md px-1.5 py-0.5 text-caption-1-medium text-text-tertiary transition-colors duration-150 hover:bg-background-primary-hover hover:text-text-primary disabled:cursor-wait disabled:opacity-60"
                  >
                    <RefreshCw className="size-3" aria-hidden />
                    <span>{t("chat.handoffGrokRetry")}</span>
                  </button>
                </>
              ) : entry.grokStatus === "idle" || entry.grokStatus === "error" || entry.grokStatus === "stale" ? (
                <>
                  {(entry.grokStatus !== "idle" || entry.compressionStopped || selectionDirty) && (
                    <span
                      data-testid={selectionDirty ? "handoff-selection-dirty-hint" : undefined}
                      title={entry.grokError ?? undefined}
                      className={cx(
                        "inline-flex items-center gap-1 rounded-full px-2 py-0.5 text-caption-1-regular",
                        selectionDirty
                          ? "bg-background-tertiary-warning text-text-warning-primary"
                          : "bg-background-tertiary-default text-text-tertiary",
                      )}
                    >
                      <span>
                        {t(
                          selectionDirty
                            ? "chat.handoffSelectionChangedHint"
                            : entry.grokStatus === "stale"
                              ? "chat.handoffGrokStale"
                              : entry.grokStatus === "error"
                                ? "chat.handoffGrokFailed"
                                : "chat.handoffGrokStopped",
                        )}
                      </span>
                    </span>
                  )}
                  {!childrenLoading && (
                    <button
                      type="button"
                      data-testid="handoff-grok-retry-btn"
                      disabled={entry.sending}
                      title={entry.sending ? t("chat.handoffSendingLock") : undefined}
                      onClick={() => handleRetry(entry.grokStatus === "error")}
                      className="inline-flex cursor-pointer items-center gap-1 rounded-md px-1.5 py-0.5 text-caption-1-medium text-text-secondary transition-colors duration-150 hover:bg-background-primary-hover hover:text-text-primary disabled:cursor-wait disabled:opacity-60"
                    >
                      <RefreshCw className="size-3" aria-hidden />
                      <span>{t("chat.handoffGrokRetry")}</span>
                    </button>
                  )}
                </>
              ) : null}
            </div>

            <span aria-hidden className="mx-0.5 h-3.5 w-px shrink-0 bg-border-secondary" />

            <Button
              variant="ghost"
              size="xs"
              iconOnly
              leadingIcon={X}
              aria-label={t("chat.handoffDismiss")}
              title={t("chat.handoffDismiss")}
              data-testid="handoff-dismiss-btn"
              onClick={() => dismissHandoff(workspacePath)}
            />
          </div>
        </header>

        {/* Compact 4-stage progress stepper while actively compressing */}
        {isActivelyCompressing && (
          <ol
            data-testid="handoff-progress-stepper"
            aria-label={t("chat.handoffProgressStepperLabel")}
            className="flex flex-wrap items-center gap-1.5 text-caption-2-medium"
          >
            {PROGRESS_PHASES.map((phase, idx) => {
              const done = currentPhaseIdx > idx;
              const current = currentPhaseIdx === idx || (currentPhaseIdx === -1 && idx === 0);
              const labelKey =
                phase === "reading"
                  ? "chat.handoffStepReading"
                  : phase === "segments"
                    ? "chat.handoffStepSegments"
                    : phase === "merging"
                      ? "chat.handoffStepMerging"
                      : "chat.handoffStepVerifying";
              return (
                <li key={phase} className="inline-flex items-center gap-1">
                  {idx > 0 && <span aria-hidden className="text-text-tertiary">→</span>}
                  <span
                    data-step-state={done ? "done" : current ? "active" : "pending"}
                    className={cx(
                      "inline-flex items-center gap-1 rounded px-1.5 py-0.5",
                      done
                        ? "bg-background-tertiary-default text-notification-success-foreground"
                        : current
                          ? "bg-background-tertiary-warning text-text-warning-primary"
                          : "text-text-tertiary",
                    )}
                  >
                    {done && <Check className="size-2.5" aria-hidden />}
                    <span>{t(labelKey)}</span>
                  </span>
                </li>
              );
            })}
          </ol>
        )}

        {/* Preflight summary strip: size, budget ratio, segments, Ultracode workflows */}
        {(entry.preflightStatus === "loading" || preflight) && (
          <div
            data-testid="handoff-preflight-strip"
            className="flex min-w-0 flex-wrap items-center gap-x-2 gap-y-1 text-caption-2-regular text-text-tertiary tabular-nums"
          >
            {entry.preflightStatus === "loading" && !preflight ? (
              <span>{t("chat.handoffPreflightLoading")}</span>
            ) : preflight ? (
              <>
                <span>{t("chat.handoffPreflightMessages", { count: preflight.messageCount })}</span>
                <span>·</span>
                <span
                  className={cx(
                    preflight.exceedsBudget
                      ? "font-medium text-text-error-primary"
                      : preflight.nearBudgetLimit
                        ? "font-medium text-text-warning-primary"
                        : undefined,
                  )}
                >
                  {t("chat.handoffPreflightSize", {
                    size: formatBytesCompact(preflight.visibleBytes),
                    budget: formatBytesCompact(preflight.budgetBytes),
                    pct: budgetRatioPct ?? 0,
                  })}
                </span>
                {preflight.estimatedSegments > 0 && (
                  <>
                    <span>·</span>
                    <span>{t("chat.handoffPreflightSegments", { count: preflight.estimatedSegments })}</span>
                  </>
                )}
                {preflight.hasWorkflowRuns && preflight.workflowRunCount > 0 && (
                  <>
                    <span>·</span>
                    <span className="text-text-secondary">
                      {t("chat.handoffPreflightWorkflows", { count: preflight.workflowRunCount })}
                    </span>
                  </>
                )}
                {preflight.exceedsBudget && (
                  <span className="text-text-error-primary">
                    {t("chat.handoffPreflightExceedsBudget")}
                  </span>
                )}
                {!preflight.exceedsBudget && preflight.nearBudgetLimit && (
                  <span className="text-text-warning-primary">
                    {t("chat.handoffPreflightNearBudget")}
                  </span>
                )}
              </>
            ) : null}
          </div>
        )}

        {/* Active Ultracode workflow snapshot warning */}
        {entry.activeWorkflowWarning && (
          <p
            role="status"
            data-testid="handoff-active-workflow-warning"
            className="flex items-center gap-1.5 rounded-lg bg-background-tertiary-warning px-2.5 py-1 text-caption-1-regular text-text-warning-primary"
          >
            <CircleAlert className="size-3.5 shrink-0" aria-hidden />
            <span>{t("chat.handoffActiveWorkflowWarning")}</span>
          </p>
        )}

        {/* Cross-engine Ultracode notice when moving from Ultracode to non-Claude target */}
        {sourceUsedUltracode && targetEngine !== "claude" && (
          <p
            role="status"
            data-testid="handoff-ultracode-cross-engine-hint"
            className="rounded-lg bg-background-tertiary-default px-2.5 py-1 text-caption-1-regular text-text-secondary"
          >
            {t("chat.handoffUltracodeCrossEngineHint")}
          </p>
        )}

        {/* Detached draft structure recovery banner */}
        {entry.draftStructureDetached && reinsertSummary && (
          <div
            role="status"
            data-testid="handoff-detached-banner"
            className="flex flex-wrap items-center justify-between gap-2 rounded-lg bg-background-tertiary-warning px-2.5 py-1 text-caption-1-regular text-text-warning-primary"
          >
            <span>{t("chat.handoffDetachedHint")}</span>
            <button
              type="button"
              data-testid="handoff-reinsert-summary-btn"
              disabled={entry.sending === true}
              onClick={() => reinsertSummary(workspacePath)}
              className="inline-flex shrink-0 cursor-pointer items-center gap-1 rounded-md border border-border-button-default bg-background-primary-default px-2 py-0.5 text-caption-1-medium text-text-primary transition-colors duration-150 hover:bg-background-secondary-hover disabled:cursor-wait disabled:opacity-60"
            >
              <RotateCcw className="size-3" aria-hidden />
              <span>{t("chat.handoffReinsertSummary")}</span>
            </button>
          </div>
        )}

        {/* Structured error headline + one-click recovery bar + collapsible technical diagnostics */}
        {parsedError && (
          <div className="flex min-w-0 flex-col gap-1.5 rounded-lg border border-border-button-default bg-background-primary-default/70 px-2.5 py-2">
            <p
              role="status"
              data-testid="handoff-compression-error"
              className="whitespace-pre-wrap break-words text-caption-1-regular text-text-warning-primary"
            >
              {parsedError.summary}
            </p>
            <div data-testid="handoff-error-actions" className="flex flex-wrap items-center gap-1.5">
              {!childrenLoading && (
                <button
                  type="button"
                  data-testid="handoff-error-retry-btn"
                  disabled={entry.sending === true}
                  onClick={() => handleRetry(true)}
                  className="inline-flex cursor-pointer items-center gap-1 rounded-md border border-border-button-default bg-background-primary-default px-2 py-0.5 text-caption-1-medium text-text-primary transition-colors duration-150 hover:bg-background-secondary-hover disabled:cursor-wait disabled:opacity-60"
                >
                  <RefreshCw className="size-3" aria-hidden />
                  <span>{t("chat.handoffRetryBypassCache")}</span>
                </button>
              )}
              <button
                type="button"
                data-testid="handoff-fallback-detailed-btn"
                disabled={entry.sending === true}
                onClick={handleFallbackDetailed}
                className="inline-flex cursor-pointer items-center gap-1 rounded-md border border-border-button-default bg-background-primary-default px-2 py-0.5 text-caption-1-medium text-text-secondary transition-colors duration-150 hover:bg-background-secondary-hover hover:text-text-primary disabled:cursor-wait disabled:opacity-60"
              >
                <span>{t("chat.handoffFallbackToDetailed")}</span>
              </button>
              {isHighEffort && (
                <button
                  type="button"
                  disabled={entry.sending === true}
                  onClick={() => lowerCompressionEffort(workspacePath, "medium")}
                  className="inline-flex cursor-pointer items-center gap-1 rounded-md border border-border-button-default bg-background-primary-default px-2 py-0.5 text-caption-1-medium text-text-secondary transition-colors duration-150 hover:bg-background-secondary-hover hover:text-text-primary disabled:cursor-wait disabled:opacity-60"
                >
                  <span>{t("chat.handoffUseMediumEffortAndRetry")}</span>
                </button>
              )}
              <button
                type="button"
                data-testid="handoff-copy-diagnostic-btn"
                onClick={() => copyDiagnostic(entry.grokError ?? parsedError.summary)}
                className="ml-auto inline-flex cursor-pointer items-center gap-1 rounded-md px-1.5 py-0.5 text-caption-2-medium text-text-tertiary transition-colors duration-150 hover:bg-background-secondary-hover hover:text-text-primary"
              >
                {diagnosticCopied ? (
                  <Check className="size-3 text-notification-success-foreground" aria-hidden />
                ) : (
                  <Copy className="size-3" aria-hidden />
                )}
                <span>{t(diagnosticCopied ? "common.copied" : "chat.handoffCopyDiagnostic")}</span>
              </button>
            </div>
            {parsedError.detail && (
              <details
                data-testid="handoff-compression-error-details"
                className="text-caption-2-regular text-text-tertiary"
              >
                <summary className="cursor-pointer select-none hover:text-text-secondary">
                  {t("chat.handoffErrorTechnicalDetails")}
                </summary>
                <pre className="mt-1 max-h-28 overflow-auto rounded bg-background-secondary-default p-1.5 font-mono text-[11px] whitespace-pre-wrap [overflow-wrap:anywhere] text-text-secondary select-text">
                  {parsedError.detail}
                </pre>
              </details>
            )}
          </div>
        )}

        <HandoffChildrenControl workspacePath={workspacePath} entry={entry} />

        <HandoffWorkspaceControl workspacePath={workspacePath} entry={entry} />
        {entry.compressionRunning && (entry.mode !== "grok" || entry.compressionStopped) && (
          <p role="status" data-testid="handoff-stopping-hint" className="text-caption-1-regular text-text-tertiary">
            {t(
              entry.compressionStopped
                ? "chat.handoffStoppingHint"
                : "crossSession.managedHandoffCompressionDiscardHint",
            )}
          </p>
        )}

        {/* Bottom Row: Compression Mode Controls + Takeover Engine/Model/Ultracode + Source Session Archive Control */}
        <div className="flex min-w-0 flex-wrap items-center justify-between gap-2">
          <HandoffCompressionControls
            workspacePath={workspacePath}
            mode={entry.mode}
            compressionModel={entry.compressionModel}
            compressionSelection={entry.compressionSelection}
            sending={entry.sending === true}
            compressionRunning={entry.compressionRunning === true && !entry.compressionStopped}
            showQuickDowngrade={
              entry.mode === "grok" &&
              (isActivelyCompressing || entry.grokStatus === "error" || entry.compressionStopped === true)
            }
          />
          {entry.compressionPreferenceError && (
            <p role="status" className="text-caption-1-regular text-text-warning-primary">
              {t("chat.handoffPreferenceSaveFailed")}
            </p>
          )}
          {isHighEffort && (
            <div
              data-testid="handoff-high-effort-hint"
              className="flex flex-wrap items-center justify-between gap-2 rounded-lg bg-background-tertiary-default px-2.5 py-1 text-caption-1-regular text-text-secondary"
            >
              <span>
                {t("chat.handoffHighEffortHint", {
                  effort:
                    entry.compressionSelection?.effort === "xhigh"
                      ? t("chat.effortXhigh")
                      : entry.compressionSelection?.effort === "max"
                        ? t("chat.effortMax")
                        : t("chat.effortUltra"),
                })}
              </span>
              <button
                type="button"
                data-testid="handoff-lower-effort-btn"
                disabled={entry.sending === true}
                onClick={() => lowerCompressionEffort(workspacePath, "medium")}
                className="shrink-0 cursor-pointer rounded-md border border-border-button-default bg-background-primary-default px-2 py-0.5 text-caption-1-medium text-text-primary transition-colors duration-150 hover:bg-background-secondary-hover disabled:cursor-wait disabled:opacity-60"
              >
                {t(
                  isActivelyCompressing
                    ? "chat.handoffUseMediumEffort"
                    : "chat.handoffUseMediumEffortAndRetry",
                )}
              </button>
            </div>
          )}

          {/* Right side: Takeover Engine/Model/Effort/Ultracode Switcher + Archive Source Controls */}
          <div className="flex flex-wrap items-center gap-2">
            <button
              type="button"
              data-testid="handoff-switch-engine-btn"
              disabled={entry.sending}
              title={entry.sending ? t("chat.handoffSendingLock") : undefined}
              onClick={() => requestCliMenuOpen(paneScopeKey)}
              className="inline-flex min-w-0 max-w-full cursor-pointer flex-wrap items-center gap-1.5 rounded-lg border border-border-button-default bg-background-primary-default px-2 py-0.5 text-caption-1-medium text-text-primary transition-colors duration-150 hover:bg-background-secondary-hover disabled:cursor-wait disabled:opacity-60"
            >
              <EngineIcon engine={entry.sourceEngine} size={13} className="shrink-0" />
              <span className="text-text-tertiary">{sourceEngineName}</span>
              <ArrowRight className="size-3 text-text-tertiary" aria-hidden />
              <EngineIcon engine={targetEngine} size={13} className="shrink-0" />
              <span>{targetEngineName}</span>
              {model && (
                <span className="max-w-32 truncate text-text-secondary">
                  · {model}
                </span>
              )}
              {effortDisplay && (
                <span className="text-text-secondary">
                  · {effortDisplay}
                </span>
              )}
              {targetEngine === "claude" && targetUltracodeEnabled && (
                <span className="rounded-sm bg-background-tertiary-default px-1 py-px text-caption-2-medium text-text-primary">
                  Ultracode
                </span>
              )}
              <span className="text-text-tertiary">
                ({t("chat.handoffSwitchEngineBtn")})
              </span>
            </button>

            {targetEngine === "claude" && setTargetClaudeUltracode && (
              <div className="inline-flex items-center rounded-lg border border-border-button-default bg-background-primary-default px-2 py-0.5">
                <Switch
                  size="sm"
                  data-testid="handoff-target-ultracode-switch"
                  isSelected={targetUltracodeEnabled}
                  isDisabled={entry.sending === true}
                  onChange={(checked) => setTargetClaudeUltracode(workspacePath, checked)}
                >
                  <span className="text-caption-1-medium text-text-secondary">
                    {t("chat.handoffTargetUltracode")}
                  </span>
                </Switch>
              </div>
            )}

            {entry.sourceArchived ? (
              <button
                type="button"
                data-testid="handoff-restore-source-btn"
                onClick={() => void restoreSourceNow(workspacePath)}
                className="inline-flex cursor-pointer items-center gap-1 rounded-lg border border-border-button-default bg-background-primary-default px-2 py-0.5 text-caption-1-medium text-text-secondary transition-colors duration-150 hover:bg-background-secondary-hover hover:text-text-primary"
              >
                <ArchiveRestore className="size-3" aria-hidden />
                <span>
                  {t("chat.handoffSourceArchived")} · {t("chat.handoffRestoreSource")}
                </span>
              </button>
            ) : (
              <div className="inline-flex items-center gap-1">
                <label className="inline-flex cursor-pointer items-center gap-1.5 rounded-md px-1.5 py-0.5 text-caption-1-regular text-text-secondary select-none hover:bg-background-primary-hover">
                  <input
                    type="checkbox"
                    data-testid="handoff-archive-on-send-checkbox"
                    checked={entry.archiveSourceOnSend}
                    onChange={(e) =>
                      setArchiveSourceOnSend(workspacePath, e.target.checked)
                    }
                    className="size-3.5 cursor-pointer rounded border-border-button-default accent-background-brand-solid-default"
                  />
                  <span>{t("chat.handoffArchiveOnSend")}</span>
                </label>
                <button
                  type="button"
                  data-testid="handoff-archive-now-btn"
                  onClick={() => void archiveSourceNow(workspacePath)}
                  title={t("chat.handoffArchiveNow")}
                  className="inline-flex cursor-pointer items-center gap-1 rounded-md px-1.5 py-0.5 text-caption-1-medium text-text-tertiary transition-colors duration-150 hover:bg-background-primary-hover hover:text-text-primary"
                >
                  <Archive className="size-3" aria-hidden />
                  <span>{t("chat.handoffArchiveNow")}</span>
                </button>
              </div>
            )}
          </div>
        </div>
      </section>
    </div>
  );
}
