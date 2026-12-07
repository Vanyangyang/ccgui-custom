import type { AssistantNoticesConfig, CompletionAudioEngine, CompletionAudioMode, CompletionAudioSettings } from "./types";

export const NOTICE_DRAFT_STORAGE_KEY = "ccgui-next.assistantNoticesDraft:v1";
export const AUDIO_DRAFT_STORAGE_KEY = "ccgui-next.completionAudioDraft:v1";

export type AudioDraftEdits = {
  top: Partial<Omit<CompletionAudioSettings, "engines">>;
  engines: Record<string, Partial<CompletionAudioEngine>>;
};

export const emptyAudioDraftEdits = (): AudioDraftEdits => ({ top: {}, engines: {} });

export function hasAudioDraftEdits(edits: AudioDraftEdits): boolean {
  return Object.keys(edits.top).length > 0
    || Object.values(edits.engines).some(entry => Object.keys(entry).length > 0);
}

function storage(): Storage | null {
  try {
    return typeof window !== "undefined" && window.localStorage ? window.localStorage : null;
  } catch {
    return null;
  }
}

const isRecord = (value: unknown): value is Record<string, unknown> =>
  typeof value === "object" && value !== null && !Array.isArray(value);

const isSafeString = (value: unknown, max: number): value is string =>
  typeof value === "string" && value.length <= max && !/[\u0000-\u001f\u007f]/u.test(value);

const sameDisplayTarget = (
  a: AssistantNoticesConfig["displayTarget"] | undefined,
  b: AssistantNoticesConfig["displayTarget"] | undefined,
): boolean => {
  if (!a || !b || a.mode !== b.mode) return false;
  return a.mode === "active" || (b.mode === "fixed" && a.id === b.id && a.label === b.label);
};

export function readNoticeDraftEdits(): Partial<AssistantNoticesConfig> {
  const store = storage();
  if (!store) return {};
  try {
    const raw = store.getItem(NOTICE_DRAFT_STORAGE_KEY);
    if (!raw || raw.length > 8192) return {};
    const parsed: unknown = JSON.parse(raw);
    if (!isRecord(parsed) || parsed.version !== 1 || !isRecord(parsed.edits)) return {};
    const src = parsed.edits;
    const out: Partial<AssistantNoticesConfig> = {};
    for (const key of ["enabled", "observerEnabled", "paused", "focusMode", "voiceEnabled", "adversarialEnabled"] as const) {
      if (typeof src[key] === "boolean") out[key] = src[key];
    }
    for (const key of ["bodyTextPercent", "titleTextPercent", "interfaceTextPercent"] as const) {
      const value = src[key];
      if (typeof value === "number" && Number.isInteger(value) && value >= 80 && value <= 300) out[key] = value;
    }
    for (const key of ["observerEngine", "observerModel", "observerEffort", "adversarialEngine", "adversarialModel", "adversarialEffort"] as const) {
      if (isSafeString(src[key], 256)) out[key] = src[key];
    }
    if (isRecord(src.displayTarget)) {
      if (src.displayTarget.mode === "active" && Object.keys(src.displayTarget).length === 1) {
        out.displayTarget = { mode: "active" };
      } else if (
        src.displayTarget.mode === "fixed"
        && Object.keys(src.displayTarget).length === 3
        && isSafeString(src.displayTarget.id, 512)
        && src.displayTarget.id.trim().length > 0
        && isSafeString(src.displayTarget.label, 200)
      ) {
        out.displayTarget = { mode: "fixed", id: src.displayTarget.id, label: src.displayTarget.label };
      }
    }
    return out;
  } catch {
    return {};
  }
}

export function writeNoticeDraftEdits(edits: Partial<AssistantNoticesConfig>): void {
  const store = storage();
  if (!store) return;
  try {
    if (Object.keys(edits).length === 0) {
      store.removeItem(NOTICE_DRAFT_STORAGE_KEY);
      return;
    }
    store.setItem(NOTICE_DRAFT_STORAGE_KEY, JSON.stringify({ version: 1, edits }));
  } catch {
    /* Quota or privacy mode: fall back to in-memory draft without breaking settings. */
  }
}

export function pruneNoticeDraftEdits(
  base: AssistantNoticesConfig,
  edits: Partial<AssistantNoticesConfig>,
): Partial<AssistantNoticesConfig> {
  const remaining: Partial<AssistantNoticesConfig> = {};
  for (const [key, value] of Object.entries(edits) as Array<[keyof AssistantNoticesConfig, unknown]>) {
    if (value === undefined) continue;
    if (key === "displayTarget") {
      if (!sameDisplayTarget(value as AssistantNoticesConfig["displayTarget"], base.displayTarget)) {
        remaining.displayTarget = value as AssistantNoticesConfig["displayTarget"];
      }
    } else if (base[key] !== value) {
      (remaining as Record<string, unknown>)[key] = value;
    }
  }
  return remaining;
}

const VALID_AUDIO_MODES: readonly CompletionAudioMode[] = ["chimeAndVoice", "chimeOnly", "voiceOnly"];

export function readAudioDraftEdits(): AudioDraftEdits {
  const store = storage();
  if (!store) return emptyAudioDraftEdits();
  try {
    const raw = store.getItem(AUDIO_DRAFT_STORAGE_KEY);
    if (!raw || raw.length > 16384) return emptyAudioDraftEdits();
    const parsed: unknown = JSON.parse(raw);
    if (!isRecord(parsed) || parsed.version !== 1 || !isRecord(parsed.edits)) return emptyAudioDraftEdits();
    const out = emptyAudioDraftEdits();
    if (isRecord(parsed.edits.top)) {
      const top = parsed.edits.top;
      if (typeof top.mode === "string" && (VALID_AUDIO_MODES as readonly string[]).includes(top.mode)) {
        out.top.mode = top.mode as CompletionAudioMode;
      }
      if (typeof top.chimeVolume === "number" && Number.isInteger(top.chimeVolume) && top.chimeVolume >= 0 && top.chimeVolume <= 100) {
        out.top.chimeVolume = top.chimeVolume;
      }
      if (typeof top.voiceVolume === "number" && Number.isInteger(top.voiceVolume) && top.voiceVolume >= 0 && top.voiceVolume <= 100) {
        out.top.voiceVolume = top.voiceVolume;
      }
      if (typeof top.quietHours === "boolean") out.top.quietHours = top.quietHours;
      if (typeof top.quietStart === "number" && Number.isInteger(top.quietStart) && top.quietStart >= 0 && top.quietStart <= 23) {
        out.top.quietStart = top.quietStart;
      }
      if (typeof top.quietEnd === "number" && Number.isInteger(top.quietEnd) && top.quietEnd >= 0 && top.quietEnd <= 23) {
        out.top.quietEnd = top.quietEnd;
      }
    }
    if (isRecord(parsed.edits.engines)) {
      for (const [engine, entry] of Object.entries(parsed.edits.engines)) {
        if (!isSafeString(engine, 32) || !isRecord(entry)) continue;
        const patch: Partial<CompletionAudioEngine> = {};
        if (typeof entry.chime === "number" && Number.isInteger(entry.chime) && entry.chime >= 0 && entry.chime <= 64) {
          patch.chime = entry.chime;
        }
        if (isSafeString(entry.voice, 256)) patch.voice = entry.voice;
        if (typeof entry.pitch === "number" && Number.isInteger(entry.pitch) && entry.pitch >= 50 && entry.pitch <= 150) {
          patch.pitch = entry.pitch;
        }
        if (Object.keys(patch).length > 0) out.engines[engine] = patch;
      }
    }
    return out;
  } catch {
    return emptyAudioDraftEdits();
  }
}

export function writeAudioDraftEdits(edits: AudioDraftEdits): void {
  const store = storage();
  if (!store) return;
  try {
    if (!hasAudioDraftEdits(edits)) {
      store.removeItem(AUDIO_DRAFT_STORAGE_KEY);
      return;
    }
    store.setItem(AUDIO_DRAFT_STORAGE_KEY, JSON.stringify({ version: 1, edits }));
  } catch {
    /* Quota or privacy mode: fall back to in-memory draft without breaking settings. */
  }
}

export function pruneAudioDraftEdits(
  base: CompletionAudioSettings,
  edits: AudioDraftEdits,
): AudioDraftEdits {
  const remaining = emptyAudioDraftEdits();
  for (const [key, value] of Object.entries(edits.top) as Array<[keyof AudioDraftEdits["top"], unknown]>) {
    if (value !== undefined && base[key] !== value) {
      (remaining.top as Record<string, unknown>)[key] = value;
    }
  }
  for (const [engine, patch] of Object.entries(edits.engines)) {
    const current = base.engines[engine];
    if (!current) continue;
    const diff: Partial<CompletionAudioEngine> = {};
    if (patch.chime !== undefined && patch.chime !== current.chime) diff.chime = patch.chime;
    if (patch.voice !== undefined && patch.voice !== current.voice) diff.voice = patch.voice;
    if (patch.pitch !== undefined && patch.pitch !== current.pitch) diff.pitch = patch.pitch;
    if (Object.keys(diff).length > 0) remaining.engines[engine] = diff;
  }
  return remaining;
}
