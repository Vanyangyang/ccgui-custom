import {
  forwardRef,
  useCallback,
  useEffect,
  useImperativeHandle,
  useRef,
  useState,
} from "react";
import { createPortal } from "react-dom";
import { useTranslation } from "react-i18next";
import { ImageLightbox } from "@/components/base/image-lightbox";
import {
  submitImageAnnotation,
  useImageAnnotationTarget,
} from "@/features/chat/components/image-annotation-target";
import { openExternal } from "@/lib/platform";
import { HTML_ANSWER_TOKENS, readHtmlAnswerTheme } from "./document";
import type { HtmlDecisionChoice, HtmlWidthMode } from "./workbench-store";

/** Scripts stay disabled: `allow-same-origin` alone lets the host size the
 *  frame, route links, and bind safe host-side interactions, while the view
 *  itself can never execute code. */
export const HTML_ANSWER_SANDBOX = "allow-same-origin";
export const HTML_FRAME_MIN_HEIGHT = 48;
export const HTML_FRAME_MAX_HEIGHT = 20_000;

const SVG_CLICK_MIN_SIZE = 120;
const SELECTION_MIN_LEN = 2;
const SELECTION_MAX_LEN = 240;
const COPY_FEEDBACK_MS = 1600;

const THEME_ATTRS = ["class", "style", "data-theme", "data-theme-preset", "data-accent"];

export interface HtmlHeadingItem {
  id: string;
  level: number;
  text: string;
}

export interface HtmlSelectionRect {
  top: number;
  left: number;
  bottom: number;
  right: number;
  width: number;
  height: number;
}

export interface HtmlSelectionInfo {
  quote: string;
  sectionId?: string;
  sectionTitle?: string;
  rect: HtmlSelectionRect;
}

export interface HtmlFrameImagePayload {
  src: string;
  alt: string;
  localPath?: string;
  isSvg: boolean;
}

export interface HtmlFrameDecisionPayload {
  decisionId: string;
  decisionTitle?: string;
  optionId: string;
  optionLabel: string;
}

export interface HtmlFrameHandle {
  scrollToHeading: (id: string) => void;
  setAllDetails: (open: boolean) => void;
}

export interface HtmlFrameProps {
  srcDoc: string;
  title: string;
  initialHeight?: number;
  onHeight?: (height: number) => void;
  fill?: boolean;
  widthMode?: HtmlWidthMode;
  zoom?: number;
  selectedDecisions?: Record<string, HtmlDecisionChoice>;
  onHeadingsChange?: (headings: HtmlHeadingItem[]) => void;
  onSelectDecision?: (payload: HtmlFrameDecisionPayload) => void;
  onSelection?: (selection: HtmlSelectionInfo | null) => void;
  onEscape?: () => void;
  onOpenImage?: (payload: HtmlFrameImagePayload) => void;
}

export function subscribeTheme(onChange: () => void): () => void {
  if (typeof MutationObserver === "undefined" || typeof document === "undefined") {
    return () => {};
  }
  const observer = new MutationObserver(onChange);
  observer.observe(document.documentElement, {
    attributes: true,
    attributeFilter: THEME_ATTRS,
  });
  return () => observer.disconnect();
}

export function themeSnapshot(): string {
  return JSON.stringify(readHtmlAnswerTheme());
}

function applyDynamicProps(
  doc: Document,
  widthMode: HtmlWidthMode,
  zoom: number,
  selectedDecisions?: Record<string, HtmlDecisionChoice>,
) {
  if (!doc.documentElement) return;
  doc.documentElement.dataset.width = widthMode;
  doc.documentElement.style.setProperty("--ccgui-zoom", String(zoom));

  const decisionBlocks = doc.querySelectorAll("[data-decision]");
  for (const block of decisionBlocks) {
    const decisionId = block.getAttribute("data-decision")?.trim() ?? "";
    const chosenOptionId = decisionId ? selectedDecisions?.[decisionId]?.optionId : undefined;
    const options = block.querySelectorAll("[data-option]");
    for (const option of options) {
      const optionId = option.getAttribute("data-option")?.trim() ?? "";
      if (chosenOptionId && optionId === chosenOptionId) {
        option.setAttribute("data-cc-selected", "true");
        option.setAttribute("aria-pressed", "true");
      } else {
        option.removeAttribute("data-cc-selected");
        option.setAttribute("aria-pressed", "false");
      }
    }
  }
}

function measureDocumentHeight(doc: Document): number {
  const root = doc.getElementById("ccgui-doc-root");
  let rawHeight = 0;
  if (root) {
    const rect = root.getBoundingClientRect();
    const view = doc.defaultView;
    const bodyStyle = doc.body && view ? view.getComputedStyle(doc.body) : null;
    const padTop = bodyStyle ? Number.parseFloat(bodyStyle.paddingTop) || 0 : 0;
    const padBottom = bodyStyle ? Number.parseFloat(bodyStyle.paddingBottom) || 0 : 0;
    const rootStyle = view ? view.getComputedStyle(root) : null;
    const marTop = rootStyle ? Number.parseFloat(rootStyle.marginTop) || 0 : 0;
    const marBottom = rootStyle ? Number.parseFloat(rootStyle.marginBottom) || 0 : 0;
    rawHeight = Math.ceil(rect.height + padTop + padBottom + marTop + marBottom);
  }
  // Fallback for environments like jsdom where getBoundingClientRect() returns 0
  // or documents without #ccgui-doc-root.
  if (rawHeight <= 0) {
    rawHeight = Math.ceil(
      Math.max(doc.body?.scrollHeight ?? 0, doc.documentElement?.scrollHeight ?? 0),
    );
  }
  return rawHeight;
}

function extractHeadings(doc: Document): HtmlHeadingItem[] {
  const nodes = doc.querySelectorAll("h1, h2, h3");
  const headings: HtmlHeadingItem[] = [];
  let fallbackIndex = 1;
  for (const node of nodes) {
    const text = (node.textContent ?? "").replace(/\s+/g, " ").trim();
    if (!text) continue;
    let id = node.getAttribute("id")?.trim() ?? "";
    if (!id) {
      while (doc.getElementById(`cc-sec-${fallbackIndex}`)) {
        fallbackIndex += 1;
      }
      id = `cc-sec-${fallbackIndex}`;
      fallbackIndex += 1;
      node.setAttribute("id", id);
    }
    const level = Number(node.tagName.slice(1)) || 2;
    headings.push({ id, level, text });
  }
  return headings;
}

function findNearestHeading(
  doc: Document,
  node: Node,
): { sectionId?: string; sectionTitle?: string } {
  const headings = Array.from(doc.querySelectorAll("h1, h2, h3"));
  for (let i = headings.length - 1; i >= 0; i -= 1) {
    const heading = headings[i];
    if (
      heading.contains(node) ||
      (heading.compareDocumentPosition(node) & Node.DOCUMENT_POSITION_FOLLOWING) !== 0
    ) {
      const text = (heading.textContent ?? "").replace(/\s+/g, " ").trim();
      const id = heading.getAttribute("id")?.trim() || undefined;
      return {
        sectionId: id,
        sectionTitle: text || undefined,
      };
    }
  }
  return {};
}

function extractDecisionPayload(
  optionEl: Element,
  decisionEl: Element,
): HtmlFrameDecisionPayload | null {
  const decisionId = (decisionEl.getAttribute("data-decision") ?? "").trim();
  const optionId = (optionEl.getAttribute("data-option") ?? "").trim();
  if (!decisionId || !optionId) return null;
  const decisionTitle = (decisionEl.getAttribute("data-decision-title") ?? "").trim() || undefined;
  const attrLabel = (optionEl.getAttribute("data-option-label") ?? "").trim();
  const optionLabel =
    attrLabel ||
    (optionEl.textContent ?? "").replace(/\s+/g, " ").trim().slice(0, 80) ||
    optionId;
  return { decisionId, decisionTitle, optionId, optionLabel };
}

/** Realm-safe Element coercion for nodes coming from an iframe's contentDocument
 *  where `target instanceof window.Element` is always false. */
function asElement(target: EventTarget | null): Element | null {
  if (!target || typeof target !== "object") return null;
  const node = target as Node;
  if (node.nodeType === 1) return target as Element;
  return node.parentElement ?? null;
}

function serializeSvgToDataUrl(svg: SVGSVGElement, doc: Document): string | null {
  const Serializer =
    doc.defaultView?.XMLSerializer ??
    (typeof XMLSerializer !== "undefined" ? XMLSerializer : undefined);
  if (!Serializer) return null;
  try {
    const clone = svg.cloneNode(true) as SVGSVGElement;
    if (!clone.getAttribute("xmlns")) {
      clone.setAttribute("xmlns", "http://www.w3.org/2000/svg");
    }
    if (!clone.getAttribute("xmlns:xlink") && clone.querySelector("[*|href]")) {
      clone.setAttribute("xmlns:xlink", "http://www.w3.org/1999/xlink");
    }
    const rect = svg.getBoundingClientRect();
    if (!clone.getAttribute("width") && rect.width > 0) {
      clone.setAttribute("width", String(Math.ceil(rect.width)));
    }
    if (!clone.getAttribute("height") && rect.height > 0) {
      clone.setAttribute("height", String(Math.ceil(rect.height)));
    }

    // Inline resolved --ccgui-* custom properties so standalone SVG rendering in
    // <img> preserves the exact active light/dark theme colors.
    const view = doc.defaultView;
    if (view && doc.documentElement) {
      const rootStyle = view.getComputedStyle(doc.documentElement);
      const bodyStyle = doc.body ? view.getComputedStyle(doc.body) : rootStyle;
      const decls: string[] = [];
      const tokenNames = [
        ...Object.keys(HTML_ANSWER_TOKENS),
        "--ccgui-accent-soft",
        "--ccgui-accent-border",
        "--ccgui-positive-soft",
        "--ccgui-positive-border",
        "--ccgui-warning-soft",
        "--ccgui-warning-border",
        "--ccgui-danger-soft",
        "--ccgui-danger-border",
        "--ccgui-radius",
        "--ccgui-radius-sm",
      ];
      for (const name of tokenNames) {
        const value = rootStyle.getPropertyValue(name).trim();
        if (value) decls.push(`${name}:${value}`);
      }
      if (bodyStyle.color) decls.push(`color:${bodyStyle.color}`);
      if (bodyStyle.fontFamily) decls.push(`font-family:${bodyStyle.fontFamily}`);
      if (decls.length > 0) {
        const styleEl = doc.createElementNS("http://www.w3.org/2000/svg", "style");
        styleEl.textContent = `:root,svg{${decls.join(";")}}`;
        clone.insertBefore(styleEl, clone.firstChild);
      }
    }

    const serialized = new Serializer().serializeToString(clone);
    return `data:image/svg+xml;charset=utf-8,${encodeURIComponent(serialized)}`;
  } catch {
    return null;
  }
}

function createCopyIcon(doc: Document): SVGSVGElement {
  const ns = "http://www.w3.org/2000/svg";
  const svg = doc.createElementNS(ns, "svg");
  svg.setAttribute("width", "14");
  svg.setAttribute("height", "14");
  svg.setAttribute("viewBox", "0 0 24 24");
  svg.setAttribute("fill", "none");
  svg.setAttribute("stroke", "currentColor");
  svg.setAttribute("stroke-width", "2");
  svg.setAttribute("stroke-linecap", "round");
  svg.setAttribute("stroke-linejoin", "round");
  svg.setAttribute("aria-hidden", "true");
  const rect = doc.createElementNS(ns, "rect");
  rect.setAttribute("x", "9");
  rect.setAttribute("y", "9");
  rect.setAttribute("width", "13");
  rect.setAttribute("height", "13");
  rect.setAttribute("rx", "2");
  rect.setAttribute("ry", "2");
  const path = doc.createElementNS(ns, "path");
  path.setAttribute("d", "M5 15H4a2 2 0 0 1-2-2V4a2 2 0 0 1 2-2h9a2 2 0 0 1 2 2v1");
  svg.appendChild(rect);
  svg.appendChild(path);
  return svg;
}

function readPreCodeText(pre: Element): string {
  const code = pre.querySelector(":scope > code");
  if (code && !code.querySelector('[data-cc-copy-btn="true"]')) {
    return code.textContent ?? "";
  }
  const clone = pre.cloneNode(true) as Element;
  for (const btn of clone.querySelectorAll('[data-cc-copy-btn="true"]')) {
    btn.remove();
  }
  return clone.textContent ?? "";
}

interface AttachCallbacks {
  fill: boolean;
  onHeight: (height: number) => void;
  onHeadingsChange?: (headings: HtmlHeadingItem[]) => void;
  onSelectDecision?: (payload: HtmlFrameDecisionPayload) => void;
  onSelection?: (selection: HtmlSelectionInfo | null) => void;
  onEscape?: () => void;
  onOpenImage: (payload: HtmlFrameImagePayload) => void;
  isLightboxOpen: () => boolean;
  copyLabel: string;
  copiedLabel: string;
  zoomImageLabel: string;
  getDynamic: () => {
    widthMode: HtmlWidthMode;
    zoom: number;
    selectedDecisions?: Record<string, HtmlDecisionChoice>;
  };
}

function attachFrame(
  frame: HTMLIFrameElement,
  callbacksRef: React.MutableRefObject<AttachCallbacks>,
): { detach: () => void; measure: () => void } {
  const doc = frame.contentDocument;
  if (!doc?.documentElement) {
    return { detach: () => {}, measure: () => {} };
  }

  const timers = new Set<number>();
  let selectionTimer: number | null = null;

  const scheduleTimer = (fn: () => void, ms: number): number => {
    const id = window.setTimeout(() => {
      timers.delete(id);
      fn();
    }, ms);
    timers.add(id);
    return id;
  };

  const measure = () => {
    if (callbacksRef.current.fill) return;
    const raw = measureDocumentHeight(doc);
    if (raw > 0) {
      callbacksRef.current.onHeight(
        Math.min(HTML_FRAME_MAX_HEIGHT, Math.max(HTML_FRAME_MIN_HEIGHT, raw)),
      );
    }
  };

  // Apply dynamic props right away before measuring so width/zoom are accurate.
  const dyn = callbacksRef.current.getDynamic();
  applyDynamicProps(doc, dyn.widthMode, dyn.zoom, dyn.selectedDecisions);

  // Enhance decision options for keyboard accessibility.
  for (const option of doc.querySelectorAll("[data-decision] [data-option]")) {
    if (!option.hasAttribute("tabindex")) option.setAttribute("tabindex", "0");
    if (!option.hasAttribute("role")) option.setAttribute("role", "button");
  }

  // Inject host-managed copy buttons into <pre> blocks without executing any document JS.
  for (const pre of doc.querySelectorAll("pre")) {
    if (pre.querySelector('[data-cc-copy-btn="true"]')) continue;
    const btn = doc.createElement("button");
    btn.type = "button";
    btn.className = "cc-code-copy";
    btn.setAttribute("data-cc-copy-btn", "true");
    btn.setAttribute("aria-label", callbacksRef.current.copyLabel);
    btn.title = callbacksRef.current.copyLabel;
    btn.appendChild(createCopyIcon(doc));
    pre.appendChild(btn);
  }

  // Hint zoomability on large diagrams.
  for (const svg of doc.querySelectorAll("svg")) {
    if (svg.closest("a[href], button, [data-cc-copy-btn], [data-option]")) continue;
    const rect = svg.getBoundingClientRect();
    if (Math.max(rect.width, rect.height) >= SVG_CLICK_MIN_SIZE) {
      svg.style.cursor = "zoom-in";
    }
  }

  // Scan headings once attached and notify parent.
  const headings = extractHeadings(doc);
  callbacksRef.current.onHeadingsChange?.(headings);

  const openSvg = (svg: SVGSVGElement) => {
    const dataUrl = serializeSvgToDataUrl(svg, doc);
    if (!dataUrl) return;
    const alt =
      svg.getAttribute("aria-label")?.trim() ||
      svg.querySelector("title")?.textContent?.trim() ||
      callbacksRef.current.zoomImageLabel;
    callbacksRef.current.onOpenImage({ src: dataUrl, alt, isSvg: true });
  };

  const click = (event: MouseEvent) => {
    const targetEl = asElement(event.target);
    if (!targetEl) return;

    // 1. Code block copy button
    const copyBtn = targetEl.closest<HTMLButtonElement>('[data-cc-copy-btn="true"]');
    if (copyBtn) {
      event.preventDefault();
      event.stopPropagation();
      const pre = copyBtn.closest("pre");
      if (!pre) return;
      const text = readPreCodeText(pre);
      void navigator.clipboard?.writeText(text).catch(() => {});
      copyBtn.setAttribute("data-copied", "true");
      copyBtn.textContent = `✓ ${callbacksRef.current.copiedLabel}`;
      scheduleTimer(() => {
        copyBtn.removeAttribute("data-copied");
        copyBtn.replaceChildren(createCopyIcon(doc));
      }, COPY_FEEDBACK_MS);
      return;
    }

    // 2. Anchor routing: smooth in-page #id scroll, external https?://, block all else
    const anchor = targetEl.closest("a[href]");
    if (anchor) {
      const href = (anchor.getAttribute("href") ?? "").trim();
      event.preventDefault();
      if (href.startsWith("#")) {
        const rawId = href.slice(1);
        if (rawId) {
          let decodedId = rawId;
          try {
            decodedId = decodeURIComponent(rawId);
          } catch {
            // Keep raw id when percent-decoding fails.
          }
          const targetNode = doc.getElementById(decodedId) ?? doc.getElementById(rawId);
          targetNode?.scrollIntoView({ behavior: "smooth", block: "start" });
        }
        return;
      }
      if (/^https?:\/\//i.test(href)) {
        void openExternal(href);
      }
      return;
    }

    // 3. Declarative decision option selection
    const optionEl = targetEl.closest("[data-option]");
    const decisionEl = optionEl?.closest("[data-decision]");
    if (optionEl && decisionEl) {
      const sel = doc.getSelection();
      if (sel && !sel.isCollapsed && sel.toString().trim().length >= SELECTION_MIN_LEN) {
        return;
      }
      const payload = extractDecisionPayload(optionEl, decisionEl);
      if (payload) {
        callbacksRef.current.onSelectDecision?.(payload);
        return;
      }
    }

    // 4. Image click -> native lightbox
    const img = targetEl.closest("img");
    if (img && !img.closest("a[href]")) {
      const src = img.currentSrc || img.getAttribute("src") || "";
      if (src) {
        event.preventDefault();
        const alt = img.getAttribute("alt")?.trim() || "";
        const localPath = img.getAttribute("data-cc-local-path")?.trim() || undefined;
        callbacksRef.current.onOpenImage({ src, alt, localPath, isSvg: false });
        return;
      }
    }

    // 5. Large SVG click (>= 120px) -> native lightbox
    const svg = targetEl.closest("svg");
    if (svg && !svg.closest("a[href], button, [data-cc-copy-btn], [data-option]")) {
      const rect = svg.getBoundingClientRect();
      if (Math.max(rect.width, rect.height) >= SVG_CLICK_MIN_SIZE) {
        event.preventDefault();
        openSvg(svg);
      }
    }
  };

  const dblclick = (event: MouseEvent) => {
    const targetEl = asElement(event.target);
    const svg = targetEl?.closest("svg");
    if (!svg || svg.closest("a[href], button, [data-cc-copy-btn]")) return;
    event.preventDefault();
    openSvg(svg);
  };

  const keydown = (event: KeyboardEvent) => {
    if (event.key === "Escape") {
      if (event.defaultPrevented || callbacksRef.current.isLightboxOpen()) return;
      const active = doc.activeElement as HTMLElement | null;
      if (
        active &&
        (active.tagName === "INPUT" ||
          active.tagName === "TEXTAREA" ||
          active.tagName === "SELECT" ||
          active.isContentEditable)
      ) {
        return;
      }
      callbacksRef.current.onEscape?.();
      return;
    }

    if (event.key === "Enter" || event.key === " ") {
      const targetEl = asElement(event.target);
      const optionEl = targetEl?.closest("[data-option]");
      const decisionEl = optionEl?.closest("[data-decision]");
      if (optionEl && decisionEl) {
        event.preventDefault();
        const payload = extractDecisionPayload(optionEl, decisionEl);
        if (payload) callbacksRef.current.onSelectDecision?.(payload);
      }
    }
  };

  const emitSelection = () => {
    const onSelection = callbacksRef.current.onSelection;
    if (!onSelection) return;
    const sel = doc.getSelection();
    if (!sel || sel.isCollapsed || sel.rangeCount === 0) {
      onSelection(null);
      return;
    }
    const quote = sel.toString().replace(/\s+/g, " ").trim();
    if (quote.length < SELECTION_MIN_LEN || quote.length > SELECTION_MAX_LEN) {
      onSelection(null);
      return;
    }
    const range = sel.getRangeAt(0);
    const domRect = range.getBoundingClientRect();
    const { sectionId, sectionTitle } = findNearestHeading(doc, range.startContainer);
    onSelection({
      quote,
      sectionId,
      sectionTitle,
      rect: {
        top: domRect.top,
        left: domRect.left,
        bottom: domRect.bottom,
        right: domRect.right,
        width: domRect.width,
        height: domRect.height,
      },
    });
  };

  const scheduleSelectionCheck = () => {
    if (!callbacksRef.current.onSelection) return;
    if (selectionTimer !== null) {
      window.clearTimeout(selectionTimer);
      timers.delete(selectionTimer);
    }
    selectionTimer = scheduleTimer(() => {
      selectionTimer = null;
      emitSelection();
    }, 0);
  };

  const handleToggle = () => {
    measure();
    scheduleTimer(measure, 30);
  };

  doc.addEventListener("click", click);
  doc.addEventListener("dblclick", dblclick);
  doc.addEventListener("keydown", keydown);
  doc.addEventListener("mouseup", scheduleSelectionCheck);
  doc.addEventListener("keyup", scheduleSelectionCheck);
  doc.addEventListener("load", measure, true);
  doc.addEventListener("toggle", handleToggle, true);

  const observer = typeof ResizeObserver === "undefined" ? null : new ResizeObserver(measure);
  observer?.observe(frame);
  const docRoot = doc.getElementById("ccgui-doc-root");
  if (docRoot) observer?.observe(docRoot);
  if (doc.body) observer?.observe(doc.body);
  void doc.fonts?.ready.then(measure).catch(() => {});
  measure();

  const detach = () => {
    for (const id of timers) window.clearTimeout(id);
    timers.clear();
    doc.removeEventListener("click", click);
    doc.removeEventListener("dblclick", dblclick);
    doc.removeEventListener("keydown", keydown);
    doc.removeEventListener("mouseup", scheduleSelectionCheck);
    doc.removeEventListener("keyup", scheduleSelectionCheck);
    doc.removeEventListener("load", measure, true);
    doc.removeEventListener("toggle", handleToggle, true);
    observer?.disconnect();
  };

  return { detach, measure };
}

export const HtmlFrame = forwardRef<HtmlFrameHandle, HtmlFrameProps>(function HtmlFrame(
  {
    srcDoc,
    title,
    initialHeight,
    onHeight,
    fill = false,
    widthMode = "measure",
    zoom = 1,
    selectedDecisions,
    onHeadingsChange,
    onSelectDecision,
    onSelection,
    onEscape,
    onOpenImage,
  },
  ref,
) {
  const { t } = useTranslation();
  const annotationTarget = useImageAnnotationTarget();
  const frameRef = useRef<HTMLIFrameElement>(null);
  const [height, setHeight] = useState(initialHeight ?? HTML_FRAME_MIN_HEIGHT);
  const [lightboxImage, setLightboxImage] = useState<HtmlFrameImagePayload | null>(null);
  const lightboxOpenRef = useRef(false);
  lightboxOpenRef.current = lightboxImage !== null;

  const detachRef = useRef<() => void>(() => {});
  const measureRef = useRef<() => void>(() => {});

  const reportHeight = useCallback(
    (next: number) => {
      setHeight(next);
      onHeight?.(next);
    },
    [onHeight],
  );

  const dynamicRef = useRef({ widthMode, zoom, selectedDecisions });
  dynamicRef.current = { widthMode, zoom, selectedDecisions };

  const callbacksRef = useRef<AttachCallbacks>({
    fill,
    onHeight: reportHeight,
    onHeadingsChange,
    onSelectDecision,
    onSelection,
    onEscape,
    onOpenImage: (payload) => {
      setLightboxImage(payload);
      onOpenImage?.(payload);
    },
    isLightboxOpen: () => lightboxOpenRef.current,
    copyLabel: t("htmlAnswer.copySource"),
    copiedLabel: t("htmlAnswer.codeCopied"),
    zoomImageLabel: t("htmlAnswer.zoomImage"),
    getDynamic: () => dynamicRef.current,
  });

  callbacksRef.current = {
    fill,
    onHeight: reportHeight,
    onHeadingsChange,
    onSelectDecision,
    onSelection,
    onEscape,
    onOpenImage: (payload) => {
      setLightboxImage(payload);
      onOpenImage?.(payload);
    },
    isLightboxOpen: () => lightboxOpenRef.current,
    copyLabel: t("htmlAnswer.copySource"),
    copiedLabel: t("htmlAnswer.codeCopied"),
    zoomImageLabel: t("htmlAnswer.zoomImage"),
    getDynamic: () => dynamicRef.current,
  };

  const handleLoad = useCallback(() => {
    detachRef.current();
    if (!frameRef.current) {
      detachRef.current = () => {};
      measureRef.current = () => {};
      return;
    }
    const attached = attachFrame(frameRef.current, callbacksRef);
    detachRef.current = attached.detach;
    measureRef.current = attached.measure;
  }, []);

  useEffect(() => () => detachRef.current(), []);

  // Close lightbox when switching document source.
  useEffect(() => {
    setLightboxImage(null);
  }, [srcDoc]);

  // Dynamically sync widthMode, zoom, and selected decisions without reloading iframe.
  useEffect(() => {
    const doc = frameRef.current?.contentDocument;
    if (!doc?.documentElement) return;
    applyDynamicProps(doc, widthMode, zoom, selectedDecisions);
    if (!fill) {
      measureRef.current();
      const raf = window.requestAnimationFrame(() => measureRef.current());
      return () => window.cancelAnimationFrame(raf);
    }
  }, [widthMode, zoom, selectedDecisions, fill]);

  useImperativeHandle(
    ref,
    () => ({
      scrollToHeading(id: string) {
        const doc = frameRef.current?.contentDocument;
        if (!doc || !id) return;
        const target = doc.getElementById(id);
        target?.scrollIntoView({ behavior: "smooth", block: "start" });
      },
      setAllDetails(open: boolean) {
        const doc = frameRef.current?.contentDocument;
        if (!doc) return;
        for (const el of doc.querySelectorAll("details")) {
          (el as HTMLDetailsElement).open = open;
        }
        measureRef.current();
      },
    }),
    [],
  );

  const lightboxName = lightboxImage?.alt || t("htmlAnswer.zoomImage");

  return (
    <>
      <iframe
        ref={frameRef}
        title={title}
        srcDoc={srcDoc}
        sandbox={HTML_ANSWER_SANDBOX}
        referrerPolicy="no-referrer"
        onLoad={handleLoad}
        className="block w-full border-0 bg-transparent"
        style={fill ? { height: "100%" } : { height }}
      />
      {lightboxImage &&
        typeof document !== "undefined" &&
        createPortal(
          <ImageLightbox
            src={lightboxImage.src}
            name={lightboxName}
            sourcePath={lightboxImage.localPath}
            onClose={() => setLightboxImage(null)}
            annotation={
              annotationTarget && lightboxImage.src && !lightboxImage.isSvg
                ? {
                    onSubmit: (boxes) =>
                      submitImageAnnotation(
                        annotationTarget,
                        {
                          src: lightboxImage.src,
                          name: lightboxName,
                          sourcePath: lightboxImage.localPath,
                          includeOriginal: true,
                        },
                        boxes,
                        t,
                      ),
                  }
                : undefined
            }
          />,
          document.body,
        )}
    </>
  );
});
