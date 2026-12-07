import type { HandoffCompressionSelection } from "@/lib/ipc";
import { supportsIndependentModelEffort } from "@/components/application/ai-chat/model-effort";
import { PSEUDO_LOCAL } from "@/features/settings/providers";

/** Handoff compression is independent of the destination chat's model. */
export const HANDOFF_PREFERENCES_KEY = "ccgui.handoff.compression:v2";
export const LEGACY_HANDOFF_PREFERENCES_KEY = "ccgui.handoff.compression:v1";
export const DEFAULT_HANDOFF_COMPRESSION_MODEL = "grok-4.7-low-fast";
export const COMPRESSION_ENGINES = new Set<string>(["claude", "codex", "pi", "cursor", "agy"]);

export function hasHandoffEffort(engine: string, model: string): boolean {
  return engine !== "cursor" && supportsIndependentModelEffort(engine, model);
}

export function hasHandoffChannels(engine: string): boolean {
  return engine !== "cursor" && engine !== "agy";
}

export interface HandoffCompressionPreferences {
  enabled: boolean;
  model: string;
  selection: HandoffCompressionSelection;
}

export function isHandoffCompressionModel(model: string): boolean {
  return model.length > 0 && model.length <= 512 && model.trim() === model
    && !model.startsWith("-") && !/[\u0000-\u0020\u007f]/.test(model);
}

export function isHandoffCompressionSelection(value: unknown): value is HandoffCompressionSelection {
  if (!value || typeof value !== "object") return false;
  const selection = value as HandoffCompressionSelection;
  return COMPRESSION_ENGINES.has(selection.engine)
    && typeof selection.model === "string" && isHandoffCompressionModel(selection.model)
    && (selection.providerId === undefined || (typeof selection.providerId === "string"
      && selection.providerId.length > 0 && selection.providerId.trim() === selection.providerId
      && selection.providerId.length <= 512 && !/[\u0000-\u001f\u007f]/.test(selection.providerId)))
    && (selection.effort === undefined || ["low", "medium", "high", "xhigh", "max", "ultra"].includes(selection.effort))
    && (selection.engine !== "agy" ||
      (selection.providerId === undefined || selection.providerId === PSEUDO_LOCAL)
      && (selection.effort === undefined || (hasHandoffEffort(selection.engine, selection.model) && ["low", "medium", "high"].includes(selection.effort))));
}

export function legacyHandoffSelection(model: string): HandoffCompressionSelection {
  return { engine: "cursor", model };
}

type PendingHandoffTabGuard = (workspacePath: string, engine?: string) => boolean;
let pendingHandoffTabGuard: PendingHandoffTabGuard = () => false;

/** Registered by `session-cleanup.ts` so leaf store slices can detect a pending
 * handoff draft tab without creating a circular import. */
export function registerPendingHandoffTabGuard(guard: PendingHandoffTabGuard): void {
  pendingHandoffTabGuard = guard;
}

export function isPendingHandoffTab(workspacePath: string, engine?: string): boolean {
  return pendingHandoffTabGuard(workspacePath, engine);
}

type HandoffResendInterceptor = (tab: { engine: string; sessionId: string | null; workspacePath: string }, text: string) => {
  hostUserRow?: (row: { runId: string; seq: number; ts: string | null; text: string; images?: string[] }) => Promise<void>;
  onRunStarted?: (result: { runId: string; sessionId: string | null }) => void;
  onFinally?: () => void;
} | null;
let handoffResendInterceptor: HandoffResendInterceptor = () => null;

export function registerHandoffResendInterceptor(interceptor: HandoffResendInterceptor): void {
  handoffResendInterceptor = interceptor;
}

export function getHandoffResendHooks(
  tab: { engine: string; sessionId: string | null; workspacePath: string },
  text: string,
) {
  return handoffResendInterceptor(tab, text);
}

/** Whether the user has explicitly saved a compression preference before. */
export function hasExplicitHandoffPreferences(): boolean {
  try {
    const raw = localStorage.getItem(HANDOFF_PREFERENCES_KEY)
      ?? localStorage.getItem(LEGACY_HANDOFF_PREFERENCES_KEY);
    if (!raw) return false;
    const stored: unknown = JSON.parse(raw);
    if (!stored || typeof stored !== "object") return false;
    const value = stored as Partial<HandoffCompressionPreferences>;
    if (value.selection !== undefined) return isHandoffCompressionSelection(value.selection);
    return typeof value.model === "string" && isHandoffCompressionModel(value.model);
  } catch {
    return false;
  }
}

const RECOMMENDED_ENGINE_ORDER: readonly HandoffCompressionSelection["engine"][] = [
  "cursor",
  "claude",
  "codex",
  "agy",
  "pi",
];

function pickRecommendedModel(
  engine: HandoffCompressionSelection["engine"],
  models: readonly { id: string }[] | undefined,
): string | null {
  const list = (models ?? []).filter((m) => isHandoffCompressionModel(m.id));
  if (list.length === 0) {
    if (engine === "cursor") return DEFAULT_HANDOFF_COMPRESSION_MODEL;
    if (engine === "claude") return "sonnet";
    return null;
  }
  if (engine === "cursor") {
    return (
      list.find((m) => m.id === DEFAULT_HANDOFF_COMPRESSION_MODEL)?.id ??
      list.find((m) => /fast|low/i.test(m.id))?.id ??
      list[0].id
    );
  }
  if (engine === "claude") {
    return (
      list.find((m) => /sonnet/i.test(m.id))?.id ??
      list.find((m) => /haiku/i.test(m.id))?.id ??
      list[0].id
    );
  }
  if (engine === "codex") {
    return list.find((m) => /mini|spark|low/i.test(m.id))?.id ?? list[0].id;
  }
  if (engine === "agy") {
    return list.find((m) => /flash|medium|neon/i.test(m.id))?.id ?? list[0].id;
  }
  return list[0].id;
}

/**
 * Recommend an available compression route when the default Cursor engine is
 * not installed. Never mutates global preferences or enables compression.
 */
export function recommendHandoffCompressionSelection(
  engines: readonly { id: string; enabled: boolean; available: boolean }[],
  modelsByEngine?: Record<string, readonly { id: string }[]>,
): HandoffCompressionSelection | null {
  const available = new Set(
    engines
      .filter((e) => e.enabled && e.available && COMPRESSION_ENGINES.has(e.id))
      .map((e) => e.id as HandoffCompressionSelection["engine"]),
  );
  for (const engine of RECOMMENDED_ENGINE_ORDER) {
    if (!available.has(engine)) continue;
    const model = pickRecommendedModel(engine, modelsByEngine?.[engine]);
    if (!model) continue;
    const candidate: HandoffCompressionSelection = {
      engine,
      model,
      providerId: PSEUDO_LOCAL,
      ...(hasHandoffEffort(engine, model) ? { effort: "medium" } : {}),
    };
    if (isHandoffCompressionSelection(candidate)) return candidate;
  }
  return null;
}

export function readHandoffCompressionPreferences(): HandoffCompressionPreferences {
  const defaults = { enabled: false, model: DEFAULT_HANDOFF_COMPRESSION_MODEL,
    selection: legacyHandoffSelection(DEFAULT_HANDOFF_COMPRESSION_MODEL) };
  try {
    // Keep the old Cursor-only slot intact: a rollback must not reinterpret a
    // Claude/Pi model as a Cursor model with compression already enabled.
    const stored: unknown = JSON.parse(localStorage.getItem(HANDOFF_PREFERENCES_KEY)
      ?? localStorage.getItem(LEGACY_HANDOFF_PREFERENCES_KEY) ?? "null");
    if (!stored || typeof stored !== "object") return defaults;
    const value = stored as Partial<HandoffCompressionPreferences>;
    if (value.selection !== undefined) {
      if (!isHandoffCompressionSelection(value.selection)) return defaults;
      return { enabled: value.enabled === true, model: value.selection.model, selection: value.selection };
    }
    if (typeof value.model !== "string" || !isHandoffCompressionModel(value.model)) return defaults;
    return {
      enabled: value.enabled === true,
      model: value.model,
      selection: legacyHandoffSelection(value.model),
    };
  } catch {
    return defaults;
  }
}

export function saveHandoffCompressionPreferences(patch: Partial<HandoffCompressionPreferences>): boolean {
  const next = { ...readHandoffCompressionPreferences(), ...patch };
  if (patch.selection) next.model = patch.selection.model;
  else if (patch.model) next.selection = { ...next.selection, model: patch.model };
  try {
    localStorage.setItem(HANDOFF_PREFERENCES_KEY, JSON.stringify(next));
    return true;
  } catch {
    // Storage may be unavailable in a restricted WebView. The current handoff
    // still uses its explicit choice; future handoffs safely default to local.
    return false;
  }
}
