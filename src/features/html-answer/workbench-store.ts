import { create } from "zustand";

export type HtmlWidthMode = "measure" | "full";
export type HtmlAnnotationKind = "comment" | "question" | "change";
export type HtmlDecisionVerdict =
  | "approve_recommended"
  | "approve_with_notes"
  | "request_changes";

export interface HtmlAnswerEntry {
  id: string;
  sessionKey: string;
  workspacePath: string;
  source: string;
  title: string;
  summary: string;
  decisionCount: number;
  headingCount: number;
  updatedAt: number;
}

export interface HtmlAnnotation {
  id: string;
  sectionId?: string;
  sectionTitle?: string;
  quote: string;
  kind: HtmlAnnotationKind;
  note: string;
  createdAt: number;
}

export interface HtmlDecisionChoice {
  decisionId: string;
  decisionTitle?: string;
  optionId: string;
  optionLabel: string;
}

export const HTML_ZOOM_LEVELS = [0.9, 1, 1.1, 1.25] as const;

const DEFAULT_ZOOM = 1;
const DEFAULT_WIDTH_MODE: HtmlWidthMode = "measure";
const MAX_VIEWS_PER_SESSION = 50;
const MAX_ANNOTATIONS_PER_VIEW = 100;
const MAX_QUOTE_CHARS = 240;
const MAX_NOTE_CHARS = 2000;

const STORAGE_KEY_ZOOM = "ccgui.htmlAnswer.zoom";
const STORAGE_KEY_WIDTH_MODE = "ccgui.htmlAnswer.widthMode";

const sidePanelOpeners = new Set<() => void>();
let annotationCounter = 0;

/** Register a host callback invoked when a view requests opening in the side panel. */
export function registerSidePanelOpener(opener: () => void): () => void {
  sidePanelOpeners.add(opener);
  return () => {
    sidePanelOpeners.delete(opener);
  };
}

function truncateCodePoints(value: string, maxChars: number): string {
  if (value.length <= maxChars) return value;
  const chars = Array.from(value);
  if (chars.length <= maxChars) return value;
  return chars.slice(0, maxChars).join("");
}

function normalizeZoom(zoom: number): number {
  if (!Number.isFinite(zoom)) return DEFAULT_ZOOM;
  let best: number = HTML_ZOOM_LEVELS[0];
  let bestDiff = Math.abs(zoom - best);
  for (let i = 1; i < HTML_ZOOM_LEVELS.length; i += 1) {
    const candidate = HTML_ZOOM_LEVELS[i];
    const diff = Math.abs(zoom - candidate);
    if (diff < bestDiff) {
      best = candidate;
      bestDiff = diff;
    }
  }
  return best;
}

function readStoredZoom(): number {
  try {
    if (typeof localStorage === "undefined") return DEFAULT_ZOOM;
    const raw = localStorage.getItem(STORAGE_KEY_ZOOM);
    if (raw === null) return DEFAULT_ZOOM;
    const parsed = Number(raw);
    if (!Number.isFinite(parsed)) return DEFAULT_ZOOM;
    const exact = HTML_ZOOM_LEVELS.find((level) => Math.abs(level - parsed) < 1e-6);
    return exact ?? DEFAULT_ZOOM;
  } catch {
    return DEFAULT_ZOOM;
  }
}

function readStoredWidthMode(): HtmlWidthMode {
  try {
    if (typeof localStorage === "undefined") return DEFAULT_WIDTH_MODE;
    const raw = localStorage.getItem(STORAGE_KEY_WIDTH_MODE);
    return raw === "measure" || raw === "full" ? raw : DEFAULT_WIDTH_MODE;
  } catch {
    return DEFAULT_WIDTH_MODE;
  }
}

function writeStorageItem(key: string, value: string): void {
  try {
    if (typeof localStorage === "undefined") return;
    localStorage.setItem(key, value);
  } catch {
    // Storage unavailable/full is non-fatal.
  }
}

function removeStorageItem(key: string): void {
  try {
    if (typeof localStorage === "undefined") return;
    localStorage.removeItem(key);
  } catch {
    // Ignore storage removal errors in restricted environments.
  }
}

function isSameEntry(a: HtmlAnswerEntry, b: HtmlAnswerEntry): boolean {
  return (
    a.id === b.id &&
    a.sessionKey === b.sessionKey &&
    a.workspacePath === b.workspacePath &&
    a.source === b.source &&
    a.title === b.title &&
    a.summary === b.summary &&
    a.decisionCount === b.decisionCount &&
    a.headingCount === b.headingCount &&
    a.updatedAt === b.updatedAt
  );
}

export interface HtmlWorkbenchState {
  views: Record<string, HtmlAnswerEntry>;
  sessionOrder: Record<string, string[]>;
  activeViewId: string | null;
  annotationsByView: Record<string, HtmlAnnotation[]>;
  decisionsByView: Record<string, Record<string, HtmlDecisionChoice>>;
  zoom: number;
  widthMode: HtmlWidthMode;
  tocOpen: boolean;

  registerView: (entry: HtmlAnswerEntry) => void;
  openInSidePanel: (viewId: string) => void;
  selectView: (viewId: string | null) => void;
  closeSidePanel: () => void;
  addAnnotation: (
    viewId: string,
    item: Omit<HtmlAnnotation, "id" | "createdAt">,
  ) => HtmlAnnotation | null;
  removeAnnotation: (viewId: string, annotationId: string) => void;
  clearAnnotations: (viewId: string) => void;
  setDecisionChoice: (viewId: string, choice: HtmlDecisionChoice) => void;
  clearDecisions: (viewId: string) => void;
  setZoom: (zoom: number) => void;
  setWidthMode: (mode: HtmlWidthMode) => void;
  setTocOpen: (open: boolean) => void;
  resetForTests: () => void;
}

export const useHtmlWorkbenchStore = create<HtmlWorkbenchState>((set) => ({
  views: {},
  sessionOrder: {},
  activeViewId: null,
  annotationsByView: {},
  decisionsByView: {},
  zoom: readStoredZoom(),
  widthMode: readStoredWidthMode(),
  tocOpen: false,

  registerView: (entry) =>
    set((state) => {
      if (!entry.id) return state;

      const prev = state.views[entry.id];
      const existingOrder = state.sessionOrder[entry.sessionKey] ?? [];
      if (prev && isSameEntry(prev, entry) && existingOrder.includes(entry.id)) {
        return state;
      }

      const nextViews: Record<string, HtmlAnswerEntry> = {
        ...state.views,
        [entry.id]: entry,
      };
      const nextSessionOrder: Record<string, string[]> = { ...state.sessionOrder };
      let nextAnnotations = state.annotationsByView;
      let nextDecisions = state.decisionsByView;
      let nextActiveViewId = state.activeViewId;

      if (prev && prev.sessionKey !== entry.sessionKey) {
        const oldOrder = (nextSessionOrder[prev.sessionKey] ?? []).filter(
          (id) => id !== entry.id,
        );
        if (oldOrder.length > 0) {
          nextSessionOrder[prev.sessionKey] = oldOrder;
        } else {
          delete nextSessionOrder[prev.sessionKey];
        }
      }

      let order = existingOrder.includes(entry.id)
        ? existingOrder
        : [...existingOrder, entry.id];

      if (order.length > MAX_VIEWS_PER_SESSION) {
        const evicted = order.slice(0, order.length - MAX_VIEWS_PER_SESSION);
        order = order.slice(-MAX_VIEWS_PER_SESSION);
        for (const evictedId of evicted) {
          delete nextViews[evictedId];
          if (nextAnnotations[evictedId]) {
            if (nextAnnotations === state.annotationsByView) {
              nextAnnotations = { ...state.annotationsByView };
            }
            delete nextAnnotations[evictedId];
          }
          if (nextDecisions[evictedId]) {
            if (nextDecisions === state.decisionsByView) {
              nextDecisions = { ...state.decisionsByView };
            }
            delete nextDecisions[evictedId];
          }
          if (nextActiveViewId === evictedId) {
            nextActiveViewId = null;
          }
        }
      }

      nextSessionOrder[entry.sessionKey] = order;

      return {
        views: nextViews,
        sessionOrder: nextSessionOrder,
        annotationsByView: nextAnnotations,
        decisionsByView: nextDecisions,
        activeViewId: nextActiveViewId,
      };
    }),

  openInSidePanel: (viewId) => {
    set({ activeViewId: viewId });
    for (const opener of [...sidePanelOpeners]) {
      try {
        opener();
      } catch {
        // Host opener failure must not break store state updates.
      }
    }
  },

  selectView: (viewId) => set({ activeViewId: viewId }),

  closeSidePanel: () => set({ activeViewId: null }),

  addAnnotation: (viewId, item) => {
    if (!viewId) return null;
    const cleanedNote = truncateCodePoints(item.note.trim(), MAX_NOTE_CHARS);
    if (!cleanedNote) return null;

    const cleanedQuote = truncateCodePoints(
      item.quote.replace(/\s+/g, " ").trim(),
      MAX_QUOTE_CHARS,
    );
    const sectionId = item.sectionId?.trim() || undefined;
    const sectionTitle = item.sectionTitle?.replace(/\s+/g, " ").trim() || undefined;

    const createdAt = Date.now();
    annotationCounter += 1;
    const created: HtmlAnnotation = {
      id: `ann-${createdAt.toString(36)}-${annotationCounter}`,
      ...(sectionId ? { sectionId } : {}),
      ...(sectionTitle ? { sectionTitle } : {}),
      quote: cleanedQuote,
      kind: item.kind,
      note: cleanedNote,
      createdAt,
    };

    set((state) => {
      const current = state.annotationsByView[viewId] ?? [];
      const next = [...current, created];
      const capped =
        next.length > MAX_ANNOTATIONS_PER_VIEW
          ? next.slice(-MAX_ANNOTATIONS_PER_VIEW)
          : next;
      return {
        annotationsByView: {
          ...state.annotationsByView,
          [viewId]: capped,
        },
      };
    });

    return created;
  },

  removeAnnotation: (viewId, annotationId) =>
    set((state) => {
      const current = state.annotationsByView[viewId];
      if (!current) return state;
      const next = current.filter((item) => item.id !== annotationId);
      if (next.length === current.length) return state;
      const nextMap = { ...state.annotationsByView };
      if (next.length > 0) {
        nextMap[viewId] = next;
      } else {
        delete nextMap[viewId];
      }
      return { annotationsByView: nextMap };
    }),

  clearAnnotations: (viewId) =>
    set((state) => {
      if (!(viewId in state.annotationsByView)) return state;
      const nextMap = { ...state.annotationsByView };
      delete nextMap[viewId];
      return { annotationsByView: nextMap };
    }),

  setDecisionChoice: (viewId, choice) =>
    set((state) => {
      const decisionId = choice.decisionId.trim();
      const optionId = choice.optionId.trim();
      if (!viewId || !decisionId || !optionId) return state;

      const currentForView = state.decisionsByView[viewId] ?? {};
      const existing = currentForView[decisionId];

      // Clicking the already-selected option toggles it off.
      if (existing && existing.optionId === optionId) {
        const nextForView = { ...currentForView };
        delete nextForView[decisionId];
        const nextMap = { ...state.decisionsByView };
        if (Object.keys(nextForView).length > 0) {
          nextMap[viewId] = nextForView;
        } else {
          delete nextMap[viewId];
        }
        return { decisionsByView: nextMap };
      }

      const decisionTitle = choice.decisionTitle?.replace(/\s+/g, " ").trim() || undefined;
      const optionLabel = choice.optionLabel.replace(/\s+/g, " ").trim() || optionId;
      const normalized: HtmlDecisionChoice = {
        decisionId,
        ...(decisionTitle ? { decisionTitle } : {}),
        optionId,
        optionLabel,
      };

      return {
        decisionsByView: {
          ...state.decisionsByView,
          [viewId]: {
            ...currentForView,
            [decisionId]: normalized,
          },
        },
      };
    }),

  clearDecisions: (viewId) =>
    set((state) => {
      if (!(viewId in state.decisionsByView)) return state;
      const nextMap = { ...state.decisionsByView };
      delete nextMap[viewId];
      return { decisionsByView: nextMap };
    }),

  setZoom: (zoom) => {
    const normalized = normalizeZoom(zoom);
    writeStorageItem(STORAGE_KEY_ZOOM, String(normalized));
    set({ zoom: normalized });
  },

  setWidthMode: (mode) => {
    if (mode !== "measure" && mode !== "full") return;
    writeStorageItem(STORAGE_KEY_WIDTH_MODE, mode);
    set({ widthMode: mode });
  },

  setTocOpen: (open) => set({ tocOpen: Boolean(open) }),

  resetForTests: () => {
    sidePanelOpeners.clear();
    annotationCounter = 0;
    removeStorageItem(STORAGE_KEY_ZOOM);
    removeStorageItem(STORAGE_KEY_WIDTH_MODE);
    set({
      views: {},
      sessionOrder: {},
      activeViewId: null,
      annotationsByView: {},
      decisionsByView: {},
      zoom: DEFAULT_ZOOM,
      widthMode: DEFAULT_WIDTH_MODE,
      tocOpen: false,
    });
  },
}));
