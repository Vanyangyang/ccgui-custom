import {
  type ButtonHTMLAttributes,
  type ComponentType,
  useCallback,
  useEffect,
  useMemo,
  useRef,
  useState,
  useSyncExternalStore,
} from "react";
import { createPortal } from "react-dom";
import { useTranslation } from "react-i18next";
import Check from "lucide-react/dist/esm/icons/check";
import ChevronDown from "lucide-react/dist/esm/icons/chevron-down";
import ChevronUp from "lucide-react/dist/esm/icons/chevron-up";
import ChevronsDownUp from "lucide-react/dist/esm/icons/chevrons-down-up";
import ChevronsUpDown from "lucide-react/dist/esm/icons/chevrons-up-down";
import Code from "lucide-react/dist/esm/icons/code";
import Copy from "lucide-react/dist/esm/icons/copy";
import Download from "lucide-react/dist/esm/icons/download";
import ExternalLink from "lucide-react/dist/esm/icons/external-link";
import FileText from "lucide-react/dist/esm/icons/file-text";
import List from "lucide-react/dist/esm/icons/list";
import Maximize2 from "lucide-react/dist/esm/icons/maximize-2";
import Trash2 from "lucide-react/dist/esm/icons/trash-2";
import X from "lucide-react/dist/esm/icons/x";
import { Collapsible } from "@/components/application/collapsible/collapsible";
import { Button } from "@/components/base/buttons/button";
import { sessionKey, useChatStore } from "@/features/chat/store";
import { useCopied } from "@/hooks/use-copied";
import { fileUrl } from "@/lib/platform";
import {
  buildHtmlAnswerDocument,
  buildStandaloneHtmlExport,
  HTML_ANSWER_LIMIT_BYTES,
  type HtmlAnswerTheme,
} from "./document";
import { downloadStandaloneHtml, openHtmlInSystemBrowser } from "./export-html";
import {
  HtmlFrame,
  type HtmlFrameDecisionPayload,
  type HtmlFrameHandle,
  type HtmlHeadingItem,
  type HtmlSelectionInfo,
  subscribeTheme,
  themeSnapshot,
} from "./HtmlFrame";
import { formatReviewFeedbackMarkdown, submitReviewFeedbackToDraft } from "./review-feedback";
import {
  type HtmlAnnotation,
  type HtmlAnnotationKind,
  type HtmlAnswerEntry,
  type HtmlDecisionChoice,
  type HtmlDecisionVerdict,
  useHtmlWorkbenchStore,
} from "./workbench-store";

const ZOOM_LEVELS = [0.9, 1, 1.1, 1.25] as const;
const EMPTY_ANNOTATIONS: readonly HtmlAnnotation[] = [];
const EMPTY_DECISIONS: Record<string, HtmlDecisionChoice> = {};
const EMPTY_IDS: readonly string[] = [];

export interface HtmlToolButtonProps extends ButtonHTMLAttributes<HTMLButtonElement> {
  icon?: ComponentType<{ className?: string; "aria-hidden"?: boolean | "true" | "false" }>;
  active?: boolean;
  iconOnly?: boolean;
}

/** Quiet neutral toolbar button so secondary utility actions never compete
 *  with primary brand-blue CTAs (`Button variant="ghost"` is blue-tinted). */
export function HtmlToolButton({
  icon: Icon,
  active = false,
  iconOnly = false,
  className = "",
  children,
  type = "button",
  ...rest
}: HtmlToolButtonProps) {
  return (
    <button
      type={type}
      className={`inline-flex shrink-0 cursor-pointer items-center justify-center gap-1 rounded-md text-caption-1-medium transition-colors focus-visible:outline-none focus-visible:ring-1 focus-visible:ring-border-accent-default disabled:pointer-events-none disabled:opacity-40 ${
        iconOnly ? "size-7 p-0" : "h-7 px-2"
      } ${
        active
          ? "bg-background-tertiary-default text-text-primary"
          : "bg-transparent text-text-secondary hover:bg-background-tertiary-default hover:text-text-primary active:bg-background-primary-active"
      } ${className}`}
      {...rest}
    >
      {Icon && <Icon className="size-3.5 shrink-0" aria-hidden />}
      {!iconOnly && children}
    </button>
  );
}

export interface HtmlAnswerWorkbenchProps {
  entry: HtmlAnswerEntry;
  sessionViews?: readonly HtmlAnswerEntry[];
  onSelectView?: (viewId: string) => void;
  isFullscreen?: boolean;
  onEnterFullscreen?: () => void;
  onExitFullscreen?: () => void;
  fallbackSessionKey?: string;
}

export function HtmlAnswerWorkbench({
  entry,
  sessionViews = [],
  onSelectView,
  isFullscreen = false,
  onEnterFullscreen,
  onExitFullscreen,
  fallbackSessionKey = "",
}: HtmlAnswerWorkbenchProps) {
  const { t } = useTranslation();
  const { copied, copy } = useCopied();
  const frameRef = useRef<HtmlFrameHandle>(null);

  const [showSource, setShowSource] = useState(false);
  const [headings, setHeadings] = useState<HtmlHeadingItem[]>([]);
  const [pendingSelection, setPendingSelection] = useState<HtmlSelectionInfo | null>(null);
  const [annotationKind, setAnnotationKind] = useState<HtmlAnnotationKind>("comment");
  const [annotationNote, setAnnotationNote] = useState("");
  const [reviewTrayOpen, setReviewTrayOpen] = useState(false);
  const [draftStatus, setDraftStatus] = useState<"idle" | "inserted" | "unavailable">("idle");
  const [browserError, setBrowserError] = useState(false);

  const theme = useSyncExternalStore(subscribeTheme, themeSnapshot);
  const parsedTheme = useMemo<HtmlAnswerTheme>(() => JSON.parse(theme), [theme]);

  const zoom = useHtmlWorkbenchStore((s) => s.zoom);
  const widthMode = useHtmlWorkbenchStore((s) => s.widthMode);
  const tocOpen = useHtmlWorkbenchStore((s) => s.tocOpen);
  const annotations = useHtmlWorkbenchStore(
    (s) => s.annotationsByView[entry.id] ?? EMPTY_ANNOTATIONS,
  );
  const decisionsMap = useHtmlWorkbenchStore(
    (s) => s.decisionsByView[entry.id] ?? EMPTY_DECISIONS,
  );

  const setZoom = useHtmlWorkbenchStore((s) => s.setZoom);
  const setWidthMode = useHtmlWorkbenchStore((s) => s.setWidthMode);
  const setTocOpen = useHtmlWorkbenchStore((s) => s.setTocOpen);
  const addAnnotation = useHtmlWorkbenchStore((s) => s.addAnnotation);
  const removeAnnotation = useHtmlWorkbenchStore((s) => s.removeAnnotation);
  const clearAnnotations = useHtmlWorkbenchStore((s) => s.clearAnnotations);
  const setDecisionChoice = useHtmlWorkbenchStore((s) => s.setDecisionChoice);
  const clearDecisions = useHtmlWorkbenchStore((s) => s.clearDecisions);

  const displayTitle = entry.title || t("htmlAnswer.title");
  const decisionsList = useMemo(() => Object.values(decisionsMap), [decisionsMap]);
  const hasFeedback = decisionsList.length > 0 || annotations.length > 0;

  const srcDoc = useMemo(
    () => buildHtmlAnswerDocument(entry.source, parsedTheme, fileUrl),
    [entry.source, parsedTheme],
  );

  // Reset per-view transient UI state when switching views.
  useEffect(() => {
    setPendingSelection(null);
    setAnnotationNote("");
    setAnnotationKind("comment");
    setDraftStatus("idle");
    setBrowserError(false);
    setShowSource(false);
    setHeadings([]);
  }, [entry.id]);

  // Clear draft status toast after a few seconds.
  useEffect(() => {
    if (draftStatus === "idle") return;
    const timer = window.setTimeout(() => setDraftStatus("idle"), 4000);
    return () => window.clearTimeout(timer);
  }, [draftStatus]);

  const handleSelectDecision = useCallback(
    (payload: HtmlFrameDecisionPayload) => {
      setDecisionChoice(entry.id, payload);
    },
    [entry.id, setDecisionChoice],
  );

  const handleSelection = useCallback((selection: HtmlSelectionInfo | null) => {
    setPendingSelection(selection);
    if (!selection) {
      setAnnotationNote("");
    }
  }, []);

  const handleSubmitAnnotation = useCallback(() => {
    if (!pendingSelection) return;
    const trimmed = annotationNote.trim();
    if (!trimmed) return;
    addAnnotation(entry.id, {
      quote: pendingSelection.quote,
      sectionId: pendingSelection.sectionId,
      sectionTitle: pendingSelection.sectionTitle,
      kind: annotationKind,
      note: trimmed,
    });
    setPendingSelection(null);
    setAnnotationNote("");
    setAnnotationKind("comment");
    setReviewTrayOpen(true);
  }, [pendingSelection, annotationNote, annotationKind, addAnnotation, entry.id]);

  const handleOpenBrowser = useCallback(async () => {
    setBrowserError(false);
    try {
      const standalone = buildStandaloneHtmlExport(entry.source, parsedTheme, displayTitle);
      await openHtmlInSystemBrowser(standalone, displayTitle);
    } catch {
      setBrowserError(true);
    }
  }, [entry.source, parsedTheme, displayTitle]);

  const handleExportHtml = useCallback(() => {
    const standalone = buildStandaloneHtmlExport(entry.source, parsedTheme, displayTitle);
    downloadStandaloneHtml(standalone, displayTitle);
  }, [entry.source, parsedTheme, displayTitle]);

  const handleZoomOut = useCallback(() => {
    for (let i = ZOOM_LEVELS.length - 1; i >= 0; i -= 1) {
      if (ZOOM_LEVELS[i] < zoom - 0.001) {
        setZoom(ZOOM_LEVELS[i]);
        return;
      }
    }
  }, [zoom, setZoom]);

  const handleZoomIn = useCallback(() => {
    for (let i = 0; i < ZOOM_LEVELS.length; i += 1) {
      if (ZOOM_LEVELS[i] > zoom + 0.001) {
        setZoom(ZOOM_LEVELS[i]);
        return;
      }
    }
  }, [zoom, setZoom]);

  const handleSubmitVerdict = useCallback(
    (verdict: HtmlDecisionVerdict) => {
      const md = formatReviewFeedbackMarkdown(
        {
          viewTitle: displayTitle,
          verdict,
          decisions: decisionsList,
          annotations,
        },
        {
          header: t("htmlAnswer.feedbackHeader", { title: displayTitle }),
          verdictApproveRecommended: t("htmlAnswer.verdictApproveRecommended"),
          verdictApproveWithNotes: t("htmlAnswer.verdictApproveWithNotes"),
          verdictRequestChanges: t("htmlAnswer.verdictRequestChanges"),
          decisionsHeading: t("htmlAnswer.feedbackDecisions"),
          annotationsHeading: t("htmlAnswer.feedbackAnnotations"),
          kindComment: t("htmlAnswer.kindComment"),
          kindQuestion: t("htmlAnswer.kindQuestion"),
          kindChange: t("htmlAnswer.kindChange"),
        },
      );
      const targetKey = entry.sessionKey || fallbackSessionKey;
      const ok = submitReviewFeedbackToDraft(targetKey, md);
      setDraftStatus(ok ? "inserted" : "unavailable");
      if (ok && isFullscreen) {
        onExitFullscreen?.();
      }
    },
    [
      displayTitle,
      decisionsList,
      annotations,
      t,
      entry.sessionKey,
      fallbackSessionKey,
      isFullscreen,
      onExitFullscreen,
    ],
  );

  const handleFrameEscape = useCallback(() => {
    if (pendingSelection) {
      setPendingSelection(null);
      setAnnotationNote("");
      return;
    }
    if (isFullscreen) {
      onExitFullscreen?.();
    }
  }, [pendingSelection, isFullscreen, onExitFullscreen]);

  const handleClearReview = useCallback(() => {
    clearAnnotations(entry.id);
    clearDecisions(entry.id);
    setReviewTrayOpen(false);
  }, [clearAnnotations, clearDecisions, entry.id]);

  const kindLabel = (kind: HtmlAnnotationKind) => {
    if (kind === "question") return t("htmlAnswer.kindQuestion");
    if (kind === "change") return t("htmlAnswer.kindChange");
    return t("htmlAnswer.kindComment");
  };

  const canZoomOut = zoom > ZOOM_LEVELS[0] + 0.001;
  const canZoomIn = zoom < ZOOM_LEVELS[ZOOM_LEVELS.length - 1] - 0.001;

  return (
    <div className="flex h-full min-h-0 min-w-0 flex-col bg-background-primary-default text-text-primary">
      {/* Row 1: Title / View Switcher + Primary Actions */}
      <div className="flex shrink-0 flex-wrap items-center justify-between gap-2 border-b border-separator-border bg-background-secondary-default px-3 py-2">
        <div className="flex min-w-0 flex-1 items-center gap-2">
          <FileText className="size-4 shrink-0 text-text-secondary" aria-hidden />
          {sessionViews.length >= 2 && onSelectView ? (
            <select
              aria-label={t("htmlAnswer.viewSwitcher")}
              value={entry.id}
              onChange={(e) => onSelectView(e.target.value)}
              className="min-w-0 max-w-full flex-1 truncate rounded-md border border-border-component-detail-container bg-background-primary-default px-2 py-1 text-caption-1-semibold text-text-primary focus:outline-none focus:ring-1 focus:ring-border-accent-default"
            >
              {sessionViews.map((item, idx) => (
                <option key={item.id} value={item.id}>
                  {`v${idx + 1} · ${item.title || t("htmlAnswer.title")}`}
                </option>
              ))}
            </select>
          ) : (
            <span
              className="truncate text-body-2-semibold text-text-primary"
              title={displayTitle}
            >
              {displayTitle}
            </span>
          )}
        </div>

        <div className="flex shrink-0 items-center gap-1">
          <HtmlToolButton
            iconOnly={!isFullscreen}
            icon={ExternalLink}
            title={t("htmlAnswer.openBrowser")}
            aria-label={t("htmlAnswer.openBrowser")}
            onClick={() => void handleOpenBrowser()}
          >
            {isFullscreen ? t("htmlAnswer.openBrowser") : undefined}
          </HtmlToolButton>
          <HtmlToolButton
            iconOnly={!isFullscreen}
            icon={Download}
            title={t("htmlAnswer.exportHtml")}
            aria-label={t("htmlAnswer.exportHtml")}
            onClick={handleExportHtml}
          >
            {isFullscreen ? t("htmlAnswer.exportHtml") : undefined}
          </HtmlToolButton>
          <HtmlToolButton
            iconOnly={!isFullscreen}
            icon={copied ? Check : Copy}
            title={t(copied ? "common.copied" : "htmlAnswer.copySource")}
            aria-label={t(copied ? "common.copied" : "htmlAnswer.copySource")}
            onClick={() => copy(entry.source)}
          >
            {isFullscreen ? t(copied ? "common.copied" : "htmlAnswer.copySource") : undefined}
          </HtmlToolButton>
          <HtmlToolButton
            iconOnly={!isFullscreen}
            icon={Code}
            active={showSource}
            aria-expanded={showSource}
            title={t(showSource ? "htmlAnswer.hideSource" : "htmlAnswer.showSource")}
            aria-label={t(showSource ? "htmlAnswer.hideSource" : "htmlAnswer.showSource")}
            onClick={() => setShowSource((v) => !v)}
          >
            {isFullscreen
              ? t(showSource ? "htmlAnswer.hideSource" : "htmlAnswer.showSource")
              : undefined}
          </HtmlToolButton>
          {!isFullscreen && onEnterFullscreen && (
            <HtmlToolButton
              iconOnly
              icon={Maximize2}
              title={t("htmlAnswer.fullscreen")}
              aria-label={t("htmlAnswer.fullscreen")}
              onClick={onEnterFullscreen}
            />
          )}
          {isFullscreen && onExitFullscreen && (
            <Button
              size="xs"
              variant="secondary"
              leadingIcon={X}
              onClick={onExitFullscreen}
            >
              {t("htmlAnswer.exitFullscreen")}
            </Button>
          )}
        </div>
      </div>

      {/* Row 2: Reading Controls (TOC, Details Expand/Collapse, Width, Zoom) */}
      <div className="flex shrink-0 flex-wrap items-center justify-between gap-2 border-b border-separator-border bg-background-primary-default px-3 py-1.5">
        <div className="flex items-center gap-1">
          <HtmlToolButton
            icon={List}
            active={tocOpen}
            aria-expanded={tocOpen}
            onClick={() => setTocOpen(!tocOpen)}
          >
            {headings.length > 0
              ? `${t("htmlAnswer.toc")} (${headings.length})`
              : t("htmlAnswer.toc")}
          </HtmlToolButton>
          <HtmlToolButton
            iconOnly={!isFullscreen}
            icon={ChevronsUpDown}
            title={t("htmlAnswer.expandAllDetails")}
            aria-label={t("htmlAnswer.expandAllDetails")}
            onClick={() => frameRef.current?.setAllDetails(true)}
          >
            {isFullscreen ? t("htmlAnswer.expandAllDetails") : undefined}
          </HtmlToolButton>
          <HtmlToolButton
            iconOnly={!isFullscreen}
            icon={ChevronsDownUp}
            title={t("htmlAnswer.collapseAllDetails")}
            aria-label={t("htmlAnswer.collapseAllDetails")}
            onClick={() => frameRef.current?.setAllDetails(false)}
          >
            {isFullscreen ? t("htmlAnswer.collapseAllDetails") : undefined}
          </HtmlToolButton>
        </div>

        <div className="flex items-center gap-2">
          {/* Width mode toggle */}
          <div
            role="group"
            className="inline-flex items-center rounded-md border border-border-component-detail-container bg-background-secondary-default p-0.5"
          >
            <button
              type="button"
              aria-pressed={widthMode === "measure"}
              onClick={() => setWidthMode("measure")}
              className={`rounded px-2 py-0.5 text-caption-1-medium transition-colors ${
                widthMode === "measure"
                  ? "bg-background-primary-default text-text-primary shadow-xs"
                  : "text-text-tertiary hover:text-text-primary"
              }`}
            >
              {t("htmlAnswer.widthMeasure")}
            </button>
            <button
              type="button"
              aria-pressed={widthMode === "full"}
              onClick={() => setWidthMode("full")}
              className={`rounded px-2 py-0.5 text-caption-1-medium transition-colors ${
                widthMode === "full"
                  ? "bg-background-primary-default text-text-primary shadow-xs"
                  : "text-text-tertiary hover:text-text-primary"
              }`}
            >
              {t("htmlAnswer.widthFull")}
            </button>
          </div>

          {/* Zoom step controls */}
          <div className="inline-flex items-center rounded-md border border-border-component-detail-container bg-background-secondary-default p-0.5">
            <button
              type="button"
              disabled={!canZoomOut}
              title={t("htmlAnswer.zoomOut")}
              aria-label={t("htmlAnswer.zoomOut")}
              onClick={handleZoomOut}
              className="rounded px-1.5 py-0.5 text-caption-1-medium text-text-secondary transition-colors hover:bg-background-primary-default hover:text-text-primary disabled:opacity-40"
            >
              A-
            </button>
            <button
              type="button"
              title={t("htmlAnswer.zoomReset")}
              aria-label={t("htmlAnswer.zoomReset")}
              onClick={() => setZoom(1)}
              className="min-w-[3.25rem] rounded px-1.5 py-0.5 text-center text-caption-1-medium tabular-nums text-text-primary hover:bg-background-primary-default"
            >
              {`${Math.round(zoom * 100)}%`}
            </button>
            <button
              type="button"
              disabled={!canZoomIn}
              title={t("htmlAnswer.zoomIn")}
              aria-label={t("htmlAnswer.zoomIn")}
              onClick={handleZoomIn}
              className="rounded px-1.5 py-0.5 text-caption-1-medium text-text-secondary transition-colors hover:bg-background-primary-default hover:text-text-primary disabled:opacity-40"
            >
              A+
            </button>
          </div>
        </div>
      </div>

      {browserError && (
        <div
          role="alert"
          className="flex shrink-0 items-center justify-between gap-2 border-b border-separator-border bg-background-secondary-default px-3 py-1.5 text-caption-1-regular text-text-secondary"
        >
          <span>{t("htmlAnswer.browserOpenError")}</span>
          <button
            type="button"
            onClick={() => setBrowserError(false)}
            className="text-text-tertiary hover:text-text-primary"
            aria-label={t("htmlAnswer.annotateCancel")}
          >
            <X className="size-3.5" aria-hidden />
          </button>
        </div>
      )}

      <Collapsible open={showSource} seconds={0.2}>
        <pre className="m-0 max-h-64 overflow-auto whitespace-pre border-b border-separator-border bg-background-secondary-default p-3 text-caption-1-regular text-text-secondary">
          <code>{entry.source.slice(0, HTML_ANSWER_LIMIT_BYTES)}</code>
        </pre>
      </Collapsible>

      {/* Main Content Area: Collapsible TOC + Independent Scroll Frame + Inline Annotator */}
      <div
        className={`flex min-h-0 flex-1 overflow-hidden ${isFullscreen ? "flex-row" : "flex-col"}`}
      >
        {tocOpen && (
          <nav
            aria-label={t("htmlAnswer.toc")}
            className={
              isFullscreen
                ? "w-64 shrink-0 overflow-y-auto border-r border-separator-border bg-background-secondary-default/60 p-2.5"
                : "max-h-44 shrink-0 overflow-y-auto border-b border-separator-border bg-background-secondary-default/60 px-2.5 py-2"
            }
          >
            {headings.length === 0 ? (
              <p className="m-0 px-2 py-1 text-caption-1-regular text-text-tertiary">
                {t("htmlAnswer.tocEmpty")}
              </p>
            ) : (
              <ul className="m-0 list-none space-y-0.5 p-0">
                {headings.map((h) => (
                  <li key={h.id}>
                    <button
                      type="button"
                      onClick={() => frameRef.current?.scrollToHeading(h.id)}
                      className={`block w-full truncate rounded-md py-1 pr-2 text-left text-caption-1-regular transition-colors hover:bg-background-primary-default hover:text-text-primary ${
                        h.level === 1
                          ? "pl-2 font-medium text-text-primary"
                          : h.level === 2
                            ? "pl-4 text-text-secondary"
                            : "pl-7 text-text-tertiary"
                      }`}
                      title={h.text}
                    >
                      {h.text}
                    </button>
                  </li>
                ))}
              </ul>
            )}
          </nav>
        )}

        <div className="relative min-h-0 flex-1 overflow-hidden">
          <HtmlFrame
            ref={frameRef}
            key={`${entry.id}|${theme}`}
            srcDoc={srcDoc}
            title={displayTitle}
            fill
            widthMode={widthMode}
            zoom={zoom}
            selectedDecisions={decisionsMap}
            onHeadingsChange={setHeadings}
            onSelectDecision={handleSelectDecision}
            onSelection={handleSelection}
            onEscape={handleFrameEscape}
          />

          {/* Floating Selection Annotation Bar */}
          {pendingSelection && (
            <div
              role="region"
              aria-label={t("htmlAnswer.annotateTitle")}
              className="absolute inset-x-3 bottom-3 z-20 rounded-xl border border-border-component-detail-container bg-background-secondary-default/95 p-3 shadow-lg backdrop-blur-md"
            >
              <div className="mb-2 flex items-center justify-between gap-2">
                <div className="flex min-w-0 items-center gap-2">
                  <span className="text-caption-1-semibold text-text-primary">
                    {t("htmlAnswer.annotateTitle")}
                  </span>
                  {pendingSelection.sectionTitle && (
                    <span className="truncate rounded bg-background-primary-default px-1.5 py-0.5 text-caption-2-regular text-text-tertiary">
                      {pendingSelection.sectionTitle}
                    </span>
                  )}
                </div>
                <button
                  type="button"
                  onClick={() => {
                    setPendingSelection(null);
                    setAnnotationNote("");
                  }}
                  aria-label={t("htmlAnswer.annotateCancel")}
                  className="rounded p-0.5 text-text-tertiary hover:bg-background-primary-default hover:text-text-primary"
                >
                  <X className="size-3.5" aria-hidden />
                </button>
              </div>

              <blockquote className="m-0 mb-2 line-clamp-2 border-l-2 border-border-accent-default pl-2 text-caption-1-regular text-text-secondary">
                {pendingSelection.quote}
              </blockquote>

              <div className="mb-2 flex flex-wrap items-center gap-1.5">
                <button
                  type="button"
                  aria-pressed={annotationKind === "comment"}
                  onClick={() => setAnnotationKind("comment")}
                  className={`rounded-full border px-2.5 py-0.5 text-caption-1-medium transition-colors ${
                    annotationKind === "comment"
                      ? "border-border-accent-default bg-background-primary-default text-text-primary"
                      : "border-separator-border text-text-tertiary hover:text-text-primary"
                  }`}
                >
                  {t("htmlAnswer.kindComment")}
                </button>
                <button
                  type="button"
                  aria-pressed={annotationKind === "question"}
                  onClick={() => setAnnotationKind("question")}
                  className={`rounded-full border px-2.5 py-0.5 text-caption-1-medium transition-colors ${
                    annotationKind === "question"
                      ? "border-border-accent-default bg-background-primary-default text-text-primary"
                      : "border-separator-border text-text-tertiary hover:text-text-primary"
                  }`}
                >
                  {t("htmlAnswer.kindQuestion")}
                </button>
                <button
                  type="button"
                  aria-pressed={annotationKind === "change"}
                  onClick={() => setAnnotationKind("change")}
                  className={`rounded-full border px-2.5 py-0.5 text-caption-1-medium transition-colors ${
                    annotationKind === "change"
                      ? "border-border-accent-default bg-background-primary-default text-text-primary"
                      : "border-separator-border text-text-tertiary hover:text-text-primary"
                  }`}
                >
                  {t("htmlAnswer.kindChange")}
                </button>
              </div>

              <textarea
                rows={2}
                autoFocus
                value={annotationNote}
                onChange={(e) => setAnnotationNote(e.target.value)}
                onKeyDown={(e) => {
                  if ((e.ctrlKey || e.metaKey) && e.key === "Enter") {
                    e.preventDefault();
                    handleSubmitAnnotation();
                  } else if (e.key === "Escape") {
                    e.preventDefault();
                    setPendingSelection(null);
                    setAnnotationNote("");
                  }
                }}
                placeholder={t("htmlAnswer.annotatePlaceholder")}
                className="mb-2 block w-full resize-none rounded-lg border border-border-component-detail-container bg-background-primary-default px-2.5 py-1.5 text-body-2-regular text-text-primary placeholder:text-text-tertiary focus:outline-none focus:ring-1 focus:ring-border-accent-default"
              />

              <div className="flex items-center justify-end gap-1.5">
                <HtmlToolButton
                  onClick={() => {
                    setPendingSelection(null);
                    setAnnotationNote("");
                  }}
                >
                  {t("htmlAnswer.annotateCancel")}
                </HtmlToolButton>
                <Button
                  size="xs"
                  variant="primary"
                  disabled={!annotationNote.trim()}
                  onClick={handleSubmitAnnotation}
                >
                  {t("htmlAnswer.annotateAdd")}
                </Button>
              </div>
            </div>
          )}
        </div>
      </div>

      {/* Bottom Review & Decision Footer */}
      <div className="shrink-0 border-t border-separator-border bg-background-secondary-default">
        {hasFeedback && (
          <div className="border-b border-separator-border px-3 py-1.5">
            <div className="flex items-center justify-between gap-2">
              <button
                type="button"
                aria-expanded={reviewTrayOpen}
                onClick={() => setReviewTrayOpen((v) => !v)}
                className="flex min-w-0 items-center gap-2 text-caption-1-medium text-text-secondary hover:text-text-primary"
              >
                {reviewTrayOpen ? (
                  <ChevronDown className="size-3.5 shrink-0" aria-hidden />
                ) : (
                  <ChevronUp className="size-3.5 shrink-0" aria-hidden />
                )}
                {decisionsList.length > 0 && (
                  <span className="rounded-full bg-background-primary-default px-2 py-0.5 text-caption-2-medium text-text-primary">
                    {t("htmlAnswer.decisionsSelectedCount", { count: decisionsList.length })}
                  </span>
                )}
                {annotations.length > 0 && (
                  <span className="rounded-full bg-background-primary-default px-2 py-0.5 text-caption-2-medium text-text-primary">
                    {t("htmlAnswer.annotationsCount", { count: annotations.length })}
                  </span>
                )}
              </button>
              <HtmlToolButton onClick={handleClearReview}>
                {t("htmlAnswer.clearReview")}
              </HtmlToolButton>
            </div>

            {reviewTrayOpen && (
              <div className="mt-2 max-h-40 space-y-2 overflow-y-auto pr-1">
                {decisionsList.length > 0 && (
                  <div className="flex flex-wrap gap-1.5">
                    {decisionsList.map((d) => (
                      <button
                        key={d.decisionId}
                        type="button"
                        onClick={() => setDecisionChoice(entry.id, d)}
                        className="inline-flex items-center gap-1 rounded-md border border-border-component-detail-container bg-background-primary-default px-2 py-0.5 text-caption-2-medium text-text-primary hover:border-border-accent-default"
                      >
                        <span>
                          {d.decisionTitle
                            ? `${d.decisionId} (${d.decisionTitle}): ${d.optionLabel}`
                            : `${d.decisionId}: ${d.optionLabel}`}
                        </span>
                        <X className="size-3 text-text-tertiary" aria-hidden />
                      </button>
                    ))}
                  </div>
                )}

                {annotations.length > 0 && (
                  <ul className="m-0 list-none space-y-1.5 p-0">
                    {annotations.map((ann) => (
                      <li
                        key={ann.id}
                        className="flex items-start justify-between gap-2 rounded-lg border border-separator-border bg-background-primary-default px-2.5 py-1.5"
                      >
                        <div className="min-w-0 flex-1 space-y-0.5">
                          <div className="flex flex-wrap items-center gap-1.5">
                            <span className="rounded bg-background-secondary-default px-1.5 py-0.5 text-caption-2-semibold text-text-primary">
                              {kindLabel(ann.kind)}
                            </span>
                            {ann.sectionTitle &&
                              (ann.sectionId ? (
                                <button
                                  type="button"
                                  onClick={() => frameRef.current?.scrollToHeading(ann.sectionId!)}
                                  className="truncate text-caption-2-regular text-text-tertiary underline-offset-2 hover:text-text-primary hover:underline"
                                >
                                  {ann.sectionTitle}
                                </button>
                              ) : (
                                <span className="truncate text-caption-2-regular text-text-tertiary">
                                  {ann.sectionTitle}
                                </span>
                              ))}
                          </div>
                          <p className="m-0 truncate text-caption-2-regular text-text-tertiary">
                            {`“${ann.quote}”`}
                          </p>
                          <p className="m-0 text-caption-1-regular text-text-primary">{ann.note}</p>
                        </div>
                        <button
                          type="button"
                          aria-label={t("htmlAnswer.removeAnnotation")}
                          title={t("htmlAnswer.removeAnnotation")}
                          onClick={() => removeAnnotation(entry.id, ann.id)}
                          className="shrink-0 rounded p-1 text-text-tertiary hover:bg-background-secondary-default hover:text-text-primary"
                        >
                          <Trash2 className="size-3.5" aria-hidden />
                        </button>
                      </li>
                    ))}
                  </ul>
                )}
              </div>
            )}
          </div>
        )}

        <div className="flex flex-wrap items-center justify-between gap-2 px-3 py-2">
          <div className="min-w-0 flex-1">
            {draftStatus === "inserted" && (
              <span role="status" className="text-caption-1-medium text-text-primary">
                {t("htmlAnswer.insertedToDraft")}
              </span>
            )}
            {draftStatus === "unavailable" && (
              <span role="alert" className="text-caption-1-medium text-text-secondary">
                {t("htmlAnswer.draftUnavailable")}
              </span>
            )}
          </div>
          <div className="flex shrink-0 flex-wrap items-center gap-1.5">
            {hasFeedback ? (
              <Button
                size="xs"
                variant="primary"
                onClick={() => handleSubmitVerdict("approve_with_notes")}
              >
                {`${t("htmlAnswer.verdictApproveWithNotes")} (${decisionsList.length + annotations.length})`}
              </Button>
            ) : (
              <Button
                size="xs"
                variant="primary"
                onClick={() => handleSubmitVerdict("approve_recommended")}
              >
                {t("htmlAnswer.verdictApproveRecommended")}
              </Button>
            )}
            <Button
              size="xs"
              variant="secondary"
              onClick={() => handleSubmitVerdict("request_changes")}
            >
              {t("htmlAnswer.verdictRequestChanges")}
            </Button>
          </div>
        </div>
      </div>
    </div>
  );
}

export interface HtmlAnswerFullscreenPortalProps {
  open: boolean;
  entry: HtmlAnswerEntry | null;
  sessionViews?: readonly HtmlAnswerEntry[];
  onSelectView?: (viewId: string) => void;
  onClose: () => void;
  fallbackSessionKey?: string;
}

/** Top-level Portal fullscreen workbench so virtualized MessageTimeline
 *  unmounts can never destroy an active reading session. */
export function HtmlAnswerFullscreenPortal({
  open,
  entry,
  sessionViews,
  onSelectView,
  onClose,
  fallbackSessionKey,
}: HtmlAnswerFullscreenPortalProps) {
  const { t } = useTranslation();

  useEffect(() => {
    if (!open) return;
    const onKeyDown = (event: KeyboardEvent) => {
      if (event.key !== "Escape" || event.defaultPrevented) return;
      if (document.querySelector("dialog[open]")) return;
      const active = document.activeElement as HTMLElement | null;
      if (
        active &&
        (active.tagName === "INPUT" ||
          active.tagName === "TEXTAREA" ||
          active.tagName === "SELECT" ||
          active.isContentEditable)
      ) {
        return;
      }
      onClose();
    };
    window.addEventListener("keydown", onKeyDown);
    return () => window.removeEventListener("keydown", onKeyDown);
  }, [open, onClose]);

  if (!open || !entry || typeof document === "undefined") return null;

  return createPortal(
    <div
      role="dialog"
      aria-modal="true"
      aria-label={entry.title || t("htmlAnswer.title")}
      className="fixed inset-0 z-50 flex flex-col bg-background-primary-default text-text-primary"
    >
      <HtmlAnswerWorkbench
        entry={entry}
        sessionViews={sessionViews}
        onSelectView={onSelectView}
        isFullscreen
        onExitFullscreen={onClose}
        fallbackSessionKey={fallbackSessionKey}
      />
    </div>,
    document.body,
  );
}

export function HtmlAnswerSidePanel(_props: { workspacePath?: string; visible?: boolean }) {
  const { t } = useTranslation();
  const [fullscreen, setFullscreen] = useState(false);

  const active = useChatStore((s) => s.active);
  const currentSessionKey = active
    ? sessionKey(active.engine, active.sessionId, active.workspacePath)
    : "";

  const views = useHtmlWorkbenchStore((s) => s.views);
  const sessionIds = useHtmlWorkbenchStore((s) =>
    currentSessionKey ? (s.sessionOrder[currentSessionKey] ?? EMPTY_IDS) : EMPTY_IDS,
  );
  const activeViewId = useHtmlWorkbenchStore((s) => s.activeViewId);
  const selectView = useHtmlWorkbenchStore((s) => s.selectView);

  const sessionViews = useMemo(() => {
    const list: HtmlAnswerEntry[] = [];
    for (const id of sessionIds) {
      const item = views[id];
      if (item) list.push(item);
    }
    return list;
  }, [sessionIds, views]);

  const currentEntry = useMemo<HtmlAnswerEntry | null>(() => {
    if (sessionViews.length > 0) {
      if (activeViewId) {
        const matched = sessionViews.find((v) => v.id === activeViewId);
        if (matched) return matched;
      }
      return sessionViews[sessionViews.length - 1];
    }
    if (activeViewId && views[activeViewId]) {
      const candidate = views[activeViewId];
      if (!currentSessionKey || !candidate.sessionKey || candidate.sessionKey === currentSessionKey) {
        return candidate;
      }
    }
    return null;
  }, [sessionViews, activeViewId, views, currentSessionKey]);

  const allViewsForSwitcher = useMemo(() => {
    if (sessionViews.length > 0) return sessionViews;
    return currentEntry ? [currentEntry] : [];
  }, [sessionViews, currentEntry]);

  if (!currentEntry) {
    return (
      <div className="flex h-full flex-col items-center justify-center gap-2 px-6 text-center">
        <FileText className="size-8 text-text-tertiary" aria-hidden />
        <p className="m-0 text-body-2-semibold text-text-primary">
          {t("htmlAnswer.emptyPanelTitle")}
        </p>
        <p className="m-0 max-w-xs text-caption-1-regular text-text-tertiary">
          {t("htmlAnswer.emptyPanelHint")}
        </p>
      </div>
    );
  }

  return (
    <>
      <HtmlAnswerWorkbench
        entry={currentEntry}
        sessionViews={allViewsForSwitcher}
        onSelectView={selectView}
        onEnterFullscreen={() => setFullscreen(true)}
        fallbackSessionKey={currentSessionKey}
      />
      <HtmlAnswerFullscreenPortal
        open={fullscreen}
        entry={currentEntry}
        sessionViews={allViewsForSwitcher}
        onSelectView={selectView}
        onClose={() => setFullscreen(false)}
        fallbackSessionKey={currentSessionKey}
      />
    </>
  );
}
