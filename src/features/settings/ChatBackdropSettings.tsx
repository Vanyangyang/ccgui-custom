import { useCallback, useEffect, useRef, useState } from "react";
import { useTranslation } from "react-i18next";
import type { Key } from "react";
import Ban from "lucide-react/dist/esm/icons/ban";
import Check from "lucide-react/dist/esm/icons/check";
import ImageIcon from "lucide-react/dist/esm/icons/image";
import Layers from "lucide-react/dist/esm/icons/layers";
import RotateCcw from "lucide-react/dist/esm/icons/rotate-ccw";
import ShieldCheck from "lucide-react/dist/esm/icons/shield-check";
import Sparkles from "lucide-react/dist/esm/icons/sparkles";
import Star from "lucide-react/dist/esm/icons/star";
import SunMedium from "lucide-react/dist/esm/icons/sun-medium";
import Terminal from "lucide-react/dist/esm/icons/terminal";
import Upload from "lucide-react/dist/esm/icons/upload";
import Waves from "lucide-react/dist/esm/icons/waves";

import { Button } from "@/components/base/buttons/button";
import { Select, SelectItem } from "@/components/base/select/select";
import { Switch } from "@/components/base/switch/switch";
import {
  SettingsCard,
  SettingsRow,
  SettingsSectionLabel,
} from "@/components/application/settings/settings-rows";
import { ConversationBackdrop } from "@/features/chat/components/ConversationBackdrop";
import type { AppSettings, ChatBackdropSettings } from "@/lib/ipc";
import { isWeb, pickFile } from "@/lib/platform";
import { cx } from "@/utils/cx";
import {
  applyBackdropPreferences,
  applyBackdropRecipe,
  backdropErrorMessage,
  CHAT_BACKDROP_PALETTES,
  CHAT_BACKDROP_RECIPES,
  DEFAULT_CHAT_BACKDROP,
  effectiveBackdropPreset,
  ensureBackdropImageLoaded,
  hasPendingBackdropPersist,
  isProceduralBackdropPreset,
  matchesBackdropRecipe,
  normalizeBackdropColorMode,
  normalizeBackdropHexColor,
  normalizeBackdropPaletteId,
  normalizeChatBackdrop,
  type ChatBackdropColorMode,
  type ChatBackdropPreset,
} from "./backdrop";

const IMAGE_FILE_EXTENSIONS = ["png", "jpg", "jpeg", "webp", "gif", "bmp", "avif"];

const EXPRESSIVE_SWATCHES = [
  "#06b6d4",
  "#ec4899",
  "#8b5cf6",
  "#f97316",
  "#10b981",
  "#eab308",
  "#2563eb",
  "#f43f5e",
];

const PRESET_CARDS: ReadonlyArray<{
  id: ChatBackdropPreset;
  labelKey: string;
  icon: typeof Sparkles;
  desktopOnly?: boolean;
}> = [
  { id: "aurora-silk", labelKey: "settings.chatBackdropPresetAuroraSilk", icon: Sparkles },
  { id: "bayer-wave", labelKey: "settings.chatBackdropPresetBayerWave", icon: Waves },
  { id: "synth-horizon", labelKey: "settings.chatBackdropPresetSynthHorizon", icon: Layers },
  { id: "komorebi", labelKey: "settings.chatBackdropPresetKomorebi", icon: SunMedium },
  { id: "matrix-rain", labelKey: "settings.chatBackdropPresetMatrixRain", icon: Terminal },
  { id: "starfield-nebula", labelKey: "settings.chatBackdropPresetStarfieldNebula", icon: Star },
  {
    id: "custom-image",
    labelKey: "settings.chatBackdropPresetCustomImage",
    icon: ImageIcon,
    desktopOnly: true,
  },
  { id: "none", labelKey: "settings.chatBackdropPresetNone", icon: Ban },
];

const SELECT_TRIGGER = "h-8 w-auto gap-1 rounded-lg px-2 py-1.5";
const SAVE_DEBOUNCE_MS = 200;

function fileNameOf(path: string): string {
  return path.split(/[\\/]/).filter(Boolean).pop() ?? path;
}

/** Distinct miniature artwork thumbnail so each preset is recognizable at a glance. */
function PresetThumbnail({ preset }: { preset: ChatBackdropPreset }) {
  if (preset === "aurora-silk") {
    return (
      <svg viewBox="0 0 120 44" className="h-10 w-full rounded-md" aria-hidden>
        <defs>
          <linearGradient id="thumb-aurora-bg" x1="0" y1="0" x2="1" y2="1">
            <stop offset="0%" stopColor="#10b981" stopOpacity="0.45" />
            <stop offset="50%" stopColor="#38bdf8" stopOpacity="0.32" />
            <stop offset="100%" stopColor="#8b5cf6" stopOpacity="0.52" />
          </linearGradient>
        </defs>
        <rect width="120" height="44" fill="url(#thumb-aurora-bg)" />
        <path
          d="M0 30 Q30 12 60 26 T120 18"
          fill="none"
          stroke="#38bdf8"
          strokeWidth="2"
          strokeOpacity="0.85"
        />
        <path
          d="M0 36 Q35 20 70 30 T120 24"
          fill="none"
          stroke="#a78bfa"
          strokeWidth="1.4"
          strokeOpacity="0.75"
        />
        <path
          d="M0 24 Q28 8 62 20 T120 12"
          fill="none"
          stroke="#34d399"
          strokeWidth="1.2"
          strokeOpacity="0.75"
        />
      </svg>
    );
  }
  if (preset === "bayer-wave") {
    const dots: Array<{ x: number; y: number; fill: string; r: number }> = [];
    for (let cx = 6; cx < 118; cx += 9) {
      const waveY = 22 + Math.sin(cx * 0.085) * 11;
      for (let cy = 6; cy < 40; cy += 7) {
        const dist = Math.abs(cy - waveY);
        if (dist > 14) continue;
        const fill = dist < 4 ? "#facc15" : dist < 9 ? "#f43f5e" : "#f97316";
        dots.push({ x: cx, y: cy, fill, r: dist < 4 ? 3.2 : 2.3 });
      }
    }
    return (
      <svg viewBox="0 0 120 44" className="h-10 w-full rounded-md bg-[#f97316]/10" aria-hidden>
        {dots.map((d, i) => (
          <rect
            key={i}
            x={d.x - d.r * 0.5}
            y={d.y - d.r * 0.5}
            width={d.r}
            height={d.r}
            fill={d.fill}
            fillOpacity={d.r > 3 ? 0.95 : 0.65}
          />
        ))}
      </svg>
    );
  }
  if (preset === "synth-horizon") {
    return (
      <svg viewBox="0 0 120 44" className="h-10 w-full rounded-md bg-[#7c3aed]/15" aria-hidden>
        <defs>
          <linearGradient id="thumb-synth-sun" x1="0" y1="0" x2="0" y2="1">
            <stop offset="0%" stopColor="#fde047" stopOpacity="0.9" />
            <stop offset="60%" stopColor="#ec4899" stopOpacity="0.85" />
            <stop offset="100%" stopColor="#7c3aed" stopOpacity="0.4" />
          </linearGradient>
        </defs>
        <path d="M46 21 A14 14 0 0 1 74 21 Z" fill="url(#thumb-synth-sun)" />
        <line x1="0" y1="21" x2="120" y2="21" stroke="#ec4899" strokeWidth="1.6" />
        <line x1="0" y1="26" x2="120" y2="26" stroke="#06b6d4" strokeWidth="0.9" strokeOpacity="0.65" />
        <line x1="0" y1="33" x2="120" y2="33" stroke="#06b6d4" strokeWidth="1.1" strokeOpacity="0.8" />
        <line x1="0" y1="41" x2="120" y2="41" stroke="#22d3ee" strokeWidth="1.3" strokeOpacity="0.95" />
        {[-3, -2, -1, 0, 1, 2, 3].map((k) => (
          <line
            key={k}
            x1={60 + k * 7}
            y1="21"
            x2={60 + k * 24}
            y2="44"
            stroke="#06b6d4"
            strokeWidth="0.9"
            strokeOpacity="0.7"
          />
        ))}
      </svg>
    );
  }
  if (preset === "komorebi") {
    return (
      <svg viewBox="0 0 120 44" className="h-10 w-full rounded-md bg-[#f59e0b]/12" aria-hidden>
        <polygon points="10,0 32,0 52,44 24,44" fill="#f59e0b" fillOpacity="0.34" />
        <polygon points="48,0 66,0 90,44 68,44" fill="#fb923c" fillOpacity="0.28" />
        <polygon points="84,0 100,0 120,44 102,44" fill="#10b981" fillOpacity="0.24" />
        <circle cx="28" cy="24" r="7" fill="#fbbf24" fillOpacity="0.45" />
        <circle cx="88" cy="18" r="6" fill="none" stroke="#f59e0b" strokeWidth="1.3" strokeOpacity="0.65" />
        <circle cx="64" cy="31" r="4.5" fill="#34d399" fillOpacity="0.4" />
      </svg>
    );
  }
  if (preset === "matrix-rain") {
    const cols = [12, 26, 42, 58, 76, 92, 108];
    const heads = [32, 18, 38, 24, 34, 15, 28];
    return (
      <svg viewBox="0 0 120 44" className="h-10 w-full rounded-md bg-[#10b981]/12" aria-hidden>
        {cols.map((x, idx) => (
          <g key={x}>
            <line
              x1={x}
              y1={Math.max(2, heads[idx] - 20)}
              x2={x}
              y2={heads[idx] - 3}
              stroke="#10b981"
              strokeWidth="2.4"
              strokeDasharray="2.5 2.5"
              strokeOpacity="0.75"
            />
            <rect x={x - 2} y={heads[idx] - 2} width="4" height="4" rx="0.8" fill="#22d3ee" />
          </g>
        ))}
      </svg>
    );
  }
  if (preset === "starfield-nebula") {
    return (
      <svg viewBox="0 0 120 44" className="h-10 w-full rounded-md bg-[#2563eb]/15" aria-hidden>
        <ellipse cx="32" cy="28" rx="30" ry="14" fill="#6366f1" fillOpacity="0.28" />
        <ellipse cx="88" cy="18" rx="28" ry="12" fill="#22d3ee" fillOpacity="0.24" />
        <circle cx="18" cy="12" r="1.4" fill="#93c5fd" />
        <circle cx="44" cy="32" r="1.2" fill="#c4b5fd" />
        <circle cx="72" cy="10" r="1.3" fill="#67e8f9" />
        <circle cx="96" cy="28" r="1.6" fill="#93c5fd" />
        <g stroke="#22d3ee" strokeWidth="1">
          <line x1="25" y1="22" x2="33" y2="22" />
          <line x1="29" y1="18" x2="29" y2="26" />
        </g>
        <line x1="82" y1="10" x2="104" y2="22" stroke="#67e8f9" strokeWidth="1.4" strokeLinecap="round" />
      </svg>
    );
  }
  if (preset === "custom-image") {
    return (
      <svg viewBox="0 0 120 44" className="h-10 w-full rounded-md bg-background-secondary-default" aria-hidden>
        <circle cx="34" cy="15" r="5" fill="currentColor" className="text-accent-500/70" />
        <path
          d="M8 38 L42 18 L66 32 L86 20 L112 38 Z"
          fill="currentColor"
          className="text-text-tertiary/35"
        />
      </svg>
    );
  }
  return (
    <div
      className="flex h-10 w-full items-center justify-center rounded-md border border-dashed border-separator-border bg-background-secondary-default/40"
      aria-hidden
    >
      <span className="text-[10px] tracking-wider text-text-tertiary uppercase">Clean</span>
    </div>
  );
}

function SliderRow({
  label,
  description,
  value,
  min,
  max,
  step = 1,
  valueLabel,
  onChange,
}: {
  label: string;
  description?: string;
  value: number;
  min: number;
  max: number;
  step?: number;
  valueLabel: string;
  onChange: (value: number) => void;
}) {
  return (
    <SettingsRow label={label} description={description}>
      <div className="flex shrink-0 items-center gap-2.5">
        <input
          type="range"
          aria-label={label}
          min={min}
          max={max}
          step={step}
          value={value}
          onChange={(e) => onChange(Number(e.target.value))}
          className="h-1.5 w-32 cursor-pointer accent-accent-500 sm:w-36"
        />
        <span className="w-11 text-right text-caption-1-medium tabular-nums text-text-secondary">
          {valueLabel}
        </span>
      </div>
    </SettingsRow>
  );
}

/** Conversation backdrop preset gallery, tri-tone palette picker, live preview, and DIY controls. */
export function ChatBackdropSection({
  settings,
  onSaveBackdrop,
  onError,
}: {
  settings: AppSettings;
  onSaveBackdrop: (backdrop: ChatBackdropSettings) => void;
  onError: (msg: string | null) => void;
}) {
  const { t } = useTranslation();
  const [draft, setDraft] = useState<ChatBackdropSettings>(() =>
    normalizeChatBackdrop(settings.chatBackdrop),
  );
  const [imageBusy, setImageBusy] = useState(false);

  const timerRef = useRef<number | null>(null);
  const pendingRef = useRef<ChatBackdropSettings | null>(null);
  const onSaveRef = useRef(onSaveBackdrop);
  onSaveRef.current = onSaveBackdrop;

  useEffect(() => {
    if (pendingRef.current || hasPendingBackdropPersist()) return;
    const incoming = normalizeChatBackdrop(settings.chatBackdrop);
    setDraft(incoming);
    applyBackdropPreferences(incoming);
  }, [settings.chatBackdrop]);

  useEffect(() => {
    return () => {
      if (timerRef.current !== null) {
        window.clearTimeout(timerRef.current);
        timerRef.current = null;
      }
      if (pendingRef.current) {
        const latest = pendingRef.current;
        pendingRef.current = null;
        onSaveRef.current(latest);
      }
    };
  }, []);

  const commitBackdrop = useCallback((next: ChatBackdropSettings, immediate = false) => {
    const normalized = normalizeChatBackdrop(next);
    setDraft(normalized);
    applyBackdropPreferences(normalized);

    if (timerRef.current !== null) {
      window.clearTimeout(timerRef.current);
      timerRef.current = null;
    }

    if (immediate) {
      pendingRef.current = null;
      onSaveRef.current(normalized);
      return;
    }

    pendingRef.current = normalized;
    timerRef.current = window.setTimeout(() => {
      timerRef.current = null;
      const toSave = pendingRef.current;
      pendingRef.current = null;
      if (toSave) onSaveRef.current(toSave);
    }, SAVE_DEBOUNCE_MS);
  }, []);

  const handlePickImage = async () => {
    const picked = await pickFile(t("settings.chatBackdropPickTitle"), [
      { name: t("settings.chatBackdropImageFilter"), extensions: IMAGE_FILE_EXTENSIONS },
    ]);
    if (!picked) return;
    setImageBusy(true);
    try {
      await ensureBackdropImageLoaded(picked, { force: true });
      onError(null);
      commitBackdrop({ ...draft, preset: "custom-image", imageFile: picked }, true);
    } catch (err) {
      onError(backdropErrorMessage(err, t));
    } finally {
      setImageBusy(false);
    }
  };

  const activePreset = effectiveBackdropPreset(draft);
  const isProcedural = isProceduralBackdropPreset(activePreset);
  const colorMode = normalizeBackdropColorMode(draft.colorMode);
  const activePaletteId = normalizeBackdropPaletteId(draft.colorPalette);
  const presets = PRESET_CARDS.filter((item) => !(isWeb && item.desktopOnly));
  const isDefault = JSON.stringify(draft) === JSON.stringify(DEFAULT_CHAT_BACKDROP);

  const colorModes: ReadonlyArray<{ id: ChatBackdropColorMode; labelKey: string }> = [
    { id: "palette", labelKey: "settings.chatBackdropColorPalette" },
    { id: "accent", labelKey: "settings.chatBackdropColorAccent" },
    { id: "custom", labelKey: "settings.chatBackdropColorCustom" },
  ];

  return (
    <div className="flex w-full flex-col gap-2">
      <SettingsSectionLabel anchor="chatBackdrop">
        {t("settings.chatBackdrop")}
      </SettingsSectionLabel>
      <SettingsCard>
        <div className="flex flex-col gap-4 border-b border-separator-border py-3.5 pr-2.5">
          <div className="flex items-center justify-between gap-3">
            <p className="text-body-2-regular text-text-secondary">
              {t("settings.chatBackdropDesc")}
            </p>
            <Button
              size="small"
              variant="ghost"
              leadingIcon={RotateCcw}
              disabled={isDefault}
              onClick={() => commitBackdrop(DEFAULT_CHAT_BACKDROP, true)}
            >
              {t("settings.chatBackdropReset")}
            </Button>
          </div>

          {/* Live contrast & composition preview */}
          <div
            data-testid="chat-backdrop-preview"
            className="relative isolate flex h-36 w-full flex-col justify-between overflow-hidden rounded-xl border border-separator-border bg-background-primary-default p-3.5"
          >
            <ConversationBackdrop preview />
            <div className="relative z-10 flex items-center justify-between gap-2">
              <span className="inline-flex items-center gap-1 rounded-full border border-separator-border/80 bg-background-primary-default/80 px-2 py-0.5 text-[11px] font-medium text-text-secondary backdrop-blur-xs">
                <ShieldCheck className="size-3 text-accent-500" aria-hidden />
                {t("settings.chatBackdropContrastBadge", { scrim: draft.scrim })}
              </span>
              <span className="max-w-[52%] truncate rounded-xl bg-bubble-user px-2.5 py-1 text-[11px] font-medium text-bubble-user-foreground shadow-xs">
                {t("settings.chatBackdropPreviewUser")}
              </span>
            </div>
            <div className="relative z-10 mx-auto w-full max-w-[380px] rounded-lg bg-background-primary-default/40 px-2.5 py-1.5 text-left backdrop-blur-[1px]">
              <p className="truncate text-body-2-medium text-text-primary">
                {t("settings.chatBackdropPreviewTitle")}
              </p>
              <p className="truncate text-caption-1-regular text-text-secondary">
                {t("settings.chatBackdropPreviewBody")}
              </p>
            </div>
          </div>

          {/* Curated mood recipes (full spectrum, distinct vibes) */}
          <div className="flex flex-col gap-1.5">
            <div className="flex flex-wrap items-baseline justify-between gap-2">
              <span className="text-caption-1-medium text-text-secondary">
                {t("settings.chatBackdropRecipes")}
              </span>
              <span className="text-[11px] text-text-tertiary">
                {t("settings.chatBackdropRecipesHint")}
              </span>
            </div>
            <div className="flex flex-wrap items-center gap-1.5">
              {CHAT_BACKDROP_RECIPES.map((recipe) => {
                const active = matchesBackdropRecipe(draft, recipe);
                return (
                  <button
                    key={recipe.id}
                    type="button"
                    data-backdrop-recipe={recipe.id}
                    aria-pressed={active}
                    onClick={() => commitBackdrop(applyBackdropRecipe(draft, recipe), true)}
                    className={cx(
                      "flex cursor-pointer items-center gap-1.5 rounded-lg border px-2.5 py-1 text-caption-1-medium transition-all duration-150",
                      active
                        ? "border-accent-500 bg-pill-tab-blue-selected-background text-text-primary ring-1 ring-accent-500/30"
                        : "border-border-button-default bg-background-primary-default text-text-secondary hover:border-border-button-hover hover:bg-background-primary-hover hover:text-text-primary",
                    )}
                  >
                    <span className="inline-flex shrink-0 items-center -space-x-1" aria-hidden>
                      {recipe.swatches.map((hex, idx) => (
                        <span
                          key={idx}
                          className="size-2.5 rounded-full ring-1 ring-background-primary-default"
                          style={{ backgroundColor: hex }}
                        />
                      ))}
                    </span>
                    <span className="whitespace-nowrap">{t(recipe.labelKey)}</span>
                  </button>
                );
              })}
            </div>
          </div>

          {/* Curated visual preset gallery */}
          <div className="flex flex-col gap-1.5">
            <span className="text-caption-1-medium text-text-secondary">
              {t("settings.chatBackdropPresetsLabel")}
            </span>
            <div className="grid grid-cols-2 gap-2 sm:grid-cols-4">
              {presets.map((item) => {
                const Icon = item.icon;
                const selected = activePreset === item.id;
                return (
                  <button
                    key={item.id}
                    type="button"
                    data-backdrop-preset={item.id}
                    aria-pressed={selected}
                    onClick={() => commitBackdrop({ ...draft, preset: item.id }, true)}
                    className={cx(
                      "group flex cursor-pointer flex-col gap-1.5 rounded-xl border p-2 text-left transition-all duration-150",
                      selected
                        ? "border-accent-500 bg-pill-tab-blue-selected-background text-text-primary ring-1 ring-accent-500/35"
                        : "border-border-button-default bg-background-primary-default text-text-secondary hover:border-border-button-hover hover:bg-background-primary-hover hover:text-text-primary",
                    )}
                  >
                    <PresetThumbnail preset={item.id} />
                    <div className="flex items-center gap-1.5 px-0.5">
                      <Icon
                        className={cx(
                          "size-3.5 shrink-0",
                          selected ? "text-accent-500" : "text-foreground-icon-secondary",
                        )}
                        aria-hidden
                      />
                      <span className="truncate text-caption-1-medium">
                        {t(item.labelKey)}
                      </span>
                    </div>
                  </button>
                );
              })}
            </div>
          </div>
        </div>

        {activePreset !== "none" && (
          <>
            <SliderRow
              label={t("settings.chatBackdropOpacity")}
              value={draft.opacity}
              min={10}
              max={100}
              valueLabel={`${draft.opacity}%`}
              onChange={(opacity) => commitBackdrop({ ...draft, opacity })}
            />
            <SliderRow
              label={t("settings.chatBackdropScrim")}
              description={t("settings.chatBackdropScrimDesc")}
              value={draft.scrim}
              min={0}
              max={100}
              valueLabel={`${draft.scrim}%`}
              onChange={(scrim) => commitBackdrop({ ...draft, scrim })}
            />
            <SettingsRow
              label={t("settings.chatBackdropParallax")}
              description={t("settings.chatBackdropParallaxDesc")}
            >
              <Switch
                size="sm"
                aria-label={t("settings.chatBackdropParallax")}
                isSelected={draft.parallax}
                onChange={(parallax) => commitBackdrop({ ...draft, parallax }, true)}
              />
            </SettingsRow>
          </>
        )}

        {isProcedural && (
          <>
            <SliderRow
              label={t("settings.chatBackdropSpeed")}
              value={draft.speed}
              min={0}
              max={200}
              step={5}
              valueLabel={
                draft.speed === 0 ? t("settings.chatBackdropStatic") : `${draft.speed}%`
              }
              onChange={(speed) => commitBackdrop({ ...draft, speed })}
            />
            <SliderRow
              label={t("settings.chatBackdropScale")}
              value={draft.scale}
              min={20}
              max={100}
              valueLabel={`${draft.scale}%`}
              onChange={(scale) => commitBackdrop({ ...draft, scale })}
            />
            <SettingsRow
              label={t("settings.chatBackdropColorMode")}
              description={
                colorMode === "custom"
                  ? t("settings.chatBackdropColorGuardHint")
                  : undefined
              }
            >
              <div className="flex flex-col items-end gap-2">
                <div className="flex items-center gap-1 rounded-lg border border-border-button-default bg-background-secondary-default p-0.5">
                  {colorModes.map((mode) => {
                    const active = colorMode === mode.id;
                    return (
                      <button
                        key={mode.id}
                        type="button"
                        aria-pressed={active}
                        onClick={() => commitBackdrop({ ...draft, colorMode: mode.id }, true)}
                        className={cx(
                          "cursor-pointer rounded-md px-2 py-1 text-caption-1-medium transition-colors",
                          active
                            ? "bg-background-primary-default text-text-primary shadow-2xs"
                            : "text-text-secondary hover:text-text-primary",
                        )}
                      >
                        {t(mode.labelKey)}
                      </button>
                    );
                  })}
                </div>

                {colorMode === "palette" && (
                  <div className="flex flex-wrap justify-end gap-1.5">
                    {CHAT_BACKDROP_PALETTES.map((pal) => {
                      const active = activePaletteId === pal.id;
                      return (
                        <button
                          key={pal.id}
                          type="button"
                          data-backdrop-palette={pal.id}
                          aria-pressed={active}
                          onClick={() =>
                            commitBackdrop(
                              { ...draft, colorMode: "palette", colorPalette: pal.id },
                              true,
                            )
                          }
                          className={cx(
                            "flex cursor-pointer items-center gap-1.5 rounded-full border px-2 py-0.5 text-[11px] font-medium transition-all",
                            active
                              ? "border-accent-500 bg-pill-tab-blue-selected-background text-text-primary ring-1 ring-accent-500/30"
                              : "border-border-button-default bg-background-primary-default text-text-secondary hover:border-border-button-hover hover:text-text-primary",
                          )}
                        >
                          <span
                            className="h-2.5 w-6 rounded-full"
                            style={{
                              background: `linear-gradient(90deg, ${pal.swatches[0]} 0%, ${pal.swatches[1]} 50%, ${pal.swatches[2]} 100%)`,
                            }}
                            aria-hidden
                          />
                          <span>{t(pal.labelKey)}</span>
                        </button>
                      );
                    })}
                  </div>
                )}

                {colorMode === "custom" && (
                  <div className="flex flex-col items-end gap-2">
                    <div className="flex flex-wrap items-center justify-end gap-2">
                      <label className="flex items-center gap-1.5 text-[11px] text-text-secondary">
                        <span>{t("settings.chatBackdropColorPrimary")}</span>
                        <input
                          type="color"
                          aria-label={t("settings.chatBackdropColorPickAria")}
                          value={normalizeBackdropHexColor(draft.customColor)}
                          onChange={(e) =>
                            commitBackdrop({ ...draft, customColor: e.target.value })
                          }
                          className="h-6 w-7 cursor-pointer rounded border border-border-button-default bg-transparent p-0"
                        />
                      </label>
                      <label className="flex items-center gap-1.5 text-[11px] text-text-secondary">
                        <span>{t("settings.chatBackdropColorSecondary")}</span>
                        <input
                          type="color"
                          aria-label={t("settings.chatBackdropColorSecondaryPickAria")}
                          value={normalizeBackdropHexColor(
                            draft.customSecondaryColor,
                            DEFAULT_CHAT_BACKDROP.customSecondaryColor,
                          )}
                          onChange={(e) =>
                            commitBackdrop({ ...draft, customSecondaryColor: e.target.value })
                          }
                          className="h-6 w-7 cursor-pointer rounded border border-border-button-default bg-transparent p-0"
                        />
                      </label>
                    </div>
                    <div className="flex flex-wrap items-center justify-end gap-1.5">
                      {EXPRESSIVE_SWATCHES.map((swatch) => {
                        const activeSwatch =
                          normalizeBackdropHexColor(draft.customColor) === swatch;
                        return (
                          <button
                            key={swatch}
                            type="button"
                            aria-label={swatch}
                            aria-pressed={activeSwatch}
                            onClick={() =>
                              commitBackdrop({ ...draft, customColor: swatch }, true)
                            }
                            style={{ backgroundColor: swatch }}
                            className={cx(
                              "flex size-5 cursor-pointer items-center justify-center rounded-full border border-black/15 text-white transition-transform hover:scale-110",
                              activeSwatch &&
                                "ring-2 ring-text-primary ring-offset-1 ring-offset-background-primary-default",
                            )}
                          >
                            {activeSwatch && <Check className="size-3 stroke-[2.5]" aria-hidden />}
                          </button>
                        );
                      })}
                    </div>
                  </div>
                )}
              </div>
            </SettingsRow>
          </>
        )}

        {activePreset === "custom-image" && !isWeb && (
          <>
            <SettingsRow
              label={t("settings.chatBackdropImageFile")}
              description={t("settings.chatBackdropImageFileDesc")}
            >
              <Button
                size="small"
                variant="secondary"
                leadingIcon={Upload}
                disabled={imageBusy}
                onClick={() => void handlePickImage()}
              >
                <span className="block max-w-56 truncate" title={draft.imageFile || undefined}>
                  {draft.imageFile
                    ? fileNameOf(draft.imageFile)
                    : t("settings.chatBackdropChooseImage")}
                </span>
              </Button>
            </SettingsRow>
            <SliderRow
              label={t("settings.chatBackdropBlur")}
              value={draft.blur}
              min={0}
              max={24}
              valueLabel={`${draft.blur}px`}
              onChange={(blur) => commitBackdrop({ ...draft, blur })}
            />
            <SettingsRow label={t("settings.chatBackdropFit")}>
              <Select
                aria-label={t("settings.chatBackdropFit")}
                selectedKey={draft.fit}
                onSelectionChange={(key: Key | null) => {
                  if (key != null) {
                    commitBackdrop({ ...draft, fit: String(key) }, true);
                  }
                }}
                triggerClassName={SELECT_TRIGGER}
              >
                <SelectItem id="cover">{t("settings.chatBackdropFitCover")}</SelectItem>
                <SelectItem id="contain">{t("settings.chatBackdropFitContain")}</SelectItem>
                <SelectItem id="repeat">{t("settings.chatBackdropFitRepeat")}</SelectItem>
              </Select>
            </SettingsRow>
          </>
        )}
      </SettingsCard>
    </div>
  );
}
