/**
 * Antigravity CLI (`/swarm board` / `Alt+S`) live board overlay.
 *
 * Parity with `agy` `/swarm board`:
 * - Collapsible live Overview (`plan.json`: goal, N/M task progress, workstream threads)
 * - 3-pane workspace: Roster (members + live state/actions) · Posts feed (channels + search + filter) · Message detail (Markdown + screenshots)
 * - Member live activity inspector (`O`) reading bounded worker `transcript.jsonl`
 * - Keyboard navigation: `[` / `]` step posts, `F` follow, `Z` zoom detail, `O` inspect member, `Esc` back/close
 */
import { useCallback, useEffect, useMemo, useRef, useState } from "react";
import { useTranslation } from "react-i18next";
import Network from "lucide-react/dist/esm/icons/network";
import RefreshCw from "lucide-react/dist/esm/icons/refresh-cw";
import X from "lucide-react/dist/esm/icons/x";
import Radio from "lucide-react/dist/esm/icons/radio";
import Copy from "lucide-react/dist/esm/icons/copy";
import Check from "lucide-react/dist/esm/icons/check";
import Maximize2 from "lucide-react/dist/esm/icons/maximize-2";
import Minimize2 from "lucide-react/dist/esm/icons/minimize-2";
import Search from "lucide-react/dist/esm/icons/search";
import Activity from "lucide-react/dist/esm/icons/activity";
import AlertTriangle from "lucide-react/dist/esm/icons/alert-triangle";
import Hash from "lucide-react/dist/esm/icons/hash";
import ImageIcon from "lucide-react/dist/esm/icons/image";
import { Button } from "@/components/base/buttons/button";
import { CenteredSpinner, EmptyState } from "@/components/base/empty-state";
import { ActionFeedbackIcon, useActionFeedback } from "@/components/base/action-feedback";
import { ModalShell } from "@/components/dialogs";
import Markdown from "@/features/chat/components/Markdown";
import { openChatLink } from "@/features/chat/chat-link-navigation";
import { BreathingDot } from "@/features/chat/components/RunStatusStrip";
import { useChatStore, sessionKey } from "@/features/chat/store";
import { shortcutActions, resolveShortcut } from "@/features/shortcuts/actions";
import { formatShortcutForPlatform } from "@/features/shortcuts/shortcuts";
import { useShortcutsStore } from "@/features/shortcuts/store";
import { useCopied } from "@/hooks/use-copied";
import { cx } from "@/utils/cx";
import type { SwarmMemberSnapshot, SwarmPost, SwarmSnapshot } from "@/lib/ipc";
import { useSwarmBoardStore, useSwarmSnapshotCache } from "./store";
import { SwarmOverview } from "./SwarmOverview";
import { SwarmMemberDetailPane } from "./SwarmMemberDetailPane";
import {
  SwarmMemberStatusIcon,
  formatSwarmPostPreview,
  getMemberStateLabelKey,
  getMemberUnreadInfo,
} from "./presentation";

const POLL_ACTIVE_MS = 1500;
const POLL_IDLE_MS = 5000;

function isTypingTarget(target: EventTarget | null): boolean {
  if (!(target instanceof HTMLElement)) return false;
  const tag = target.tagName;
  return tag === "INPUT" || tag === "TEXTAREA" || target.isContentEditable;
}

function formatPostClock(raw: string): string {
  const parts = raw.trim().split(/\s+/);
  return parts.length >= 2 ? parts[1] : raw;
}

export function SwarmBoardModal() {
  const open = useSwarmBoardStore((s) => s.open);
  if (!open) return null;
  return <SwarmBoardBody />;
}

function SwarmBoardBody() {
  const { t } = useTranslation();
  const closeBoard = useSwarmBoardStore((s) => s.closeBoard);
  const targetSessionId = useSwarmBoardStore((s) => s.targetSessionId);
  const targetWorkspacePath = useSwarmBoardStore((s) => s.targetWorkspacePath);
  const targetEngine = useSwarmBoardStore((s) => s.targetEngine);

  const active = useChatStore((s) => s.active);
  const sessions = useChatStore((s) => s.sessions);
  const selectSession = useChatStore((s) => s.selectSession);

  const resolvedEngine = targetEngine ?? active?.engine ?? null;
  const resolvedSessionId = targetSessionId ?? active?.sessionId ?? null;
  const resolvedWorkspace = targetWorkspacePath ?? active?.workspacePath ?? "";
  const activeKey =
    resolvedEngine && resolvedSessionId && resolvedWorkspace
      ? sessionKey(resolvedEngine, resolvedSessionId, resolvedWorkspace)
      : "";
  const isStreaming = useChatStore((s) =>
    activeKey ? Boolean(s.bySession[activeKey]?.streaming) : false,
  );

  const shortcutValues = useShortcutsStore((s) => s.values);
  const shortcutLabel = useMemo(() => {
    const action = shortcutActions.find((a) => a.id === "openSwarmBoard");
    const raw = action ? resolveShortcut(action, shortcutValues) : "alt+s";
    return formatShortcutForPlatform(raw ?? "alt+s");
  }, [shortcutValues]);

  const cached = useSwarmSnapshotCache((s) =>
    resolvedSessionId ? s.bySessionId[resolvedSessionId] : undefined,
  );
  const refreshCache = useSwarmSnapshotCache((s) => s.refresh);

  const [loading, setLoading] = useState(!cached);
  const [loadError, setLoadError] = useState<string | null>(null);
  const [memberFilter, setMemberFilter] = useState<string | null>(null);
  const [channelFilter, setChannelFilter] = useState<string>("all");
  const [searchQuery, setSearchQuery] = useState("");
  const [selectedSeq, setSelectedSeq] = useState<number | null>(null);
  const [follow, setFollow] = useState(true);
  const [zoomed, setZoomed] = useState(false);
  const [inspectMemberName, setInspectMemberName] = useState<string | null>(null);

  const refreshAction = useActionFeedback({ spin: true });
  const { copied, copy } = useCopied();
  const feedEndRef = useRef<HTMLDivElement>(null);

  const snapshot: SwarmSnapshot | null = cached?.snapshot ?? null;

  const isEligibleSession = resolvedEngine === "agy" && Boolean(resolvedSessionId);
  const pollMs = snapshot?.summary.isActive || isStreaming ? POLL_ACTIVE_MS : POLL_IDLE_MS;

  // Initial load + adaptive live polling; ignore stale replies if target switches.
  useEffect(() => {
    if (!isEligibleSession || !resolvedSessionId) {
      setLoading(false);
      setLoadError(null);
      return;
    }
    let cancelled = false;
    const runFetch = async (initial: boolean) => {
      if (initial && !useSwarmSnapshotCache.getState().bySessionId[resolvedSessionId]) {
        setLoading(true);
      }
      try {
        await refreshCache(resolvedSessionId);
        if (!cancelled) setLoadError(null);
      } catch (err: unknown) {
        if (!cancelled) {
          setLoadError(err instanceof Error ? err.message : String(err));
        }
      } finally {
        if (!cancelled && initial) setLoading(false);
      }
    };
    void runFetch(true);
    const timer = window.setInterval(() => void runFetch(false), pollMs);
    return () => {
      cancelled = true;
      window.clearInterval(timer);
    };
  }, [isEligibleSession, resolvedSessionId, refreshCache, pollMs]);

  const filteredPosts = useMemo(() => {
    if (!snapshot) return [];
    const q = searchQuery.trim().toLowerCase();
    const memberLower = memberFilter?.toLowerCase() ?? null;
    return snapshot.posts.filter((post) => {
      if (channelFilter !== "all" && post.channel !== channelFilter) return false;
      if (memberLower) {
        const isAuthor = post.agent.toLowerCase() === memberLower;
        const isMentioned = post.mentions.some(
          (m) => m.toLowerCase() === memberLower || m.toLowerCase() === "all",
        );
        if (!isAuthor && !isMentioned) return false;
      }
      if (q) {
        const hay = `${post.agent} ${post.text} #${post.seq} ${post.channel}`.toLowerCase();
        if (!hay.includes(q)) return false;
      }
      return true;
    });
  }, [snapshot, channelFilter, memberFilter, searchQuery]);

  // Keep selected post synchronized with follow mode or valid fallback.
  useEffect(() => {
    if (filteredPosts.length === 0) {
      setSelectedSeq(null);
      return;
    }
    if (follow) {
      const latest = filteredPosts[filteredPosts.length - 1];
      setSelectedSeq(latest.seq);
      return;
    }
    if (selectedSeq === null || !filteredPosts.some((p) => p.seq === selectedSeq)) {
      setSelectedSeq(filteredPosts[filteredPosts.length - 1].seq);
    }
  }, [filteredPosts, follow, selectedSeq]);

  // Auto-scroll posts list to bottom when following new posts.
  const latestVisibleSeq = filteredPosts.length
    ? filteredPosts[filteredPosts.length - 1].seq
    : 0;
  useEffect(() => {
    if (follow && latestVisibleSeq > 0) {
      feedEndRef.current?.scrollIntoView({ block: "nearest" });
    }
  }, [follow, latestVisibleSeq]);

  const selectedPost: SwarmPost | null = useMemo(() => {
    if (selectedSeq === null) return filteredPosts[filteredPosts.length - 1] ?? null;
    return filteredPosts.find((p) => p.seq === selectedSeq) ?? null;
  }, [filteredPosts, selectedSeq]);

  const inspectedMember: SwarmMemberSnapshot | null = useMemo(() => {
    if (!inspectMemberName || !snapshot) return null;
    return snapshot.members.find((m) => m.name === inspectMemberName) ?? null;
  }, [inspectMemberName, snapshot]);

  const handleManualRefresh = useCallback(() => {
    if (!resolvedSessionId || refreshAction.feedback === "running") return;
    void refreshAction
      .start(async () => {
        await refreshCache(resolvedSessionId);
        setLoadError(null);
      })
      .catch((err: unknown) => {
        setLoadError(err instanceof Error ? err.message : String(err));
      });
  }, [resolvedSessionId, refreshAction, refreshCache]);

  const handleToggleMemberFilter = useCallback((name: string) => {
    setMemberFilter((prev) => (prev === name ? null : name));
    setInspectMemberName(null);
  }, []);

  const stepPost = useCallback(
    (delta: -1 | 1) => {
      if (filteredPosts.length === 0) return;
      const idx = selectedPost
        ? filteredPosts.findIndex((p) => p.seq === selectedPost.seq)
        : filteredPosts.length - 1;
      const nextIdx = Math.min(filteredPosts.length - 1, Math.max(0, idx + delta));
      const target = filteredPosts[nextIdx];
      if (target) {
        setFollow(false);
        setSelectedSeq(target.seq);
        setInspectMemberName(null);
      }
    },
    [filteredPosts, selectedPost],
  );

  // Board-local shortcuts matching AGY CLI `/swarm board`: `[` `]` `f` `z` `o` `Esc`.
  useEffect(() => {
    const onKeyDown = (event: KeyboardEvent) => {
      if (event.metaKey || event.ctrlKey || event.altKey) return;
      if (event.key === "Escape") {
        if (inspectMemberName) {
          event.preventDefault();
          event.stopPropagation();
          setInspectMemberName(null);
          return;
        }
        if (zoomed) {
          event.preventDefault();
          event.stopPropagation();
          setZoomed(false);
          return;
        }
        return;
      }
      if (isTypingTarget(event.target)) return;
      const key = event.key.toLowerCase();
      if (key === "[") {
        event.preventDefault();
        stepPost(-1);
      } else if (key === "]") {
        event.preventDefault();
        stepPost(1);
      } else if (key === "f") {
        event.preventDefault();
        setFollow((v) => !v);
      } else if (key === "z") {
        event.preventDefault();
        setZoomed((v) => !v);
      } else if (key === "o" && snapshot) {
        const candidate = memberFilter ?? selectedPost?.agent ?? null;
        if (candidate && snapshot.members.some((m) => m.name === candidate)) {
          event.preventDefault();
          setInspectMemberName((prev) => (prev === candidate ? null : candidate));
        }
      }
    };
    window.addEventListener("keydown", onKeyDown, true);
    return () => window.removeEventListener("keydown", onKeyDown, true);
  }, [inspectMemberName, zoomed, stepPost, snapshot, memberFilter, selectedPost]);

  const memberSessionMeta = useMemo(() => {
    if (!inspectedMember) return null;
    return (
      sessions.find(
        (s) => s.engine === "agy" && s.sessionId === inspectedMember.conversationId,
      ) ?? null
    );
  }, [inspectedMember, sessions]);

  const handleOpenMemberConversation = useCallback(() => {
    if (!memberSessionMeta) return;
    closeBoard();
    void selectSession(
      memberSessionMeta.engine,
      memberSessionMeta.sessionId,
      memberSessionMeta.workspacePath,
    );
  }, [memberSessionMeta, closeBoard, selectSession]);

  return (
    <ModalShell
      onClose={closeBoard}
      label={t("swarm.boardTitle")}
      className="w-[min(1180px,95vw)] p-0"
      dialogClassName="flex h-[min(84vh,780px)] min-h-0 flex-col overflow-hidden"
    >
      {/* Header */}
      <header className="flex shrink-0 items-center gap-2 border-b border-separator-border px-4 py-3">
        <Network aria-hidden className="size-4 shrink-0 text-foreground-icon-secondary" />
        <div className="flex min-w-0 flex-1 items-center gap-2">
          <h3 className="truncate text-title-3-medium text-text-primary">
            {snapshot ? snapshot.title : t("swarm.boardTitle")}
          </h3>
          {snapshot && (
            <span
              data-testid="swarm-board-status-badge"
              className={cx(
                "inline-flex shrink-0 items-center gap-1.5 rounded-md border px-2 py-0.5 text-caption-2-medium",
                snapshot.summary.isActive
                  ? "border-blue-500/30 bg-blue-500/10 text-blue-500"
                  : snapshot.summary.stalled
                    ? "border-amber-500/30 bg-amber-500/10 text-text-warning-primary"
                    : snapshot.summary.isDone
                      ? "border-[var(--color-status-unseen)]/30 bg-[var(--color-status-unseen)]/10 text-[var(--color-status-unseen)]"
                      : "border-separator-border bg-background-secondary-default text-text-secondary",
              )}
            >
              {snapshot.summary.isActive && <BreathingDot active={true} />}
              {snapshot.summary.isActive
                ? t("swarm.statusActive", { count: snapshot.summary.activeWorkers })
                : snapshot.summary.stalled
                  ? t("swarm.statusStalled")
                  : snapshot.summary.isDone
                    ? t("swarm.statusDone")
                    : t("swarm.statusWaiting", { count: snapshot.summary.waitingWorkers })}
            </span>
          )}
          {snapshot && (
            <span className="hidden shrink-0 text-caption-1-regular tabular-nums text-text-tertiary sm:inline">
              {t("swarm.postsCount", { count: snapshot.summary.postCount })}
            </span>
          )}
        </div>

        <div className="flex shrink-0 items-center gap-1.5">
          {snapshot && (
            <Button
              variant={follow ? "primary" : "secondary"}
              size="small"
              title={t("swarm.followTooltip")}
              onClick={() => setFollow((v) => !v)}
            >
              <Radio aria-hidden className="size-3.5" />
              <span>{t(follow ? "swarm.followOn" : "swarm.followOff")}</span>
            </Button>
          )}
          {isEligibleSession && (
            <Button
              variant="secondary"
              size="small"
              disabled={loading || refreshAction.feedback === "running"}
              onClick={handleManualRefresh}
            >
              <ActionFeedbackIcon icon={RefreshCw} feedback={refreshAction.feedback} spin />
              <span>{t("common.refresh")}</span>
            </Button>
          )}
          <Button
            variant="ghost"
            size="small"
            iconOnly
            leadingIcon={X}
            aria-label={t("common.close")}
            title={t("common.close")}
            onClick={closeBoard}
          />
        </div>
      </header>

      {/* Body */}
      <div className="flex min-h-0 flex-1 flex-col gap-2.5 overflow-hidden p-3">
        {!resolvedEngine ? (
          <EmptyState className="my-auto py-12">
            <p className="text-body-2-regular text-text-secondary">{t("swarm.emptyNoSession")}</p>
          </EmptyState>
        ) : resolvedEngine !== "agy" ? (
          <EmptyState className="my-auto py-12">
            <p className="max-w-md text-center text-body-2-regular text-text-secondary">
              {t("swarm.emptyUnsupportedEngine")}
            </p>
          </EmptyState>
        ) : !resolvedSessionId ? (
          <EmptyState className="my-auto py-12">
            <p className="max-w-md text-center text-body-2-regular text-text-secondary">
              {t("swarm.emptyNoSwarm", { shortcut: shortcutLabel })}
            </p>
          </EmptyState>
        ) : loading && !snapshot ? (
          <CenteredSpinner className="my-auto py-12" />
        ) : loadError && !snapshot ? (
          <EmptyState className="my-auto py-12">
            <p role="alert" className="text-body-2-regular text-text-error-primary">
              {t("swarm.loadFailed", { error: loadError })}
            </p>
          </EmptyState>
        ) : !snapshot ? (
          <EmptyState className="my-auto py-12">
            <p className="max-w-md text-center text-body-2-regular text-text-secondary">
              {t("swarm.emptyNoSwarm", { shortcut: shortcutLabel })}
            </p>
          </EmptyState>
        ) : (
          <>
            {loadError && (
              <p role="alert" className="shrink-0 rounded-lg border border-red-500/25 bg-red-500/10 px-3 py-1.5 text-caption-1-regular text-text-error-primary">
                {t("swarm.loadFailed", { error: loadError })}
              </p>
            )}

            {snapshot.plan && !zoomed && (
              <SwarmOverview
                plan={snapshot.plan}
                members={snapshot.members}
                summary={snapshot.summary}
                selectedMember={memberFilter}
                onSelectMember={handleToggleMemberFilter}
              />
            )}

            <div className="flex min-h-0 flex-1 gap-2.5 overflow-hidden">
              {/* Pane 1: Roster */}
              {!zoomed && (
                <aside
                  data-testid="swarm-roster"
                  className="flex w-56 shrink-0 flex-col overflow-hidden rounded-2lg border border-separator-border bg-background-secondary-default/50 lg:w-64"
                >
                  <div className="flex shrink-0 items-center justify-between border-b border-separator-border px-3 py-2">
                    <span className="text-caption-1-medium text-text-secondary">
                      {t("swarm.rosterHeading")}
                    </span>
                    <span className="text-caption-2-regular tabular-nums text-text-tertiary">
                      {snapshot.members.length}
                    </span>
                  </div>
                  <div className="min-h-0 flex-1 overflow-y-auto p-1.5">
                    <button
                      type="button"
                      onClick={() => {
                        setMemberFilter(null);
                        setInspectMemberName(null);
                      }}
                      className={cx(
                        "mb-1 flex w-full cursor-pointer items-center justify-between rounded-lg px-2 py-1.5 text-left text-caption-1-medium transition-colors duration-150",
                        memberFilter === null
                          ? "bg-background-tertiary-default text-text-primary"
                          : "text-text-secondary hover:bg-background-tertiary-default/60 hover:text-text-primary",
                      )}
                    >
                      <span>{t("swarm.allMembers")}</span>
                      <span className="text-caption-2-regular tabular-nums text-text-tertiary">
                        {snapshot.summary.postCount}
                      </span>
                    </button>

                    <ul className="flex flex-col gap-0.5">
                      {snapshot.members.map((member) => {
                        const activeFilter = memberFilter === member.name;
                        const inspecting = inspectMemberName === member.name;
                        const roleTag =
                          member.role === "coordinator"
                            ? t("swarm.roleCoordinator")
                            : member.name.toLowerCase().startsWith("monitor")
                              ? t("swarm.roleMonitor")
                              : member.name.toLowerCase().startsWith("narrator")
                                ? t("swarm.roleNarrator")
                                : null;
                        const unread = getMemberUnreadInfo(member, snapshot);
                        const stateLabelKey = getMemberStateLabelKey(member);
                        const subtitle =
                          member.state === "working" && member.currentAction
                            ? member.currentAction
                            : member.taskSummary ?? member.currentAction;
                        return (
                          <li
                            key={member.name}
                            data-swarm-member={member.name}
                            className={cx(
                              "group flex items-start gap-1 rounded-lg border transition-colors duration-150",
                              activeFilter || inspecting
                                ? "border-border-brand-default/50 bg-background-tertiary-default"
                                : "border-transparent hover:bg-background-tertiary-default/50",
                            )}
                          >
                            <button
                              type="button"
                              onClick={() => handleToggleMemberFilter(member.name)}
                              title={t("swarm.filterByMember", { name: member.name })}
                              className="flex min-w-0 flex-1 cursor-pointer flex-col gap-0.5 px-2 py-1.5 text-left"
                            >
                              <div className="flex items-center gap-1.5">
                                <SwarmMemberStatusIcon member={member} size="md" />
                                <span className="truncate font-mono text-caption-1-medium text-text-primary">
                                  @{member.name}
                                </span>
                                {roleTag && (
                                  <span className="shrink-0 rounded bg-background-primary-default/80 px-1 py-0.2 text-[10px] text-text-tertiary">
                                    {roleTag}
                                  </span>
                                )}
                              </div>
                              <div className="flex flex-wrap items-center gap-x-2 gap-y-0.5 text-[11px] tabular-nums text-text-tertiary">
                                <span>
                                  {t(`swarm.memberState.${stateLabelKey}`, {
                                    defaultValue: member.state,
                                  })}
                                </span>
                                {member.postCount > 0 && (
                                  <span>{t("swarm.memberPosts", { count: member.postCount })}</span>
                                )}
                                {member.stepCount > 0 && (
                                  <span>{t("swarm.memberSteps", { count: member.stepCount })}</span>
                                )}
                                {unread.tone !== "none" && unread.count > 0 && (
                                  <span
                                    data-swarm-member-unread={member.name}
                                    data-unread-tone={unread.tone}
                                    title={t("swarm.memberReadTo", { seq: unread.readToSeq })}
                                    className={
                                      unread.tone === "warning"
                                        ? "text-text-warning-primary"
                                        : "text-text-secondary"
                                    }
                                  >
                                    {t("swarm.memberUnreadCount", { count: unread.count })}
                                  </span>
                                )}
                              </div>
                              {subtitle && (
                                <p className="line-clamp-1 text-[11px] text-text-secondary">
                                  {subtitle}
                                </p>
                              )}
                            </button>
                            {member.conversationId && (
                              <button
                                type="button"
                                aria-label={t("swarm.inspectMember")}
                                title={t("swarm.inspectMember")}
                                onClick={() =>
                                  setInspectMemberName((prev) =>
                                    prev === member.name ? null : member.name,
                                  )
                                }
                                className={cx(
                                  "mt-1.5 mr-1 grid size-6 shrink-0 cursor-pointer place-items-center rounded border transition-colors duration-150",
                                  inspecting
                                    ? "border-border-brand-default/60 bg-background-brand-secondary text-text-primary"
                                    : "border-separator-border/70 bg-background-primary-default/60 text-foreground-icon-secondary hover:border-border-brand-default/50 hover:bg-background-primary-default hover:text-text-primary",
                                )}
                              >
                                <Activity aria-hidden className="size-3.5" />
                              </button>
                            )}
                          </li>
                        );
                      })}
                    </ul>
                  </div>
                </aside>
              )}

              {/* Pane 2: Posts Feed */}
              {!zoomed && (
                <section
                  data-testid="swarm-posts-feed"
                  className="flex w-72 shrink-0 flex-col overflow-hidden rounded-2lg border border-separator-border bg-background-secondary-default/40 lg:w-[344px]"
                >
                  <div className="flex shrink-0 flex-col gap-1.5 border-b border-separator-border p-2">
                    <div className="flex items-center gap-1.5">
                      <span className="text-caption-1-medium text-text-secondary">
                        {t("swarm.postsHeading")}
                      </span>
                      <span
                        data-testid="swarm-posts-count"
                        className="text-caption-2-regular tabular-nums text-text-tertiary"
                      >
                        {memberFilter || channelFilter !== "all" || searchQuery.trim()
                          ? `${filteredPosts.length} / ${snapshot.posts.length}`
                          : filteredPosts.length}
                      </span>
                      {memberFilter && (
                        <button
                          type="button"
                          onClick={() => setMemberFilter(null)}
                          className="ml-auto inline-flex cursor-pointer items-center gap-1 rounded bg-background-tertiary-default px-1.5 py-0.5 font-mono text-[11px] text-text-primary hover:bg-background-tertiary-hover"
                          title={t("swarm.clearFilter")}
                        >
                          <span>@{memberFilter}</span>
                          <X aria-hidden className="size-3" />
                        </button>
                      )}
                    </div>

                    {snapshot.channels.length > 1 && (
                      <div className="flex flex-wrap gap-1">
                        <button
                          type="button"
                          onClick={() => setChannelFilter("all")}
                          className={cx(
                            "cursor-pointer rounded px-1.5 py-0.5 text-[11px] transition-colors",
                            channelFilter === "all"
                              ? "bg-background-tertiary-default font-medium text-text-primary"
                              : "text-text-tertiary hover:bg-background-tertiary-default/60 hover:text-text-secondary",
                          )}
                        >
                          {t("swarm.channelAll")}
                        </button>
                        {snapshot.channels.map((ch) => (
                          <button
                            key={ch.name}
                            type="button"
                            title={ch.topic ?? `#${ch.name}`}
                            onClick={() => setChannelFilter(ch.name)}
                            className={cx(
                              "inline-flex cursor-pointer items-center gap-0.5 rounded px-1.5 py-0.5 font-mono text-[11px] transition-colors",
                              channelFilter === ch.name
                                ? "bg-background-tertiary-default font-medium text-text-primary"
                                : "text-text-tertiary hover:bg-background-tertiary-default/60 hover:text-text-secondary",
                            )}
                          >
                            <Hash aria-hidden className="size-2.5" />
                            <span>{ch.name}</span>
                          </button>
                        ))}
                      </div>
                    )}

                    <div className="relative flex items-center">
                      <Search
                        aria-hidden
                        className="pointer-events-none absolute left-2 size-3.5 text-foreground-icon-tertiary"
                      />
                      <input
                        type="text"
                        value={searchQuery}
                        onChange={(e) => setSearchQuery(e.target.value)}
                        placeholder={t("swarm.searchPlaceholder")}
                        className="h-7 w-full rounded-md border border-border-button-default bg-background-primary-default pl-7 pr-2 text-caption-1-regular text-text-primary placeholder:text-text-tertiary focus:border-border-brand-default focus:outline-none"
                      />
                    </div>
                  </div>

                  <div className="min-h-0 flex-1 overflow-y-auto p-1.5">
                    {snapshot.postsTruncated && (
                      <div className="mb-1.5 rounded bg-background-tertiary-default/60 px-2 py-1 text-center text-[11px] text-text-tertiary">
                        {t("swarm.postsTruncated", { count: snapshot.posts.length })}
                      </div>
                    )}
                    {filteredPosts.length === 0 ? (
                      <EmptyState className="py-10">
                        <p className="text-caption-1-regular text-text-tertiary">
                          {snapshot.posts.length === 0
                            ? t("swarm.noPosts")
                            : t("swarm.noMatchingPosts")}
                        </p>
                      </EmptyState>
                    ) : (
                      <ul className="flex flex-col gap-1">
                        {filteredPosts.map((post) => {
                          const isSelected =
                            !inspectMemberName && selectedPost?.seq === post.seq;
                          const matchedByMentionOnly =
                            Boolean(memberFilter) &&
                            post.agent.toLowerCase() !== memberFilter?.toLowerCase();
                          return (
                            <li key={post.seq}>
                              <button
                                type="button"
                                data-swarm-post-seq={post.seq}
                                onClick={() => {
                                  setFollow(false);
                                  setSelectedSeq(post.seq);
                                  setInspectMemberName(null);
                                }}
                                className={cx(
                                  "flex w-full cursor-pointer flex-col gap-1 rounded-lg border px-2.5 py-2 text-left transition-colors duration-150",
                                  isSelected
                                    ? "border-border-brand-default bg-background-primary-default shadow-xs"
                                    : "border-transparent bg-background-primary-default/40 hover:bg-background-primary-default/80",
                                )}
                              >
                                <div className="flex items-center gap-1.5">
                                  <span className="shrink-0 font-mono text-[11px] tabular-nums text-text-tertiary">
                                    #{post.seq}
                                  </span>
                                  <span className="truncate font-mono text-caption-1-medium text-text-primary">
                                    @{post.agent}
                                  </span>
                                  {post.kind === "brief" && (
                                    <span className="shrink-0 rounded bg-background-tertiary-default px-1 py-0.2 text-[10px] text-text-secondary">
                                      {t("swarm.kindBrief")}
                                    </span>
                                  )}
                                  {post.isDone && (
                                    <span className="shrink-0 rounded bg-[var(--color-status-unseen)]/15 px-1 py-0.2 text-[10px] font-medium text-[var(--color-status-unseen)]">
                                      {t("swarm.tagDone")}
                                    </span>
                                  )}
                                  {post.isStall && (
                                    <span className="inline-flex shrink-0 items-center gap-0.5 rounded bg-amber-500/15 px-1 py-0.2 text-[10px] font-medium text-text-warning-primary">
                                      <AlertTriangle aria-hidden className="size-2.5" />
                                      {t("swarm.tagStall")}
                                    </span>
                                  )}
                                  {matchedByMentionOnly && (
                                    <span
                                      data-swarm-mention-match={post.seq}
                                      className="shrink-0 rounded border border-separator-border px-1 py-0.2 text-[10px] text-text-tertiary"
                                    >
                                      {t("swarm.filterMentionBadge")}
                                    </span>
                                  )}
                                  <span className="ml-auto shrink-0 font-mono text-[10px] tabular-nums text-text-tertiary">
                                    {formatPostClock(post.time)}
                                  </span>
                                </div>
                                {post.mentions.length > 0 && (
                                  <div className="flex flex-wrap gap-1">
                                    {post.mentions.slice(0, 4).map((m) => (
                                      <span
                                        key={m}
                                        className="rounded bg-background-secondary-default px-1 py-0.2 font-mono text-[10px] text-text-secondary"
                                      >
                                        @{m}
                                      </span>
                                    ))}
                                  </div>
                                )}
                                <p
                                  data-swarm-post-preview={post.seq}
                                  className="line-clamp-2 text-caption-2-regular text-text-secondary"
                                >
                                  {formatSwarmPostPreview(post)}
                                </p>
                              </button>
                            </li>
                          );
                        })}
                      </ul>
                    )}
                    <div ref={feedEndRef} />
                  </div>
                </section>
              )}

              {/* Pane 3: Message Detail OR Member Live Activity */}
              <main
                data-testid="swarm-detail-pane"
                className="flex min-w-0 flex-1 flex-col overflow-hidden rounded-2lg border border-separator-border bg-background-primary-default"
              >
                {inspectedMember && resolvedSessionId ? (
                  <SwarmMemberDetailPane
                    sessionId={resolvedSessionId}
                    member={inspectedMember}
                    canOpenConversation={Boolean(memberSessionMeta)}
                    onOpenConversation={handleOpenMemberConversation}
                    onBack={() => setInspectMemberName(null)}
                  />
                ) : selectedPost ? (
                  <>
                    <div className="flex shrink-0 flex-wrap items-center gap-2 border-b border-separator-border px-3.5 py-2">
                      <span className="font-mono text-caption-1-medium tabular-nums text-text-tertiary">
                        #{selectedPost.seq}
                      </span>
                      <span className="font-mono text-body-2-medium text-text-primary">
                        @{selectedPost.agent}
                      </span>
                      {selectedPost.channel && selectedPost.channel !== "main" && (
                        <span className="inline-flex items-center gap-0.5 rounded bg-background-secondary-default px-1.5 py-0.5 font-mono text-caption-2-regular text-text-secondary">
                          <Hash aria-hidden className="size-3" />
                          {selectedPost.channel}
                        </span>
                      )}
                      {selectedPost.kind === "brief" && (
                        <span className="rounded bg-background-tertiary-default px-1.5 py-0.5 text-caption-2-medium text-text-secondary">
                          {t("swarm.kindBrief")}
                        </span>
                      )}
                      {selectedPost.isDone && (
                        <span className="rounded bg-[var(--color-status-unseen)]/15 px-1.5 py-0.5 text-caption-2-medium text-[var(--color-status-unseen)]">
                          {t("swarm.tagDone")}
                        </span>
                      )}
                      {selectedPost.time && (
                        <span className="font-mono text-caption-2-regular tabular-nums text-text-tertiary">
                          {selectedPost.time}
                        </span>
                      )}
                      <div className="ml-auto flex items-center gap-1">
                        <Button
                          variant="secondary"
                          size="xs"
                          onClick={() => copy(selectedPost.text)}
                        >
                          {copied ? (
                            <Check aria-hidden className="size-3.5 text-[var(--color-status-unseen)]" />
                          ) : (
                            <Copy aria-hidden className="size-3.5" />
                          )}
                          <span>{t(copied ? "swarm.copiedPost" : "swarm.copyPost")}</span>
                        </Button>
                        <Button
                          variant="secondary"
                          size="xs"
                          title={t("swarm.zoomTooltip")}
                          onClick={() => setZoomed((v) => !v)}
                        >
                          {zoomed ? (
                            <Minimize2 aria-hidden className="size-3.5" />
                          ) : (
                            <Maximize2 aria-hidden className="size-3.5" />
                          )}
                          <span>{t(zoomed ? "swarm.zoomOn" : "swarm.zoomOff")}</span>
                        </Button>
                      </div>
                    </div>

                    <div className="min-h-0 flex-1 overflow-y-auto px-4 py-3">
                      <Markdown
                        text={selectedPost.text}
                        workspacePath={resolvedWorkspace}
                        onOpenChat={(href) => {
                          closeBoard();
                          void openChatLink(href);
                        }}
                      />

                      {selectedPost.screenshots.length > 0 && (
                        <div className="mt-4 border-t border-separator-border pt-3">
                          <div className="mb-2 flex items-center gap-1.5 text-caption-1-medium text-text-secondary">
                            <ImageIcon aria-hidden className="size-3.5" />
                            <span>{t("swarm.screenshotsHeading")}</span>
                          </div>
                          <ul className="flex flex-col gap-1.5">
                            {selectedPost.screenshots.map((shot) => (
                              <li
                                key={shot.path}
                                className="rounded-lg border border-separator-border bg-background-secondary-default/60 px-3 py-2 text-caption-1-regular"
                              >
                                <div className="text-text-primary">
                                  {shot.caption || shot.path}
                                </div>
                                <div className="mt-0.5 break-all font-mono text-[11px] text-text-tertiary">
                                  {shot.path}
                                </div>
                              </li>
                            ))}
                          </ul>
                        </div>
                      )}
                    </div>
                  </>
                ) : (
                  <EmptyState className="my-auto py-12">
                    <p className="text-body-2-regular text-text-tertiary">
                      {t("swarm.selectPostPrompt")}
                    </p>
                  </EmptyState>
                )}
              </main>
            </div>
          </>
        )}
      </div>

      {/* Footer keyboard hints */}
      {snapshot && (
        <footer className="flex shrink-0 items-center justify-between border-t border-separator-border bg-background-secondary-default/40 px-4 py-1.5 text-caption-2-regular text-text-tertiary">
          <span>{t("swarm.keyboardHints")}</span>
          <span className="font-mono">{shortcutLabel}</span>
        </footer>
      )}
    </ModalShell>
  );
}
