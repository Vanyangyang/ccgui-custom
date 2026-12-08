import { useCallback, useEffect, useMemo, useRef, useState, useSyncExternalStore } from "react";
import { useTranslation } from "react-i18next";
import AppWindow from "lucide-react/dist/esm/icons/app-window";
import Code from "lucide-react/dist/esm/icons/code";
import Maximize2 from "lucide-react/dist/esm/icons/maximize-2";
import X from "lucide-react/dist/esm/icons/x";
import Copy from "lucide-react/dist/esm/icons/copy";
import Check from "lucide-react/dist/esm/icons/check";
import { Button } from "@/components/base/buttons/button";
import { Collapsible } from "@/components/application/collapsible/collapsible";
import { useCopied } from "@/hooks/use-copied";
import { fileUrl, openExternal } from "@/lib/platform";
import { hideModalDialog, isModalDialogOpen, showModalDialog } from "@/lib/engine-compat";
import { buildHtmlAnswerDocument, HTML_ANSWER_LIMIT_BYTES, htmlAnswerBytes, readHtmlAnswerTheme } from "./document";

/** Scripts stay disabled: `allow-same-origin` alone lets the host size the
 *  frame and route links, while the view itself can never execute code. */
export const HTML_ANSWER_SANDBOX = "allow-same-origin";
const MIN_HEIGHT = 48;
const MAX_HEIGHT = 20_000;
/** Last measured height per view, so virtualized remounts and history reloads
 *  start at their real size instead of jumping from the minimum. Bounded. */
const heights = new Map<string, number>();

function viewKey(source: string): string {
  let hash = 0x811c9dc5;
  for (let index = 0; index < source.length; index++) {
    hash ^= source.charCodeAt(index);
    hash = Math.imul(hash, 0x01000193);
  }
  return `${source.length}:${(hash >>> 0).toString(36)}`;
}

function rememberHeight(key: string, height: number) {
  heights.delete(key);
  heights.set(key, height);
  if (heights.size > 200) heights.delete(heights.keys().next().value!);
}

function subscribeTheme(onChange: () => void) {
  const observer = new MutationObserver(onChange);
  observer.observe(document.documentElement, { attributes: true, attributeFilter: ["class", "style", "data-theme"] });
  return () => observer.disconnect();
}

function themeSnapshot(): string {
  return JSON.stringify(readHtmlAnswerTheme());
}

/** Wires a loaded frame: reports content height and routes link clicks. Returns
 *  the cleanup for listeners attached to the frame's document. */
function attachFrame(frame: HTMLIFrameElement, onHeight: (height: number) => void): () => void {
  const doc = frame.contentDocument;
  if (!doc?.documentElement) return () => {};
  const measure = () => {
    const height = Math.ceil(Math.max(doc.documentElement.scrollHeight, doc.body?.scrollHeight ?? 0));
    if (height > 0) onHeight(Math.min(MAX_HEIGHT, Math.max(MIN_HEIGHT, height)));
  };
  const click = (event: MouseEvent) => {
    const anchor = (event.target as Element | null)?.closest?.("a[href]");
    if (!anchor) return;
    const href = anchor.getAttribute("href") ?? "";
    if (href.startsWith("#")) return;
    event.preventDefault();
    if (/^https?:\/\//i.test(href)) openExternal(href);
  };
  doc.addEventListener("click", click);
  // Static content changes size only when images/fonts load, <details>
  // toggles, or the available width changes.
  doc.addEventListener("load", measure, true);
  doc.addEventListener("toggle", measure, true);
  const observer = typeof ResizeObserver === "undefined" ? null : new ResizeObserver(measure);
  observer?.observe(frame);
  if (doc.body) observer?.observe(doc.body);
  void doc.fonts?.ready.then(measure).catch(() => {});
  measure();
  return () => {
    doc.removeEventListener("click", click);
    doc.removeEventListener("load", measure, true);
    doc.removeEventListener("toggle", measure, true);
    observer?.disconnect();
  };
}

function HtmlFrame({ srcDoc, title, initialHeight, onHeight, fill }: {
  srcDoc: string; title: string; initialHeight?: number; onHeight?: (height: number) => void; fill?: boolean;
}) {
  const frameRef = useRef<HTMLIFrameElement>(null);
  const [height, setHeight] = useState(initialHeight ?? MIN_HEIGHT);
  const detach = useRef<() => void>(() => {});
  const report = useCallback((next: number) => {
    setHeight(next);
    onHeight?.(next);
  }, [onHeight]);
  const load = useCallback(() => {
    detach.current();
    detach.current = frameRef.current ? attachFrame(frameRef.current, report) : () => {};
  }, [report]);
  useEffect(() => () => detach.current(), []);
  return <iframe ref={frameRef} title={title} srcDoc={srcDoc} sandbox={HTML_ANSWER_SANDBOX} referrerPolicy="no-referrer"
    onLoad={load} className="block w-full border-0 bg-transparent" style={fill ? { height: "100%" } : { height }} />;
}

/** One ```ccgui-html view. Incomplete fences show progress; oversized or
 *  interrupted ones keep the source reachable instead of rendering a fragment. */
export default function HtmlAnswer({ source, complete, streaming }: { source: string; complete: boolean; streaming: boolean }) {
  const { t } = useTranslation();
  const { copied, copy } = useCopied();
  const [showSource, setShowSource] = useState(false);
  const [fullscreen, setFullscreen] = useState(false);
  const dialogRef = useRef<HTMLDialogElement>(null);
  const theme = useSyncExternalStore(subscribeTheme, themeSnapshot);
  const bytes = useMemo(() => htmlAnswerBytes(source), [source]);
  const key = useMemo(() => viewKey(source), [source]);
  const tooLarge = bytes > HTML_ANSWER_LIMIT_BYTES;
  const srcDoc = useMemo(
    () => complete && !tooLarge ? buildHtmlAnswerDocument(source, JSON.parse(theme), fileUrl) : null,
    [complete, tooLarge, source, theme],
  );
  const onHeight = useCallback((height: number) => rememberHeight(key, height), [key]);

  useEffect(() => {
    const dialog = dialogRef.current;
    if (!dialog || !fullscreen) return;
    if (!isModalDialogOpen(dialog)) showModalDialog(dialog);
    const close = () => setFullscreen(false);
    dialog.addEventListener("close", close);
    return () => {
      dialog.removeEventListener("close", close);
      if (isModalDialogOpen(dialog)) hideModalDialog(dialog);
    };
  }, [fullscreen]);

  const title = t("htmlAnswer.title");
  let body;
  if (!complete && streaming) {
    body = <p role="status" className="m-0 px-3.5 py-3 text-body-2-regular text-text-tertiary">
      {t("htmlAnswer.generating", { size: (bytes / 1024).toFixed(1) })}
    </p>;
  } else if (!complete || tooLarge || !srcDoc) {
    body = <p role="alert" className="m-0 px-3.5 py-3 text-body-2-regular text-text-secondary">
      {t(tooLarge ? "htmlAnswer.tooLarge" : "htmlAnswer.incomplete", { limit: HTML_ANSWER_LIMIT_BYTES / 1024 })}
    </p>;
  } else {
    body = <HtmlFrame key={`${key}|${theme}`} srcDoc={srcDoc} title={title} initialHeight={heights.get(key)} onHeight={onHeight} />;
  }

  return <section className="html-answer my-3 min-w-0 overflow-hidden rounded-xl border border-border-component-detail-container bg-background-secondary-default shadow-card" aria-label={title}>
    <div className="flex min-w-0 flex-wrap items-center justify-between gap-2 border-b border-separator-border px-3.5 py-2">
      <span className="flex items-center gap-2 text-body-2-semibold text-text-primary"><AppWindow className="size-4 shrink-0" aria-hidden />{title}</span>
      <div className="flex items-center gap-1">
        {srcDoc && <Button size="xs" variant="ghost" leadingIcon={Maximize2} onClick={() => setFullscreen(true)}>{t("htmlAnswer.fullscreen")}</Button>}
        <Button size="xs" variant="ghost" leadingIcon={copied ? Check : Copy} onClick={() => copy(source)}>
          {t(copied ? "common.copied" : "htmlAnswer.copySource")}
        </Button>
        <Button size="xs" variant="ghost" leadingIcon={Code} aria-expanded={showSource} onClick={() => setShowSource(value => !value)}>
          {t(showSource ? "htmlAnswer.hideSource" : "htmlAnswer.showSource")}
        </Button>
      </div>
    </div>
    {body}
    <Collapsible open={showSource} seconds={0.2}>
      <pre className="m-0 max-h-80 overflow-auto whitespace-pre border-t border-separator-border bg-background-primary-default p-3 text-caption-1-regular text-text-secondary"><code>{source.slice(0, HTML_ANSWER_LIMIT_BYTES)}</code></pre>
    </Collapsible>
    {fullscreen && srcDoc && <dialog ref={dialogRef} aria-label={title}
      className="fixed inset-0 z-50 m-0 flex h-full max-h-none w-full max-w-none flex-col bg-background-primary-default p-0 text-text-primary backdrop:bg-overlay-backdrop">
      <div className="flex items-center justify-between gap-2 border-b border-separator-border px-4 py-2">
        <span className="flex items-center gap-2 text-body-2-semibold"><AppWindow className="size-4 shrink-0" aria-hidden />{title}</span>
        <Button size="xs" variant="ghost" leadingIcon={X} onClick={() => setFullscreen(false)}>{t("htmlAnswer.exitFullscreen")}</Button>
      </div>
      <div className="min-h-0 flex-1 overflow-auto"><HtmlFrame srcDoc={srcDoc} title={title} fill /></div>
    </dialog>}
  </section>;
}
