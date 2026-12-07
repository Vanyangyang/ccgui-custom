export interface AssistantNoticeSource {
  engine: string;
  sessionId: string;
  workspacePath: string;
  label: string;
}

export interface AssistantNoticeObserver {
  engine: string;
  model: string;
  effort: string;
  persona?: string;
}

export interface AssistantNoticeEntry {
  observer: AssistantNoticeObserver;
  tease: string;
  body: string;
}

export interface AssistantNoticeDegraded {
  stage: "primary" | "adversarial";
  engine: string;
  model: string;
  effort: string;
  reason: string;
}

export interface AssistantNotice {
  id: string;
  kind: "completion" | "aside";
  source: AssistantNoticeSource;
  observer?: AssistantNoticeObserver;
  entries?: AssistantNoticeEntry[];
  debatePrimarySlot?: 0 | 1;
  degraded?: AssistantNoticeDegraded | null;
  turnId: string;
  createdAtMs: number;
  startedAtMs: number;
  tease: string;
  body: string;
  pinned: boolean;
  expiresAtMs: number | null;
  read: boolean;
}

export interface AssistantNoticesConfig {
  enabled: boolean;
  observerEnabled: boolean;
  paused: boolean;
  focusMode: boolean;
  voiceEnabled: boolean;
  displayTarget: { mode: "active" } | { mode: "fixed"; id: string; label: string };
  bodyTextPercent: number;
  titleTextPercent: number;
  interfaceTextPercent: number;
  observerEngine: string;
  observerModel: string;
  observerEffort: string;
  adversarialEnabled: boolean;
  adversarialEngine: string;
  adversarialModel: string;
  adversarialEffort: string;
}

export interface AssistantNoticeDisplay { id: string; label: string; width: number; height: number; primary: boolean }

export interface AssistantNoticesStatus extends AssistantNoticesConfig {
  available: boolean;
  observerAvailable: boolean;
  adversarialAvailable: boolean;
  reason: string;
  model: string;
  effort: string;
  provider: string;
  voiceAvailable: boolean;
  sourceEngines: string[];
  revision: number;
}

export type CompletionAudioMode = "chimeAndVoice" | "chimeOnly" | "voiceOnly";

export interface CompletionAudioEngine {
  chime: number;
  /** Installed voice display name; empty follows the engine default for the UI language. */
  voice: string;
  pitch: number;
}

export interface CompletionAudioSettings {
  mode: CompletionAudioMode;
  chimeVolume: number;
  voiceVolume: number;
  quietHours: boolean;
  quietStart: number;
  quietEnd: number;
  engines: Record<string, CompletionAudioEngine>;
}

export interface CompletionAudioView {
  settings: CompletionAudioSettings;
  revision: number;
  defaults: CompletionAudioSettings;
  autoVoices: Record<string, { zh: string; en: string }>;
  chimeCount: number;
}

export interface CompletionAudioVoice { name: string; language: string; gender: "male" | "female" | "unknown" }
export interface AssistantNoticeDebate {
  notice: AssistantNotice;
  live: boolean;
  status: AssistantNoticesStatus;
}
