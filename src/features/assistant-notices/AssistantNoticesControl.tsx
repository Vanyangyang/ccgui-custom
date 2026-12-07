import { useTranslation } from "react-i18next";
import { Switch } from "@/components/base/switch/switch";
import { Button } from "@/components/base/buttons/button";
import { Select, SelectItem } from "@/components/base/select/select";
import { SettingsCard, SettingsRow, SettingsSectionLabel } from "@/components/application/settings/settings-rows";
import { getEffortLevels, getDefaultEffort } from "@/components/application/ai-chat/effort-levels";
import { modelHasNoEffort } from "@/components/application/ai-chat/model-effort";
import { EngineIcon } from "@/components/foundations/icons/engine-icon";
import { CLI_DISPLAY_NAMES } from "@/components/foundations/icons/engine-brands";
import { ActionFeedbackIcon, useActionFeedback } from "@/components/base/action-feedback";
import Check from "lucide-react/dist/esm/icons/check";
import type { AutoTitleModel } from "@/lib/ipc";
import { isWeb } from "./api";
import { noticeModelKey, useNoticeSettings, vertexModel } from "./use-notice-settings";
import { NoticeFeedFeedback } from "./AssistantNoticesOverlay";
import { CompletionAudioSettings } from "./CompletionAudioSettings";
import { useCompletionAudio } from "./use-completion-audio";

const trigger = "h-8 max-w-72";

function resolveRouteChoice(
  models: AutoTitleModel[],
  providers: Record<string, string>,
  engine: string | undefined,
  modelId: string | undefined,
  effort: string | undefined,
) {
  const activeEngine = engine ?? "agy_vertex";
  const activeModel = modelId ?? "gemini-4-argon";
  const activeEffort = effort ?? "medium";
  const selectedKey = engine !== undefined && modelId !== undefined
    ? noticeModelKey({ engine: activeEngine, id: activeModel })
    : noticeModelKey(vertexModel);
  const selected = models.find(model => noticeModelKey(model) === selectedKey);
  const noEffort = selected?.effortLevels?.length === 0
    || Boolean(engine !== undefined && modelId !== undefined && modelHasNoEffort(activeEngine, activeModel));
  const choices = selected || engine === undefined
    ? models
    : [{ engine: activeEngine, id: activeModel, name: activeModel, provider: providers[activeEngine] ?? "", supportsEffort: false, resolvedModel: null }, ...models];
  const levels: string[] = selected?.engine === "agy_vertex"
    ? ["medium"]
    : getEffortLevels(activeEngine || "claude").filter(level => !selected?.effortLevels || selected.effortLevels.includes(level));
  const efforts = effort !== undefined && !levels.includes(activeEffort) ? [activeEffort, ...levels] : levels;
  return { selectedKey, selected, noEffort, choices, efforts };
}

function nextEffortForModel(model: AutoTitleModel, currentEngine: string | undefined, currentEffort: string | undefined): string {
  if (model.engine === "agy_vertex") return "medium";
  if (modelHasNoEffort(model.engine, model.id) || model.effortLevels?.length === 0) return "";
  if (!model.supportsEffort && model.effortLevels?.[0]) return model.effortLevels[0];
  if (model.id === "" && currentEngine === model.engine && currentEffort && getEffortLevels(model.engine).some(level => level === currentEffort)) {
    return currentEffort;
  }
  if (model.effortLevels?.includes(getDefaultEffort(model.engine))) return getDefaultEffort(model.engine);
  return model.effortLevels?.[0] ?? getDefaultEffort(model.engine);
}

export function AssistantNoticesControl() {
  const { t } = useTranslation();
  const { status, draft, busy, error, models, displays, providers, catalogError, dirty, change, discard, save, retry } = useNoticeSettings();
  const feedback = useActionFeedback();
  // Audio preferences load only after the service reports itself usable.
  const audio = useCompletionAudio(Boolean(status?.available && status.voiceAvailable));
  const hasUnsavedEdits = dirty || audio.dirty;
  const needsSave = hasUnsavedEdits || status?.reason === "legacy_preferences_unavailable";
  if (isWeb) return null;
  const disabled = !draft || busy;
  async function saveAll() {
    let firstError: unknown = null;
    if (dirty || status?.reason === "legacy_preferences_unavailable") {
      try { await save(); } catch (cause) { firstError = cause; }
    }
    if (audio.dirty) {
      try { await audio.save(); } catch (cause) { firstError ??= cause; }
    }
    if (firstError !== null) throw firstError;
  }
  const primary = resolveRouteChoice(models, providers, draft?.observerEngine, draft?.observerModel, draft?.observerEffort);
  const adversarial = resolveRouteChoice(models, providers, draft?.adversarialEngine, draft?.adversarialModel, draft?.adversarialEffort);
  const adversarialControlsDisabled = disabled || !draft?.adversarialEnabled;
  const target = draft?.displayTarget;
  const disconnected = target?.mode === "fixed" && !displays.some(display => display.id === target.id);
  const toggles = (keys: Array<"enabled" | "observerEnabled" | "paused" | "focusMode" | "voiceEnabled">) => keys.map(key => <SettingsRow key={key} anchor={key} label={t(`assistantNotices.${key}`)}>
    <Switch size="sm" aria-label={t(`assistantNotices.${key}`)} isSelected={draft?.[key] ?? false} isDisabled={disabled} onChange={value => change({ [key]: value })} />
  </SettingsRow>);
  const renderModelLabel = (model: AutoTitleModel) => [
    ...new Set([
      model.id === "" ? t("assistantNotices.engineDefaultModel") : model.name,
      model.engine === "agy_vertex" ? "Vertex" : CLI_DISPLAY_NAMES[model.engine] ?? model.engine,
      model.provider || providers[model.engine],
    ].filter(Boolean)),
  ].join(" · ");
  const adversarialModelDescription = !draft?.adversarialEnabled
    ? t("assistantNotices.adversarialDisabledHint")
    : t(!adversarial.selected ? "assistantNotices.modelUnavailable" : adversarial.selected.engine === "agy" ? "assistantNotices.agyModelDescription" : "assistantNotices.modelDescription");
  return <section className="assistant-notices-settings space-y-4" aria-label={t("assistantNotices.title")} aria-busy={busy}>
    <SettingsSectionLabel>{t("assistantNotices.scopeGroup")}</SettingsSectionLabel>
    <SettingsCard>{toggles(["enabled"])}
      <SettingsRow anchor="sources" label={t("assistantNotices.sources")} description={t("assistantNotices.scopeDescription")}>
        <div className="flex max-w-80 flex-wrap gap-2">{status?.sourceEngines.map(engine => <span key={engine} className="inline-flex items-center gap-1 text-caption-1-regular"><EngineIcon engine={engine} size={16} />{CLI_DISPLAY_NAMES[engine] ?? engine}{providers[engine] ? ` · ${providers[engine]}` : ""}</span>)}</div>
      </SettingsRow>
    </SettingsCard>
    <SettingsSectionLabel>{t("assistantNotices.observerGroup")}</SettingsSectionLabel>
    <p className="text-body-2-regular text-text-secondary">{t("assistantNotices.controlsDescription")}</p>
    <SettingsCard>{toggles(["observerEnabled", "paused", "focusMode"])}
      <SettingsRow anchor="observerModel" label={t("assistantNotices.observerModel")} description={t(!primary.selected ? "assistantNotices.modelUnavailable" : primary.selected.engine === "agy" ? "assistantNotices.agyModelDescription" : "assistantNotices.modelDescription")}>
        <Select aria-label={t("assistantNotices.observerModel")} selectedKey={primary.selectedKey} isDisabled={disabled} triggerClassName={trigger} onSelectionChange={key => {
          const model = models.find(item => noticeModelKey(item) === key); if (!model) return;
          const effort = nextEffortForModel(model, draft?.observerEngine, draft?.observerEffort);
          change({ observerEngine: model.engine, observerModel: model.id, observerEffort: effort });
        }}>{primary.choices.map(model => <SelectItem key={noticeModelKey(model)} id={noticeModelKey(model)}>{renderModelLabel(model)}</SelectItem>)}</Select>
      </SettingsRow>
      {!primary.noEffort && <SettingsRow anchor="observerEffort" label={t("assistantNotices.observerEffort")}>
        <Select aria-label={t("assistantNotices.observerEffort")} selectedKey={draft?.observerEffort ?? "medium"} isDisabled={disabled || !primary.selected?.supportsEffort || primary.selected.engine === "agy_vertex"} triggerClassName={trigger} onSelectionChange={key => change({ observerEffort: String(key) })}>
          {primary.efforts.map(level => <SelectItem key={level} id={level}>{level}</SelectItem>)}
        </Select>
      </SettingsRow>}
      <SettingsRow anchor="adversarialEnabled" label={t("assistantNotices.adversarialEnabled")} description={t("assistantNotices.adversarialDescription")}>
        <Switch size="sm" aria-label={t("assistantNotices.adversarialEnabled")} isSelected={draft?.adversarialEnabled ?? false} isDisabled={disabled} onChange={value => change({ adversarialEnabled: value })} />
      </SettingsRow>
      <SettingsRow anchor="adversarialModel" label={t("assistantNotices.adversarialModel")} description={adversarialModelDescription}>
        <Select aria-label={t("assistantNotices.adversarialModel")} selectedKey={adversarial.selectedKey} isDisabled={adversarialControlsDisabled} triggerClassName={trigger} onSelectionChange={key => {
          const model = models.find(item => noticeModelKey(item) === key); if (!model) return;
          const effort = nextEffortForModel(model, draft?.adversarialEngine, draft?.adversarialEffort);
          change({ adversarialEngine: model.engine, adversarialModel: model.id, adversarialEffort: effort });
        }}>{adversarial.choices.map(model => <SelectItem key={noticeModelKey(model)} id={noticeModelKey(model)}>{renderModelLabel(model)}</SelectItem>)}</Select>
      </SettingsRow>
      {!adversarial.noEffort && <SettingsRow anchor="adversarialEffort" label={t("assistantNotices.adversarialEffort")}>
        <Select aria-label={t("assistantNotices.adversarialEffort")} selectedKey={draft?.adversarialEffort ?? "medium"} isDisabled={adversarialControlsDisabled || !adversarial.selected?.supportsEffort || adversarial.selected.engine === "agy_vertex"} triggerClassName={trigger} onSelectionChange={key => change({ adversarialEffort: String(key) })}>
          {adversarial.efforts.map(level => <SelectItem key={level} id={level}>{level}</SelectItem>)}
        </Select>
      </SettingsRow>}
    </SettingsCard>
    <SettingsSectionLabel>{t("assistantNotices.voiceGroup")}</SettingsSectionLabel>
    <SettingsCard>{toggles(["voiceEnabled"])}<CompletionAudioSettings audio={audio} engines={status?.sourceEngines ?? []} disabled={disabled || audio.busy} /></SettingsCard>
    {audio.previewError && <p role="alert" className="text-body-2-regular text-text-error-primary">{t(audio.previewError)}</p>}
    {audio.voicesError && audio.draft && <p role="status" className="text-body-2-regular text-text-secondary">{t("assistantNotices.audioVoicesError")}</p>}
    <NoticeFeedFeedback error={Boolean(audio.error)} retry={audio.reload} errorKey={audio.error || "assistantNotices.audioSettingsError"} retryLabelKey="assistantNotices.audioReload" />
    <SettingsSectionLabel>{t("assistantNotices.displayGroup")}</SettingsSectionLabel>
    <SettingsCard>
      <SettingsRow anchor="displayTarget" label={t("assistantNotices.displayTarget")} description={disconnected ? t("assistantNotices.displayDisconnected") : undefined}>
        <Select aria-label={t("assistantNotices.displayTarget")} selectedKey={target?.mode === "fixed" ? `fixed:${target.id}` : "active"} isDisabled={disabled} triggerClassName={trigger} onSelectionChange={key => {
          if (key === "active") change({ displayTarget: { mode: "active" } });
          else { const display = displays.find(item => `fixed:${item.id}` === key); if (display) change({ displayTarget: { mode: "fixed", id: display.id, label: display.label } }); }
        }}>
          <SelectItem id="active">{t("assistantNotices.activeDisplay")}</SelectItem>
          {disconnected && target?.mode === "fixed" && <SelectItem id={`fixed:${target.id}`}>{target.label} · {t("assistantNotices.disconnected")}</SelectItem>}
          {displays.map(display => <SelectItem key={display.id} id={`fixed:${display.id}`}>{display.label} · {display.width} × {display.height}</SelectItem>)}
        </Select>
      </SettingsRow>
      {(["bodyTextPercent", "titleTextPercent", "interfaceTextPercent"] as const).map(key => <SettingsRow key={key} anchor={key} label={t(`assistantNotices.${key}`)}>
        <Select aria-label={t(`assistantNotices.${key}`)} selectedKey={String(draft?.[key] ?? 100)} isDisabled={disabled} triggerClassName={trigger} onSelectionChange={value => change({ [key]: Number(value) })}>
          {Array.from({ length: key === "bodyTextPercent" ? 23 : 13 }, (_, i) => 80 + i * 10).map(value => <SelectItem key={value} id={String(value)}>{value}%</SelectItem>)}
        </Select>
      </SettingsRow>)}
    </SettingsCard>
    <p className="text-body-2-regular text-text-secondary">{t("assistantNotices.sharedPreferences")} <a className="underline" href="#/settings?page=general">{t("settings.general")}</a></p>
    {status && !status.available && <p role="status">{t("assistantNotices.unavailable")}</p>}
    {status && (!status.observerAvailable || status.reason.startsWith("observer_")) && <p role="status">
      {t(status.reason === "observer_invalid_request" ? "assistantNotices.observerInvalidRequest" : "assistantNotices.observerUnavailable")}
    </p>}
    {status && status.adversarialEnabled && !status.adversarialAvailable && <p role="status">{t("assistantNotices.adversarialUnavailable")}</p>}
    {status?.reason === "legacy_preferences_unavailable" && <p role="status">{t("assistantNotices.legacyPreferencesUnavailable")}</p>}
    {status && !status.voiceAvailable && <p role="status">{t("assistantNotices.voiceUnavailable")}</p>}
    <div className="assistant-notices-save-bar" data-dirty={needsSave ? "true" : "false"}>
      <div className="assistant-notices-save-bar-status">
        <p role="status" className="text-body-2-regular text-text-secondary">
          {t(needsSave ? "assistantNotices.unsavedChanges" : "assistantNotices.allSaved")}
        </p>
        <NoticeFeedFeedback error={Boolean(error)} retry={retry} errorKey={error || "assistantNotices.settingsError"} retryLabelKey="assistantNotices.reloadSettings" />
        <NoticeFeedFeedback error={catalogError} retry={retry} errorKey="assistantNotices.catalogError" retryLabelKey="assistantNotices.reloadSettings" />
      </div>
      <div className="assistant-notices-save-bar-actions">
        {hasUnsavedEdits && <Button size="small" variant="ghost" disabled={disabled || audio.busy} onClick={() => {
          if (dirty) discard();
          if (audio.dirty) audio.discard();
        }}>{t("assistantNotices.discardChanges")}</Button>}
        <Button size="small" disabled={disabled || audio.busy || !needsSave} onClick={() => { void feedback.start(saveAll).catch(() => {}); }}>
          <ActionFeedbackIcon icon={Check} feedback={feedback.feedback} />{t("assistantNotices.save")}
        </Button>
      </div>
    </div>
  </section>;
}
