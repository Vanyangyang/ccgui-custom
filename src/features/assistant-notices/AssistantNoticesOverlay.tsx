import { useEffect, useRef, useState } from "react";
import { useTranslation } from "react-i18next";
import { Button } from "@/components/base/buttons/button";
import { ActionFeedbackIcon, useActionFeedback } from "@/components/base/action-feedback";
import RefreshCw from "lucide-react/dist/esm/icons/refresh-cw";
import Swords from "lucide-react/dist/esm/icons/swords";
import { EngineIcon } from "@/components/foundations/icons/engine-icon";
import { CLI_DISPLAY_NAMES } from "@/components/foundations/icons/engine-brands";
import { assistantNotices, isWeb, useAssistantNoticeFeed } from "./api";
import type { AssistantNotice, AssistantNoticeObserver, AssistantNoticesStatus } from "./types";
import "./assistant-notices.css";
import { noticeTextStyle } from "./config";
import { resolveAsidePersona } from "./personas";

function formatObserverModel(observer: AssistantNoticeObserver | null, t: (key: string) => string): string {
  if (!observer) return t("assistantNotices.aside");
  const model = observer.engine === "agy_vertex" || observer.model === "gemini-4-argon"
    ? "Gemini 4 Argon"
    : observer.model || (CLI_DISPLAY_NAMES[observer.engine] ?? observer.engine);
  const parts = [model, observer.effort].filter(Boolean);
  return parts.length > 0 ? parts.join(" · ") : t("assistantNotices.aside");
}

function formatAsideObserver(notice: AssistantNotice, status: AssistantNoticesStatus | null | undefined, t: (key: string) => string): string {
  const observer = notice.observer ?? (status ? { engine: status.observerEngine, model: status.model || status.observerModel, effort: status.effort || status.observerEffort } : null);
  return formatObserverModel(observer, t);
}

function formatDegradedReason(reason: string, t: (key: string) => string): string {
  switch (reason) {
    case "observer_invalid_request": return t("assistantNotices.degradedReasonInvalidRequest");
    case "observer_timeout": return t("assistantNotices.degradedReasonTimeout");
    case "observer_unavailable": return t("assistantNotices.degradedReasonUnavailable");
    case "observer_bad_output": return t("assistantNotices.degradedReasonBadOutput");
    default: return t("assistantNotices.degradedReasonFailed");
  }
}

function PersonaPill({ personaId }: { personaId?: string }) {
  const { t } = useTranslation();
  const meta = resolveAsidePersona(personaId);
  if (!meta) return null;
  const Icon = meta.icon;
  return <span className="assistant-notice-persona" data-persona={meta.id}>
    <Icon size={12} aria-hidden />
    <span>{t(meta.labelKey)}</span>
  </span>;
}

export function NoticeCard({ notice, status, reload, archived = false, compact = false, liveDebate = false, debateWindow = false }: { notice: AssistantNotice; status?: AssistantNoticesStatus | null; reload: () => void; archived?: boolean; compact?: boolean; liveDebate?: boolean; debateWindow?: boolean }) {
  const { t } = useTranslation();
  const [expanded, setExpanded] = useState(false);
  const [expandedStances, setExpandedStances] = useState<Record<number, boolean>>({});
  const [busy, setBusy] = useState(false);
  const [error, setError] = useState(false);
  const alive = useRef(true);
  const acting = useRef(false);
  const interaction = useRef({ hover: false, focus: false, held: false });
  const holdQueue = useRef({ running: false, pending: null as boolean | null });
  const renewal = useRef<ReturnType<typeof setInterval> | null>(null);
  const card = useRef<HTMLElement>(null);
  const presentDebate = useRef<() => Promise<void>>(async () => {});
  const debateEligible = liveDebate && !isWeb && !archived && !notice.read && !notice.degraded && notice.kind === "aside" && notice.entries?.length === 2;
  useEffect(() => {
    if (!debateEligible || !card.current) return;
    const targets = Array.from(card.current.querySelectorAll<HTMLElement>(".assistant-notice-stance-tease"));
    const visible = new Set<Element>();
    const seen = new Set<Element>();
    let disposed = false;
    let accepted = false;
    let running: Promise<void> | null = null;
    let attempts = 0;
    let retry: ReturnType<typeof setTimeout> | undefined;
    const inViewport = (target: HTMLElement) => {
      const rect = target.getBoundingClientRect();
      const stack = target.closest(".assistant-notices-stack, .assistant-notices-inline, .assistant-notice-debate-scroll")?.getBoundingClientRect();
      return rect.width > 0 && rect.height > 0 && rect.top >= Math.max(0, stack?.top ?? 0)
        && rect.bottom <= Math.min(window.innerHeight, stack?.bottom ?? window.innerHeight)
        && rect.left >= 0 && rect.right <= window.innerWidth;
    };
    const attempt = (): Promise<void> => {
      if (running) return running;
      if (disposed || accepted || attempts >= 3 || document.visibilityState !== "visible") return Promise.resolve();
      for (const target of targets) if (observer ? visible.has(target) : inViewport(target)) seen.add(target);
      if (targets.length !== 2 || !targets.every(target => seen.has(target))) return Promise.resolve();
      attempts++;
      running = assistantNotices.debatePresented(notice.id).then(result => { accepted = result; }).catch(() => {}).finally(() => {
        running = null;
        // A Tauri overlay may mount before the native window is shown. Retry finitely.
        if (!disposed && !accepted && attempts < 3) retry = setTimeout(attempt, attempts * 500);
      });
      return running;
    };
    const observer = typeof IntersectionObserver === "undefined" ? null : new IntersectionObserver(entries => {
      for (const entry of entries) {
        if (entry.isIntersecting && entry.intersectionRatio >= 0.99) visible.add(entry.target);
        else visible.delete(entry.target);
      }
      attempt();
    }, { threshold: [0, 0.99, 1] });
    targets.forEach(target => observer?.observe(target));
    presentDebate.current = attempt;
    document.addEventListener("visibilitychange", attempt);
    window.addEventListener("focus", attempt);
    window.addEventListener("resize", attempt);
    window.addEventListener("scroll", attempt, true);
    attempt();
    return () => {
      disposed = true;
      presentDebate.current = async () => {};
      clearTimeout(retry);
      observer?.disconnect();
      document.removeEventListener("visibilitychange", attempt);
      window.removeEventListener("focus", attempt);
      window.removeEventListener("resize", attempt);
      window.removeEventListener("scroll", attempt, true);
    };
  }, [notice.id, debateEligible]);
  function requestHold(held: boolean) {
    const queue = holdQueue.current;
    queue.pending = held;
    if (queue.running) return;
    queue.running = true;
    void (async () => {
      while (queue.pending !== null) {
        const next = queue.pending;
        queue.pending = null;
        try { await assistantNotices.hold(notice.id, next); } catch { /* Native lease eventually releases a lost webview. */ }
      }
      queue.running = false;
    })();
  }
  function releaseHold() {
    if (renewal.current !== null) clearInterval(renewal.current);
    renewal.current = null;
    const wasHeld = interaction.current.held;
    interaction.current = { hover: false, focus: false, held: false };
    if (wasHeld) requestHold(false);
  }
  function hold(kind: "hover" | "focus", value: boolean) {
    const state = interaction.current;
    state[kind] = value;
    const held = state.hover || state.focus;
    if (state.held === held || notice.kind !== "aside" || archived || debateWindow) return;
    state.held = held;
    if (held) {
      requestHold(true);
      renewal.current = setInterval(() => requestHold(true), 5_000);
    } else {
      if (renewal.current !== null) clearInterval(renewal.current);
      renewal.current = null;
      requestHold(false);
    }
  }
  useEffect(() => {
    alive.current = true;
    return () => {
      alive.current = false;
      releaseHold();
    };
  }, [notice.id, notice.kind, archived]);
  async function act(action: () => Promise<unknown>) {
    if (acting.current) return;
    acting.current = true;
    setBusy(true);
    setError(false);
    try { await action(); reload(); }
    catch { if (alive.current) setError(true); }
    finally { acting.current = false; if (alive.current) setBusy(false); }
  }
  const aside = notice.kind === "aside";
  const adversarialEntries = aside && notice.entries && notice.entries.length === 2 ? notice.entries : null;
  const blindDebate = !notice.read && notice.debatePrimarySlot != null;
  async function draftDebate(entryIndex?: number) {
    let timeout: ReturnType<typeof setTimeout> | undefined;
    try {
      await Promise.race([presentDebate.current(), new Promise<void>(resolve => { timeout = setTimeout(resolve, 350); })]);
    } finally { clearTimeout(timeout); }
    if (!alive.current) return;
    await assistantNotices.open(notice.id, "draft", entryIndex, debateEligible && !debateWindow ? true : undefined);
  }
  const singlePersona = !adversarialEntries && aside ? resolveAsidePersona(notice.observer?.persona) : null;
  const engineTitle = CLI_DISPLAY_NAMES[notice.source.engine] ?? notice.source.engine;
  const sessionTitle = notice.source.label.trim() || notice.source.sessionId.slice(0, 8) || engineTitle;
  const badgeText = aside ? formatAsideObserver(notice, status, t) : t("assistantNotices.completed");
  const badgeTitle = aside ? `${t("assistantNotices.aside")} · ${badgeText}` : badgeText;
  const cardClasses = [
    "assistant-notice",
    singlePersona ? "assistant-notice--persona" : "",
    adversarialEntries ? "assistant-notice--adversarial" : "",
  ].filter(Boolean).join(" ");
  return <article ref={card} className={cardClasses} data-persona={singlePersona?.id} aria-busy={busy}
    onMouseEnter={() => hold("hover", true)} onMouseLeave={() => hold("hover", false)}
    onFocusCapture={() => hold("focus", true)} onBlurCapture={event => { if (!event.currentTarget.contains(event.relatedTarget as Node | null)) hold("focus", false); }}>
    <div className="assistant-notice-source">
      <span className="assistant-notice-icon" title={engineTitle}><EngineIcon engine={notice.source.engine} size={15} /></span>
      <span className="assistant-notice-session" title={`${engineTitle} · ${sessionTitle}`}>{sessionTitle}</span>
      {adversarialEntries ? (!debateWindow &&
        <button type="button" className="assistant-notice-adversarial-badge" aria-haspopup="dialog" disabled={busy}
          onClick={() => { void act(() => assistantNotices.openDebate(notice.id, liveDebate && !archived ? true : undefined)); }}>
          <Swords size={12} aria-hidden />
          <span>{t("assistantNotices.expandDebate")}</span>
        </button>
      ) : (
        <span className="assistant-notice-meta">
          {singlePersona && <PersonaPill personaId={singlePersona.id} />}
          <span className="assistant-notice-kind" title={badgeTitle}>{badgeText}</span>
        </span>
      )}
    </div>
    {adversarialEntries ? (
      <>
        <div className={debateWindow ? "assistant-notice-debate-scroll" : undefined}
          tabIndex={debateWindow ? 0 : undefined}
          role={debateWindow ? "region" : undefined}
          aria-label={debateWindow ? t("assistantNotices.adversarialBadge") : undefined}>
          <div className={debateWindow ? "assistant-notice-debate-reading" : undefined}>
            <p className="assistant-notice-choice-hint">{t(blindDebate ? "assistantNotices.chooseBlindStance" : "assistantNotices.chooseStance")}</p>
            <div className="assistant-notice-arena">
              {adversarialEntries.map((entry, index) => {
                const persona = resolveAsidePersona(entry.observer.persona);
                const modelLabel = formatObserverModel(entry.observer, t);
                const isOpen = expandedStances[index] !== false;
                return <div key={index} className="assistant-notice-stance-slot">
                  {index === 1 && !debateWindow && <div className="assistant-notice-vs" aria-hidden="true"><span>VS</span></div>}
                  <section className="assistant-notice-stance" data-persona={blindDebate ? undefined : persona?.id}>
                    <header className="assistant-notice-stance-head">
                      <span className="assistant-notice-stance-label">{t(index === 0 ? "assistantNotices.stanceA" : "assistantNotices.stanceB")}</span>
                      {!blindDebate && <>
                        <PersonaPill personaId={entry.observer.persona} />
                        <span className="assistant-notice-stance-model" title={modelLabel}>{modelLabel}</span>
                      </>}
                    </header>
                    <p className="assistant-notice-tease assistant-notice-stance-tease">
                      {entry.tease || t("assistantNotices.expand")}
                    </p>
                    {debateWindow && isOpen && entry.body && <p className="assistant-notice-body assistant-notice-stance-body">{entry.body}</p>}
                    {debateWindow && entry.body && <button type="button" className="assistant-notice-stance-toggle" aria-expanded={isOpen}
                      aria-label={`${t(isOpen ? "assistantNotices.collapseReasoning" : "assistantNotices.expandReasoning")} ${t(index === 0 ? "assistantNotices.stanceA" : "assistantNotices.stanceB")}`}
                      onClick={() => setExpandedStances(prev => ({ ...prev, [index]: !isOpen }))}>
                      {t(isOpen ? "assistantNotices.collapseReasoning" : "assistantNotices.expandReasoning")}
                    </button>}
                  </section>
                </div>;
              })}
            </div>
          </div>
        </div>
        <div className={debateWindow ? "assistant-notice-actions assistant-notice-debate-actions" : "assistant-notice-actions"}
          role="group" aria-label={t("assistantNotices.adversarialBadge")}>
          <Button size={debateWindow ? "medium" : "xs"} className={debateWindow ? "assistant-notice-debate-choose" : undefined}
            variant="secondary" disabled={busy} onClick={() => { void act(() => draftDebate(0)); }}>{t("assistantNotices.adoptStanceA")}</Button>
          <Button size={debateWindow ? "medium" : "xs"} className={debateWindow ? "assistant-notice-debate-choose" : undefined}
            variant="secondary" disabled={busy} onClick={() => { void act(() => draftDebate(1)); }}>{t("assistantNotices.adoptStanceB")}</Button>
          <Button size={debateWindow ? "medium" : "xs"} variant={debateWindow ? "secondary" : "ghost"} disabled={busy}
            onClick={() => { void act(() => draftDebate()); }}>{t("assistantNotices.adversarialDraft")}</Button>
        </div>
      </>
    ) : aside ? <>
      <button type="button" className="assistant-notice-tease" aria-expanded={expanded} onClick={() => setExpanded(value => !value)}>{notice.tease || t("assistantNotices.expand")}</button>
      {expanded && <p className="assistant-notice-body">{notice.body}</p>}
      {notice.degraded && <p className="assistant-notice-degraded" data-degraded-stage={notice.degraded.stage} data-degraded-reason={notice.degraded.reason}>
        {t("assistantNotices.degradedBanner", {
          stage: t(notice.degraded.stage === "primary" ? "assistantNotices.degradedStagePrimary" : "assistantNotices.degradedStageAdversarial"),
          model: formatObserverModel(notice.degraded, t),
          reason: formatDegradedReason(notice.degraded.reason, t),
        })}
      </p>}
    </> : !compact && <button type="button" className="assistant-notice-open" disabled={busy} aria-label={t("assistantNotices.open")} onClick={() => { void act(() => assistantNotices.open(notice.id, "open")); }}><p className="assistant-notice-body assistant-notice-clamp">{notice.body || notice.tease}</p></button>}
    {!debateWindow && <div className="assistant-notice-actions">
      {aside && !archived && <Button size="xs" variant="ghost" disabled={busy} onClick={() => { void act(() => assistantNotices.pin(notice.id, !notice.pinned)); }}>{t(notice.pinned ? "assistantNotices.unpin" : "assistantNotices.pin")}</Button>}
      {!archived && <Button size="xs" variant="ghost" disabled={busy} onClick={() => { void act(async () => { if (await assistantNotices.read(notice.id)) releaseHold(); }); }}>{t("assistantNotices.dismiss")}</Button>}
      {aside && archived && <Button size="xs" variant="ghost" disabled={busy} onClick={() => { void act(() => assistantNotices.open(notice.id, "open")); }}>{t("assistantNotices.open")}</Button>}
      {!adversarialEntries && <Button size="xs" variant="secondary" disabled={busy} onClick={() => { void act(() => assistantNotices.open(notice.id, aside ? "draft" : "open")); }}>
        {t(aside ? "assistantNotices.draft" : "assistantNotices.open")}
      </Button>}
    </div>}
    {error && <p role="alert" className="assistant-notice-error">{t("assistantNotices.actionError")}</p>}
  </article>;
}

/** Keep large unread backlogs accessible without mounting hundreds of action rows. */
export function CompletionList({ notices, status, reload }: { notices: AssistantNotice[]; status?: AssistantNoticesStatus | null; reload: () => void }) {
  const { t } = useTranslation();
  const [page, setPage] = useState(0);
  const pages = Math.max(1, Math.ceil(notices.length / 10));
  const currentPage = Math.min(page, pages - 1);
  return <div className="assistant-notices-recent-list">
    {notices.slice(currentPage * 10, currentPage * 10 + 10).map(notice => <NoticeCard key={notice.id} notice={notice} status={status} reload={reload} compact />)}
    {pages > 1 && <nav className="assistant-notices-pagination" aria-label={t("assistantNotices.completions")}>
      <Button size="xs" variant="ghost" disabled={currentPage === 0} onClick={() => setPage(currentPage - 1)}>{t("assistantNotices.previous")}</Button>
      <span>{t("assistantNotices.page", { page: currentPage + 1, pages })}</span>
      <Button size="xs" variant="ghost" disabled={currentPage === pages - 1} onClick={() => setPage(currentPage + 1)}>{t("assistantNotices.next")}</Button>
    </nav>}
  </div>;
}

export function NoticeFeedFeedback({ error, retry, errorKey = "assistantNotices.loadError", retryLabelKey = "assistantNotices.retry" }: { error: boolean; retry: () => Promise<void>; errorKey?: string; retryLabelKey?: string }) {
  const { t } = useTranslation();
  const feedback = useActionFeedback({ spin: true });
  if (!error && feedback.feedback === "idle") return null;
  return <div className="assistant-notice-error">
    {error && <p role="alert">{t(errorKey)}</p>}
    <Button size="xs" variant="ghost" disabled={feedback.feedback === "running"} onClick={() => { void feedback.start(retry).catch(() => {}); }}>
      <ActionFeedbackIcon icon={RefreshCw} feedback={feedback.feedback} spin iconClassName="size-3.5" />{t(retryLabelKey)}
    </Button>
  </div>;
}

export function AssistantNoticesOverlay() {
  const { t } = useTranslation();
  const feed = useAssistantNoticeFeed("list");
  const notices = feed.notices.filter(notice => !notice.read);
  const [dragError, setDragError] = useState(false);
  const error = feed.error || dragError;
  const [showCompletions, setShowCompletions] = useState(false);
  const root = useRef<HTMLDivElement>(null);
  const pointerQueue = useRef({ running: false, pending: null as boolean | null });
  const measureContent = useRef<() => void>(() => {});
  function pointer(interactive: boolean) {
    const queue = pointerQueue.current;
    queue.pending = interactive;
    if (queue.running) return;
    queue.running = true;
    void (async () => {
      while (queue.pending !== null) {
        const next = queue.pending;
        queue.pending = null;
        try { await assistantNotices.pointer(next); } catch { /* Native hit testing remains authoritative. */ }
      }
      queue.running = false;
    })();
  }
  useEffect(() => {
    if (isWeb) return;
    let disposed = false;
    const elements = [document.documentElement, document.body, document.getElementById("root")].filter((element): element is HTMLElement => !!element);
    const originals = elements.map(element => [element, element.style.background, element.style.backgroundColor] as const);
    for (const element of elements) element.style.background = "transparent";
    let lastHeight = -1;
    const measure = () => {
      if (disposed || !root.current) return;
      const stack = root.current.querySelector<HTMLElement>(".assistant-notices-stack");
      const naturalHeight = root.current.getBoundingClientRect().height + (stack ? stack.scrollHeight - stack.clientHeight : 0);
      const height = Math.max(1, Math.min(window.screen.availHeight || 1080, Math.ceil(naturalHeight)));
      if (height !== lastHeight) { lastHeight = height; void assistantNotices.size(height).catch(() => {}); }
    };
    const observer = typeof ResizeObserver === "undefined" ? null : new ResizeObserver(measure);
    const contentObserver = new MutationObserver(measure);
    measureContent.current = measure;
    if (root.current) {
      observer?.observe(root.current);
      contentObserver.observe(root.current, { childList: true, subtree: true, characterData: true });
    }
    window.addEventListener("resize", measure);
    measure();
    return () => {
      disposed = true;
      measureContent.current = () => {};
      observer?.disconnect();
      contentObserver.disconnect();
      window.removeEventListener("resize", measure);
      pointer(false);
      for (const [element, background, backgroundColor] of originals) { element.style.background = background; element.style.backgroundColor = backgroundColor; }
    };
  }, []);
  useEffect(() => { measureContent.current(); }, [notices, error, feed.status]);
  useEffect(() => { if (!isWeb && notices.length === 0 && !error) pointer(false); }, [notices.length, error]);
  if (isWeb) return null;
  const completions = notices.filter(notice => notice.kind === "completion").sort((a, b) => b.createdAtMs - a.createdAtMs);
  const asides = notices.filter(notice => notice.kind === "aside").sort((a, b) => b.createdAtMs - a.createdAtMs).slice(0, 3);
  return <div ref={root} className="assistant-notices-overlay" style={noticeTextStyle(feed.status)}>
    {(notices.length > 0 || error) && <div className="assistant-notices-surface" onMouseEnter={() => pointer(true)} onMouseLeave={() => pointer(false)}>
      <header className="assistant-notices-toolbar"><span>{t("assistantNotices.title")}</span><Button size="xs" variant="ghost" aria-label={t("assistantNotices.drag")} onPointerDown={event => { if (event.button === 0) void assistantNotices.drag().catch(() => setDragError(true)); }}>{t("assistantNotices.drag")}</Button></header>
      <div className="assistant-notices-stack" role="region" aria-label={t("assistantNotices.title")} tabIndex={0}>
        {completions[0] && <NoticeCard key={completions[0].id} notice={completions[0]} status={feed.status} reload={feed.reload} />}
        {completions.length > 1 && <div className="assistant-notices-more">
          <Button size="xs" variant="ghost" aria-expanded={showCompletions} onClick={() => setShowCompletions(value => !value)}>{t("assistantNotices.moreCompletions", { count: completions.length - 1 })}</Button>
          {showCompletions && <CompletionList notices={completions.slice(1)} status={feed.status} reload={feed.reload} />}
        </div>}
        {asides.map(notice => <NoticeCard key={notice.id} notice={notice} status={feed.status} reload={feed.reload} liveDebate />)}
      </div>
      <NoticeFeedFeedback error={error} retry={async () => { setDragError(false); await feed.retry(); }} />
    </div>}
  </div>;
}
