import { useCallback, useEffect, useMemo, useState, useSyncExternalStore } from "react";
import { useTranslation } from "react-i18next";
import AppWindow from "lucide-react/dist/esm/icons/app-window";
import Check from "lucide-react/dist/esm/icons/check";
import ChevronDown from "lucide-react/dist/esm/icons/chevron-down";
import ChevronUp from "lucide-react/dist/esm/icons/chevron-up";
import Code from "lucide-react/dist/esm/icons/code";
import Copy from "lucide-react/dist/esm/icons/copy";
import ExternalLink from "lucide-react/dist/esm/icons/external-link";
import Maximize2 from "lucide-react/dist/esm/icons/maximize-2";
import PanelRightOpen from "lucide-react/dist/esm/icons/panel-right-open";
import { Collapsible } from "@/components/application/collapsible/collapsible";
import { Button } from "@/components/base/buttons/button";
import { useImageAnnotationTarget } from "@/features/chat/components/image-annotation-target";
import { sessionKey, useChatStore } from "@/features/chat/store";
import { useCopied } from "@/hooks/use-copied";
import { fileUrl } from "@/lib/platform";
import {
  buildHtmlAnswerDocument,
  buildStandaloneHtmlExport,
  extractHtmlAnswerMeta,
  HTML_ANSWER_LIMIT_BYTES,
  htmlAnswerBytes,
  type HtmlAnswerTheme,
} from "./document";
import { openHtmlInSystemBrowser } from "./export-html";
import { HtmlAnswerFullscreenPortal, HtmlToolButton } from "./HtmlAnswerSidePanel";
import {
  HTML_ANSWER_SANDBOX,
  HTML_FRAME_MIN_HEIGHT,
  HtmlFrame,
  type HtmlFrameDecisionPayload,
  subscribeTheme,
  themeSnapshot,
} from "./HtmlFrame";
import {
  type HtmlAnswerEntry,
  type HtmlDecisionChoice,
  useHtmlWorkbenchStore,
} from "./workbench-store";

export { HTML_ANSWER_SANDBOX };

const INLINE_PREVIEW_MAX_HEIGHT = 380;
const EMPTY_DECISIONS: Record<string, HtmlDecisionChoice> = {};
const EMPTY_IDS: readonly string[] = [];

/** Last measured height per view, so virtualized remounts and history reloads
 *  start at their real size instead of jumping from the minimum. Bounded. */
const heights = new Map<string, number>();

function viewKey(source: string): string {
  let hash = 0x811c9dc5;
  for (let index = 0; index < source.length; index += 1) {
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

export interface HtmlAnswerProps {
  source: string;
  complete: boolean;
  streaming: boolean;
  workspacePath?: string;
  sessionKey?: string;
}

/** One ```ccgui-html view. Incomplete fences show progress; oversized or
 *  interrupted ones keep the source reachable instead of rendering a fragment.
 *  Completed views render a compact clamped inline preview with one-click
 *  expansion into the right-hand side panel or top-level Portal fullscreen. */
export default function HtmlAnswer({
  source,
  complete,
  streaming,
  workspacePath = "",
  sessionKey: sessionKeyProp,
}: HtmlAnswerProps) {
  const { t } = useTranslation();
  const { copied, copy } = useCopied();
  const [showSource, setShowSource] = useState(false);
  const [inlineExpanded, setInlineExpanded] = useState(false);
  const [fullscreen, setFullscreen] = useState(false);
  const [fullscreenViewId, setFullscreenViewId] = useState<string | null>(null);
  const [browserError, setBrowserError] = useState(false);

  const annotationTarget = useImageAnnotationTarget();
  const activeSession = useChatStore((s) => s.active);
  const resolvedSessionKey =
    sessionKeyProp ??
    annotationTarget?.sessionKey ??
    (activeSession
      ? sessionKey(activeSession.engine, activeSession.sessionId, activeSession.workspacePath)
      : "");

  const theme = useSyncExternalStore(subscribeTheme, themeSnapshot);
  const parsedTheme = useMemo<HtmlAnswerTheme>(() => JSON.parse(theme), [theme]);
  const bytes = useMemo(() => htmlAnswerBytes(source), [source]);
  const key = useMemo(() => viewKey(source), [source]);
  const viewId = resolvedSessionKey ? `${resolvedSessionKey}:${key}` : key;
  const tooLarge = bytes > HTML_ANSWER_LIMIT_BYTES;

  const [measuredHeight, setMeasuredHeight] = useState(
    () => heights.get(key) ?? HTML_FRAME_MIN_HEIGHT,
  );

  useEffect(() => {
    setMeasuredHeight(heights.get(key) ?? HTML_FRAME_MIN_HEIGHT);
  }, [key]);

  const meta = useMemo(() => extractHtmlAnswerMeta(source), [source]);

  const entry = useMemo<HtmlAnswerEntry | null>(() => {
    if (!complete || tooLarge) return null;
    return {
      id: viewId,
      sessionKey: resolvedSessionKey,
      workspacePath,
      source,
      title: meta.title,
      summary: meta.summary,
      decisionCount: meta.decisionCount,
      headingCount: meta.headingCount,
      updatedAt: 0,
    };
  }, [
    complete,
    tooLarge,
    viewId,
    resolvedSessionKey,
    workspacePath,
    source,
    meta.title,
    meta.summary,
    meta.decisionCount,
    meta.headingCount,
  ]);

  useEffect(() => {
    if (!entry) return;
    useHtmlWorkbenchStore.getState().registerView({
      ...entry,
      updatedAt: Date.now(),
    });
  }, [entry]);

  const activeViewId = useHtmlWorkbenchStore((s) => s.activeViewId);
  const selectedDecisions = useHtmlWorkbenchStore(
    (s) => s.decisionsByView[viewId] ?? EMPTY_DECISIONS,
  );
  const views = useHtmlWorkbenchStore((s) => s.views);
  const sessionIds = useHtmlWorkbenchStore((s) =>
    resolvedSessionKey ? (s.sessionOrder[resolvedSessionKey] ?? EMPTY_IDS) : EMPTY_IDS,
  );

  const sessionViews = useMemo(() => {
    const list: HtmlAnswerEntry[] = [];
    for (const id of sessionIds) {
      const item = views[id];
      if (item) list.push(item);
    }
    if (list.length === 0 && entry) list.push(entry);
    return list;
  }, [sessionIds, views, entry]);

  const isActiveInSidePanel = activeViewId === viewId;

  const srcDoc = useMemo(
    () => (complete && !tooLarge ? buildHtmlAnswerDocument(source, parsedTheme, fileUrl) : null),
    [complete, tooLarge, source, parsedTheme],
  );

  const onHeight = useCallback(
    (height: number) => {
      rememberHeight(key, height);
      setMeasuredHeight(height);
    },
    [key],
  );

  const handleSelectDecision = useCallback(
    (payload: HtmlFrameDecisionPayload) => {
      useHtmlWorkbenchStore.getState().setDecisionChoice(viewId, payload);
    },
    [viewId],
  );

  const displayTitle = meta.title || t("htmlAnswer.title");

  const handleOpenSidePanel = useCallback(() => {
    if (entry) {
      useHtmlWorkbenchStore.getState().registerView({
        ...entry,
        updatedAt: Date.now(),
      });
    }
    useHtmlWorkbenchStore.getState().openInSidePanel(viewId);
  }, [entry, viewId]);

  const handleOpenFullscreen = useCallback(() => {
    setFullscreenViewId(viewId);
    setFullscreen(true);
  }, [viewId]);

  const handleOpenBrowser = useCallback(async () => {
    setBrowserError(false);
    try {
      const standalone = buildStandaloneHtmlExport(source, parsedTheme, displayTitle);
      await openHtmlInSystemBrowser(standalone, displayTitle);
    } catch {
      setBrowserError(true);
    }
  }, [source, parsedTheme, displayTitle]);

  const isOverflowing = measuredHeight > INLINE_PREVIEW_MAX_HEIGHT;
  const clamped = !inlineExpanded && isOverflowing;

  const fullscreenEntry = useMemo(() => {
    if (!fullscreen) return null;
    if (fullscreenViewId && views[fullscreenViewId]) return views[fullscreenViewId];
    return entry;
  }, [fullscreen, fullscreenViewId, views, entry]);

  let body;
  if (!complete && streaming) {
    body = (
      <p role="status" className="m-0 px-3.5 py-3 text-body-2-regular text-text-tertiary">
        {t("htmlAnswer.generating", { size: (bytes / 1024).toFixed(1) })}
      </p>
    );
  } else if (!complete || tooLarge || !srcDoc) {
    body = (
      <p role="alert" className="m-0 px-3.5 py-3 text-body-2-regular text-text-secondary">
        {t(tooLarge ? "htmlAnswer.tooLarge" : "htmlAnswer.incomplete", {
          limit: HTML_ANSWER_LIMIT_BYTES / 1024,
        })}
      </p>
    );
  } else {
    body = (
      <div className={clamped ? "relative max-h-[380px] overflow-hidden" : "relative"}>
        <HtmlFrame
          key={`${key}|${theme}`}
          srcDoc={srcDoc}
          title={displayTitle}
          initialHeight={heights.get(key)}
          onHeight={onHeight}
          widthMode="measure"
          zoom={1}
          selectedDecisions={selectedDecisions}
          onSelectDecision={handleSelectDecision}
        />
        {clamped && (
          <div className="pointer-events-none absolute inset-x-0 bottom-0 flex flex-wrap items-end justify-center gap-2 bg-gradient-to-t from-background-secondary-default via-background-secondary-default/90 to-transparent px-3 pb-3 pt-14">
            <Button
              size="xs"
              variant={isActiveInSidePanel ? "secondary" : "primary"}
              leadingIcon={PanelRightOpen}
              className="pointer-events-auto shadow-sm"
              onClick={handleOpenSidePanel}
            >
              {t(isActiveInSidePanel ? "htmlAnswer.activeInSidePanel" : "htmlAnswer.openSidePanel")}
            </Button>
            <Button
              size="xs"
              variant="secondary"
              leadingIcon={ChevronDown}
              className="pointer-events-auto shadow-sm"
              onClick={() => setInlineExpanded(true)}
            >
              {t("htmlAnswer.expandInline")}
            </Button>
          </div>
        )}
      </div>
    );
  }

  return (
    <section
      className="html-answer my-3 min-w-0 overflow-hidden rounded-xl border border-border-component-detail-container bg-background-secondary-default shadow-card"
      aria-label={displayTitle}
    >
      <div className="flex min-w-0 flex-wrap items-center justify-between gap-2 border-b border-separator-border px-3.5 py-2">
        <div className="flex min-w-0 flex-wrap items-center gap-2">
          <span
            className="flex min-w-0 items-center gap-2 text-body-2-semibold text-text-primary"
            title={displayTitle}
          >
            <AppWindow className="size-4 shrink-0" aria-hidden />
            <span className="truncate">{displayTitle}</span>
          </span>
          {complete && !tooLarge && meta.decisionCount > 0 && (
            <span className="shrink-0 rounded-full border border-border-accent-default/40 bg-background-primary-default px-2 py-0.5 text-caption-2-medium text-text-primary">
              {t("htmlAnswer.decisionCount", { count: meta.decisionCount })}
            </span>
          )}
          {complete && !tooLarge && meta.headingCount > 0 && (
            <span className="shrink-0 rounded-full bg-background-primary-default px-2 py-0.5 text-caption-2-regular text-text-tertiary">
              {t("htmlAnswer.headingCount", { count: meta.headingCount })}
            </span>
          )}
        </div>

        <div className="flex flex-wrap items-center gap-1">
          {srcDoc && (
            <>
              <Button
                size="xs"
                variant={isActiveInSidePanel ? "secondary" : "primary"}
                leadingIcon={PanelRightOpen}
                onClick={handleOpenSidePanel}
              >
                {t(
                  isActiveInSidePanel
                    ? "htmlAnswer.activeInSidePanel"
                    : "htmlAnswer.openSidePanel",
                )}
              </Button>
              {(isOverflowing || inlineExpanded) && (
                <HtmlToolButton
                  icon={inlineExpanded ? ChevronUp : ChevronDown}
                  active={inlineExpanded}
                  aria-expanded={inlineExpanded}
                  onClick={() => setInlineExpanded((v) => !v)}
                >
                  {t(inlineExpanded ? "htmlAnswer.collapseInline" : "htmlAnswer.expandInline")}
                </HtmlToolButton>
              )}
              <HtmlToolButton
                icon={Maximize2}
                onClick={handleOpenFullscreen}
              >
                {t("htmlAnswer.fullscreen")}
              </HtmlToolButton>
              <HtmlToolButton
                icon={ExternalLink}
                onClick={() => void handleOpenBrowser()}
              >
                {t("htmlAnswer.openBrowser")}
              </HtmlToolButton>
            </>
          )}
          <HtmlToolButton
            icon={copied ? Check : Copy}
            onClick={() => copy(source)}
          >
            {t(copied ? "common.copied" : "htmlAnswer.copySource")}
          </HtmlToolButton>
          <HtmlToolButton
            icon={Code}
            active={showSource}
            aria-expanded={showSource}
            onClick={() => setShowSource((value) => !value)}
          >
            {t(showSource ? "htmlAnswer.hideSource" : "htmlAnswer.showSource")}
          </HtmlToolButton>
        </div>
      </div>

      {browserError && (
        <p
          role="alert"
          className="m-0 border-b border-separator-border bg-background-primary-default px-3.5 py-1.5 text-caption-1-regular text-text-secondary"
        >
          {t("htmlAnswer.browserOpenError")}
        </p>
      )}

      {body}

      <Collapsible open={showSource} seconds={0.2}>
        <pre className="m-0 max-h-80 overflow-auto whitespace-pre border-t border-separator-border bg-background-primary-default p-3 text-caption-1-regular text-text-secondary">
          <code>{source.slice(0, HTML_ANSWER_LIMIT_BYTES)}</code>
        </pre>
      </Collapsible>

      <HtmlAnswerFullscreenPortal
        open={fullscreen}
        entry={fullscreenEntry}
        sessionViews={sessionViews}
        onSelectView={(nextId) => setFullscreenViewId(nextId)}
        onClose={() => setFullscreen(false)}
        fallbackSessionKey={resolvedSessionKey}
      />
    </section>
  );
}
