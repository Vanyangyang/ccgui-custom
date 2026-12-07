import { useEffect, useRef, useState } from "react";
import { useTranslation } from "react-i18next";
import { TauriEvent } from "@tauri-apps/api/event";
import Swords from "lucide-react/dist/esm/icons/swords";
import X from "lucide-react/dist/esm/icons/x";
import { Button } from "@/components/base/buttons/button";
import { listen } from "@/lib/transport";
import { assistantNotices } from "./api";
import { NoticeCard, NoticeFeedFeedback } from "./AssistantNoticesOverlay";
import { noticeTextStyle } from "./config";
import type { AssistantNoticeDebate } from "./types";

/** Only the native window's bound notice is readable here. */
export function AssistantNoticeDebateWindow() {
  const { t } = useTranslation();
  const [payload, setPayload] = useState<AssistantNoticeDebate | null>(null);
  const [loading, setLoading] = useState(true);
  const [error, setError] = useState(false);
  const [closeError, setCloseError] = useState(false);
  const root = useRef<HTMLElement>(null);
  const retry = useRef<() => Promise<void>>(async () => {});
  const noticeId = payload?.notice.id;
  useEffect(() => {
    let disposed = false;
    let generation = 0;
    const stops: Array<() => void> = [];
    const load = async () => {
      const turn = ++generation;
      setLoading(true);
      try {
        const next = await assistantNotices.debateCurrent();
        if (!disposed && turn === generation) { setPayload(next); setError(false); }
      } catch { if (!disposed && turn === generation) setError(true); }
      finally { if (!disposed && turn === generation) setLoading(false); }
    };
    retry.current = load;
    const connect = (promise: Promise<() => void>) => void promise.then(stop => {
      if (disposed) stop(); else { stops.push(stop); void load(); }
    }).catch(() => { if (!disposed) setError(true); });
    connect(assistantNotices.debateChanged(() => { setPayload(null); void load(); }));
    connect(assistantNotices.changed(() => { void load(); }));
    void load();
    return () => { disposed = true; generation++; stops.forEach(stop => stop()); retry.current = async () => {}; };
  }, []);
  useEffect(() => {
    const element = root.current;
    if (!noticeId || !element) return;
    const viewport = element.querySelector<HTMLElement>(".assistant-notice-debate-scroll");
    const reading = element.querySelector<HTMLElement>(".assistant-notice-debate-reading");
    let disposed = false;
    let running = false;
    let pending = false;
    let frame: number | null = null;
    const stops: Array<() => void> = [];
    const measure = () => {
      if (disposed) return;
      pending = true;
      if (frame !== null || running) return;
      frame = requestAnimationFrame(async () => {
        frame = null;
        pending = false;
        const visibleHeight = element.getBoundingClientRect().height;
        if (disposed || visibleHeight <= 0) return;
        const contentHeight = viewport && reading
          ? visibleHeight - viewport.getBoundingClientRect().height + reading.getBoundingClientRect().height
          : visibleHeight;
        running = true;
        try { await assistantNotices.sizeDebate(noticeId, Math.ceil(contentHeight)); }
        catch { /* The window may have closed or switched comparisons. */ }
        finally {
          running = false;
          if (pending) measure();
        }
      });
    };
    const observer = typeof ResizeObserver === "undefined" ? null : new ResizeObserver(measure);
    observer?.observe(element);
    // At the height limit, the reading block still measures its full content.
    if (reading) observer?.observe(reading);
    const fallback = observer ? null : new MutationObserver(measure);
    fallback?.observe(element, { childList: true, subtree: true, characterData: true });
    for (const event of [TauriEvent.WINDOW_MOVED, TauriEvent.WINDOW_SCALE_FACTOR_CHANGED]) {
      void listen(event, measure).then(stop => {
        if (disposed) stop(); else stops.push(stop);
      }).catch(() => {});
    }
    window.addEventListener("resize", measure);
    window.addEventListener("focus", measure);
    document.addEventListener("visibilitychange", measure);
    measure();
    return () => {
      disposed = true;
      observer?.disconnect();
      fallback?.disconnect();
      if (frame !== null) cancelAnimationFrame(frame);
      stops.forEach(stop => stop());
      window.removeEventListener("resize", measure);
      window.removeEventListener("focus", measure);
      document.removeEventListener("visibilitychange", measure);
    };
  }, [noticeId]);
  const close = async () => {
    setCloseError(false);
    try { await assistantNotices.closeDebate(); } catch { setCloseError(true); }
  };
  useEffect(() => {
    const key = (event: KeyboardEvent) => { if (event.key === "Escape") { event.preventDefault(); void close(); } };
    window.addEventListener("keydown", key);
    return () => window.removeEventListener("keydown", key);
  }, []);
  return <main ref={root} className="assistant-notice-debate-window" aria-labelledby="assistant-debate-heading" style={noticeTextStyle(payload?.status ?? null)}>
    <header className="assistant-notice-debate-header">
      <div className="assistant-notice-debate-title">
        <span className="assistant-notice-debate-icon"><Swords size={20} aria-hidden /></span>
        <h1 id="assistant-debate-heading">{t("assistantNotices.adversarialBadge")}</h1>
      </div>
      <Button size="small" variant="secondary" leadingIcon={X} onClick={() => { void close(); }}>{t("assistantNotices.closeDebate")}</Button>
    </header>
    <div className="assistant-notice-debate-content" aria-busy={loading}>
      {payload && <NoticeCard key={payload.notice.id} notice={payload.notice} status={payload.status} liveDebate={payload.live} debateWindow reload={() => {}} />}
      {!loading && !error && !payload && <p role="status" className="assistant-notice-debate-empty">{t("assistantNotices.debateUnavailable")}</p>}
      <NoticeFeedFeedback error={error} retry={() => retry.current()} />
      {closeError && <p role="alert">{t("assistantNotices.actionError")}</p>}
    </div>
  </main>;
}
