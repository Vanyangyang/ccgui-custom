import { useCallback, useEffect, useRef, useState } from "react";
import { useTranslation } from "react-i18next";
import RefreshCw from "lucide-react/dist/esm/icons/refresh-cw";
import { ActionFeedbackIcon, useActionFeedback } from "@/components/base/action-feedback";
import { Button } from "@/components/base/buttons/button";
import { Checkbox } from "@/components/base/checkbox/checkbox";
import { Collapsible } from "@/components/application/collapsible/collapsible";
import { SettingsCard, SettingsRow, SettingsSectionLabel } from "@/components/application/settings/settings-rows";
import { EngineIcon } from "@/components/foundations/icons/engine-icon";
import { CLI_DISPLAY_NAMES } from "@/components/foundations/icons/engine-brands";
import { classifyCursorCatalogError, cursorCatalogMessageKey, type CursorCatalogError } from "@/components/application/ai-chat/cursor-models";
import type { CodexAcceleratedTier } from "@/lib/codex-service-tier";
import { errorText } from "@/lib/errors";
import { ipc, type AppSettings, type ClaudeProfile, type EngineCatalog } from "@/lib/ipc";
import { listenSettingsChanged } from "@/lib/events";
import { useTauriEvent } from "@/hooks/use-tauri-event";
import { CLI_CONFIG_CHANGED_EVENT, PSEUDO_LOCAL } from "./providers";
import { TaskWorkspaceAccess } from "./TaskWorkspaceAccess";

const ENGINES = ["claude", "codex", "agy", "cursor"] as const;
type LeaderEngine = (typeof ENGINES)[number];
type PolicyMode = "unrestricted" | "restricted" | "disabled";
type CodexTiers = Record<string, CodexAcceleratedTier>;
interface ModelPolicy { mode: PolicyMode; models: string[]; codexTiers?: CodexTiers }
type Draft = Record<LeaderEngine, ModelPolicy>;
const POLICY_MODES = [
  ["unrestricted", "settings.leaderModeUnrestricted"],
  ["restricted", "settings.leaderModeRestricted"],
  ["disabled", "settings.leaderModeDisabled"],
] as const;
const CODEX_SPEED_OPTIONS = [
  { tier: "priority", catalogKey: "codexFastModels", label: "settings.leaderCodexFast" },
  { tier: "ultrafast", catalogKey: "codexUltrafastModels", label: "chat.codexUltrafast" },
] as const;

const CONTROL_CHARACTER = /\p{Cc}/u;
function normalizedModelId(id: string): string {
  // Keep invalid saved entries visible so a failed validation never broadens
  // a restriction silently. Valid IDs share the backend's trim/dedupe rule.
  // Rust str::trim uses Unicode White_Space: unlike JS trim it includes
  // U+0085 and does not strip the otherwise valid U+FEFF model-ID character.
  const trimmed = id.replace(/^\p{White_Space}+|\p{White_Space}+$/gu, "");
  return trimmed && !CONTROL_CHARACTER.test(trimmed) ? trimmed : id;
}

function isExplicitCursorModel(id: string): boolean {
  return !["auto", "default"].includes(id.toLowerCase());
}

function selectedCodexTiers(policy: ModelPolicy, tiers = policy.codexTiers): CodexTiers {
  if (policy.mode !== "restricted") return {};
  return Object.fromEntries(policy.models.flatMap((id) => {
    const tier = tiers?.[id];
    return tier === "priority" || tier === "ultrafast" ? [[id, tier] as const] : [];
  }));
}

function normalizedClaudeAccount(settings?: AppSettings): string {
  return settings?.leaderClaudeAccount?.trim() ?? "";
}

function policies(settings?: AppSettings): Draft {
  return Object.fromEntries(ENGINES.map((engine) => {
    const savedModels = settings?.leaderAllowedModels?.[engine];
    const policy: ModelPolicy = {
      mode: engine === "cursor" ? "restricted" : savedModels == null ? "unrestricted" : savedModels.length ? "restricted" : "disabled",
      models: [...new Set((savedModels ?? []).map(normalizedModelId))]
        .filter((id) => engine !== "cursor" || isExplicitCursorModel(id)),
    };
    if (engine === "codex") policy.codexTiers = selectedCodexTiers(policy, settings?.leaderCodexServiceTiers);
    return [engine, policy];
  })) as Draft;
}

function modelSelectionChanged(a: ModelPolicy, b: ModelPolicy): boolean {
  return a.mode !== b.mode || (a.mode === "restricted" && JSON.stringify(a.models) !== JSON.stringify(b.models));
}

function policyChanged(a: ModelPolicy, b: ModelPolicy): boolean {
  return modelSelectionChanged(a, b) || (a.mode === "restricted" &&
    a.models.some((id) => a.codexTiers?.[id] !== b.codexTiers?.[id]));
}

function mergeCodexPolicy(baseline: ModelPolicy, draft: ModelPolicy, latest: ModelPolicy): ModelPolicy {
  const selection = modelSelectionChanged(baseline, draft) ? draft : latest;
  const tiers = new Map(Object.entries(latest.codexTiers ?? {}));
  for (const id of draft.models) {
    const tier = draft.codexTiers?.[id];
    if (tier === baseline.codexTiers?.[id]) continue;
    if (tier) tiers.set(id, tier);
    else tiers.delete(id);
  }
  return { ...selection, codexTiers: selectedCodexTiers(selection, Object.fromEntries(tiers)) };
}

function EnginePolicyCard({
  engine,
  settings,
  policy,
  disabled,
  onChange,
  claudeAccount,
  claudeProfiles,
  claudeLocalName,
  claudeProfilesLoaded,
  onClaudeAccountChange,
}: {
  engine: LeaderEngine;
  settings?: AppSettings;
  policy: ModelPolicy;
  disabled: boolean;
  onChange: (policy: ModelPolicy) => void;
  claudeAccount?: string;
  claudeProfiles?: readonly ClaudeProfile[];
  claudeLocalName?: string;
  claudeProfilesLoaded?: boolean;
  onClaudeAccountChange?: (account: string) => void;
}) {
  const { t } = useTranslation();
  const [catalog, setCatalog] = useState<EngineCatalog>();
  const [loading, setLoading] = useState(true);
  const [error, setError] = useState<string | null>(null);
  const retry = useActionFeedback({ spin: true });
  const mounted = useRef(false);
  const request = useRef(0);
  const loadCatalog = useCallback(async (force = false) => {
    const currentRequest = ++request.current;
    const active = () => mounted.current && request.current === currentRequest;
    setLoading(true);
    try {
      let cursorError: CursorCatalogError | null = null;
      if (engine === "cursor" && typeof ipc.cursorModelCatalog === "function") {
        try {
          await ipc.cursorModelCatalog(force);
        } catch (reason) {
          cursorError = classifyCursorCatalogError(errorText(reason));
        }
      }
      const result = await ipc.listEngineModels(engine);
      if (active()) {
        setCatalog(result);
        if (cursorError) {
          const message = t(cursorCatalogMessageKey(cursorError));
          setError(message);
          throw new Error(message);
        }
        setError(null);
      }
    } catch (reason) {
      if (active()) setError(errorText(reason));
      throw reason;
    } finally { if (active()) setLoading(false); }
  }, [engine, t]);
  useEffect(() => {
    mounted.current = true;
    void loadCatalog().catch(() => {});
    return () => { mounted.current = false; request.current++; };
  }, [loadCatalog]);

  const defaultModel = settings?.defaultModels?.[engine] ? normalizedModelId(settings.defaultModels[engine]) : undefined;
  const firstCatalogModel = catalog?.models[0]?.id;
  const choices = [...new Set([
    ...(catalog?.models ?? []).map((model) => model.id),
    ...(settings?.customModels?.[engine] ?? []),
    ...(defaultModel ? [defaultModel] : []),
    ...(settings?.leaderAllowedModels?.[engine] ?? []),
    ...policy.models,
  ].map(normalizedModelId))].filter((id) => engine !== "cursor" || isExplicitCursorModel(id));
  const fallback = defaultModel && policy.models.includes(defaultModel) ? defaultModel : policy.models[0];
  const engineLabel = CLI_DISPLAY_NAMES[engine];
  const choicesDisabled = disabled || policy.mode !== "restricted";
  const speedOptionsFor = (id: string) => CODEX_SPEED_OPTIONS.filter(({ catalogKey }) => catalog?.[catalogKey]?.includes(id));
  const showSpeedNote = engine === "codex" && policy.mode === "restricted" && policy.models.some((id) => speedOptionsFor(id).length);
  const selectedClaudeAccount = claudeAccount ?? "";
  const claudeAccountMissing =
    engine === "claude" &&
    Boolean(selectedClaudeAccount) &&
    selectedClaudeAccount !== PSEUDO_LOCAL &&
    !(claudeProfiles ?? []).some((profile) => profile.id === selectedClaudeAccount);

  return (
    <div className="flex min-w-0 w-full flex-col gap-2">
      <SettingsSectionLabel>{engineLabel}</SettingsSectionLabel>
      <SettingsCard>
        {engine === "claude" && onClaudeAccountChange && (
          <div className="border-b border-separator-border">
            <SettingsRow
              anchor="leaderClaudeAccount"
              label={t("settings.leaderClaudeAccount")}
              labelAdornment={<EngineIcon engine="claude" size={14} />}
            >
              <select
                aria-label={t("settings.leaderClaudeAccount")}
                value={selectedClaudeAccount}
                disabled={disabled}
                onChange={(event) => onClaudeAccountChange(event.target.value)}
                className="max-w-[260px] rounded-lg border border-border-button-default bg-background-primary-default px-2.5 py-1.5 text-body-2-regular text-text-primary outline-none focus-visible:ring-2 focus-visible:ring-border-focus-ring disabled:opacity-50"
              >
                <option value="">{t("settings.leaderClaudeAccountDefault")}</option>
                <option value={PSEUDO_LOCAL}>
                  {claudeLocalName || t("settings.claudeProfileLocalAccount")}
                </option>
                {(claudeProfiles ?? []).map((profile) => (
                  <option key={profile.id} value={profile.id}>
                    {profile.name}
                  </option>
                ))}
                {claudeAccountMissing && (
                  <option value={selectedClaudeAccount}>
                    {t("settings.leaderClaudeAccountMissingOption")}
                  </option>
                )}
              </select>
            </SettingsRow>
            <div className="flex flex-col gap-1 pb-3 pr-3">
              <p className="text-body-2-regular text-text-secondary">
                {t("settings.leaderClaudeAccountDesc")}
              </p>
              {claudeProfilesLoaded && claudeAccountMissing && (
                <p role="alert" className="text-body-2-regular text-text-warning-primary">
                  {t("settings.leaderClaudeAccountMissing")}
                </p>
              )}
            </div>
          </div>
        )}
        <SettingsRow anchor={`leaderModels:${engine}`} label={t("settings.leaderRestrictModels")}
          labelAdornment={<EngineIcon engine={engine} size={14} />} />
        <div className="flex min-w-0 flex-col gap-3 py-3 pr-3">
          {engine !== "cursor" && <div role="group" aria-label={t("settings.leaderPolicyForEngine", { engine: engineLabel })}
            className="flex min-w-0 flex-wrap gap-2">
            {POLICY_MODES.map(([mode, label]) => <Button key={mode} size="small"
              variant={policy.mode === mode ? "primary" : "secondary"}
              aria-pressed={policy.mode === mode} disabled={disabled}
              onClick={() => onChange({ ...policy, mode, models: mode === "restricted" && !policy.models.length ?
                defaultModel ? [defaultModel] : firstCatalogModel ? [normalizedModelId(firstCatalogModel)] : [] : policy.models })}>
              {t(label)}
            </Button>)}
          </div>}
          <p role={engine !== "cursor" && policy.mode === "restricted" && policy.models.length === 0 ? "alert" : undefined}
            className={`text-body-2-regular [overflow-wrap:anywhere] ${engine !== "cursor" && policy.mode === "restricted" && policy.models.length === 0 ? "text-text-warning-primary" : "text-text-secondary"}`}>
            {engine === "cursor" ? t("settings.leaderCursorModelsNote") :
              policy.mode === "unrestricted" ? t("settings.leaderUnrestricted") :
              policy.mode === "disabled" ? t("settings.leaderDisabledPolicy") :
                policy.models.length === 0 ? t("settings.leaderEmptyPolicy") : t("settings.leaderModelFallback", { model: fallback })}
          </p>
          {showSpeedNote && <p className="text-body-2-regular text-text-secondary">{t("settings.leaderCodexSpeedNote")}</p>}
          {loading && <p role="status" className="text-body-2-regular text-text-secondary">{t("common.loading")}</p>}
          {error && <div className="flex min-w-0 flex-wrap items-center gap-2">
            <p role="alert" className="min-w-0 break-words text-body-2-regular text-text-error-primary">
              {t("settings.leaderCatalogError", { error })}
            </p>
            <Button variant="secondary" size="small" disabled={disabled || loading || retry.feedback === "running"} onClick={() => void retry.start(() => loadCatalog(true)).catch(() => {})}
              aria-label={t("settings.leaderRetryCatalog", { engine: engineLabel })}>
              <ActionFeedbackIcon icon={RefreshCw} feedback={retry.feedback} spin iconClassName="size-[18px]" />
              {t("settings.leaderRetry")}
            </Button>
          </div>}
          <Collapsible open={policy.mode === "restricted"} seconds={0.2}>
            <div aria-hidden={policy.mode !== "restricted"} className="flex min-w-0 flex-col gap-2">
              {choices.map((id) => {
                const selected = policy.models.includes(id);
                const speedOptions = engine === "codex" && selected ? speedOptionsFor(id) : [];
                return <div key={id} className="flex min-w-0 flex-wrap items-start gap-x-3 gap-y-1">
                  <Checkbox size="sm" className={`max-w-full items-start ${speedOptions.length ? "min-w-28" : "min-w-0"}`}
                    isDisabled={choicesDisabled} aria-label={`${engineLabel}: ${id}`} isSelected={selected}
                    onChange={(checked) => {
                      const models = checked ? [...policy.models, id] : policy.models.filter((value) => value !== id);
                      const codexTiers = policy.codexTiers && { ...policy.codexTiers };
                      if (!checked && codexTiers) delete codexTiers[id];
                      onChange({ ...policy, models, codexTiers });
                    }}>
                    <span className="[overflow-wrap:anywhere]">{!id.trim() || CONTROL_CHARACTER.test(id) ? JSON.stringify(id) : id}</span>
                  </Checkbox>
                  {speedOptions.map(({ tier, label }) => <Checkbox key={tier} size="sm" isDisabled={choicesDisabled}
                    aria-label={t("settings.leaderCodexSpeedForModel", { model: id, speed: t(label) })}
                    isSelected={policy.codexTiers?.[id] === tier}
                    onChange={(checked) => {
                      const codexTiers = { ...policy.codexTiers, [id]: tier };
                      if (!checked) delete codexTiers[id];
                      onChange({ ...policy, codexTiers });
                    }}>
                    {t(label)}
                  </Checkbox>)}
                </div>;
              })}
            </div>
          </Collapsible>
        </div>
      </SettingsCard>
    </div>
  );
}

export function LeaderSection() {
  const { t } = useTranslation();
  const [settings, setSettings] = useState<AppSettings>();
  const [draft, setDraft] = useState<Draft>(() => policies());
  const [claudeAccount, setClaudeAccount] = useState("");
  const [claudeProfiles, setClaudeProfiles] = useState<ClaudeProfile[]>([]);
  const [claudeLocalName, setClaudeLocalName] = useState("");
  const [claudeProfilesLoaded, setClaudeProfilesLoaded] = useState(false);
  const [loading, setLoading] = useState(true);
  const [saving, setSaving] = useState(false);
  const [error, setError] = useState<string | null>(null);
  const [saved, setSaved] = useState(false);
  const retry = useActionFeedback({ spin: true });
  const mounted = useRef(false);
  const request = useRef(0);
  const savePending = useRef(false);
  const settingsRef = useRef(settings);
  const draftRef = useRef(draft);
  const claudeAccountRef = useRef(claudeAccount);
  settingsRef.current = settings;
  draftRef.current = draft;
  claudeAccountRef.current = claudeAccount;

  useEffect(() => {
    mounted.current = true;
    return () => { mounted.current = false; request.current++; };
  }, []);
  useEffect(() => {
    if (typeof ipc.getCliConfig !== "function") return;
    let disposed = false;
    let ticket = 0;
    const reload = async () => {
      const current = ++ticket;
      try {
        const config = await ipc.getCliConfig();
        if (disposed || current !== ticket) return;
        setClaudeProfiles(config.claude?.claudeProfiles ?? []);
        setClaudeLocalName(config.claude?.claudeLocalAccountName?.trim() ?? "");
        setClaudeProfilesLoaded(true);
      } catch {
        // Keep last loaded account list; missing warning stays hidden until verified.
      }
    };
    void reload();
    window.addEventListener(CLI_CONFIG_CHANGED_EVENT, reload);
    return () => {
      disposed = true;
      window.removeEventListener(CLI_CONFIG_CHANGED_EVENT, reload);
    };
  }, []);
  const loadSettings = useCallback(async () => {
    const currentRequest = ++request.current;
    const active = () => mounted.current && request.current === currentRequest;
    setLoading(true);
    try {
      const result = await ipc.refreshAppSettings();
      if (active()) {
        setSettings(result);
        setDraft(policies(result));
        setClaudeAccount(normalizedClaudeAccount(result));
        setError(null);
      }
    } catch (reason) {
      if (active()) setError(errorText(reason));
      throw reason;
    } finally { if (active()) setLoading(false); }
  }, []);
  useEffect(() => { void loadSettings().catch(() => {}); }, [loadSettings]);
  useTauriEvent(() => listenSettingsChanged(() => {
    if (savePending.current) return;
    const token = ++request.current;
    void ipc.refreshAppSettings().then((result) => {
      if (!mounted.current || token !== request.current) return;
      const previous = policies(settingsRef.current);
      const next = policies(result);
      // Other entry points can save while this page is open. Adopt their
      // confirmed selections, but never erase this page's unsaved edits.
      for (const engine of ENGINES) {
        if (!policyChanged(draftRef.current[engine], previous[engine])) continue;
        if (engine === "cursor") {
          const removed = previous.cursor.models.filter(id => !draftRef.current.cursor.models.includes(id));
          const added = draftRef.current.cursor.models.filter(id => !previous.cursor.models.includes(id));
          next.cursor.models = [...new Set([...next.cursor.models, ...added])].filter(id => !removed.includes(id));
        } else if (engine === "codex") {
          next.codex = mergeCodexPolicy(previous.codex, draftRef.current.codex, next.codex);
        } else next[engine] = draftRef.current[engine];
      }
      const previousAccount = normalizedClaudeAccount(settingsRef.current);
      const nextAccount =
        claudeAccountRef.current !== previousAccount
          ? claudeAccountRef.current
          : normalizedClaudeAccount(result);
      settingsRef.current = result;
      draftRef.current = next;
      claudeAccountRef.current = nextAccount;
      setSettings(result);
      setDraft(next);
      setClaudeAccount(nextAccount);
      setLoading(false);
      setSaved(false);
    }).catch((reason) => { if (mounted.current && token === request.current) setError(errorText(reason)); });
  }));

  const baseline = policies(settings);
  const baselineClaudeAccount = normalizedClaudeAccount(settings);
  const changed = ENGINES.filter((engine) => policyChanged(draft[engine], baseline[engine]));
  const claudeAccountChanged = claudeAccount !== baselineClaudeAccount;
  const hasChanges = changed.length > 0 || claudeAccountChanged;
  const invalidDraft = ENGINES.some((engine) => engine !== "cursor" && draft[engine].mode === "restricted" && !draft[engine].models.length);
  const save = async () => {
    if (savePending.current || !settings || !hasChanges || invalidDraft) return;
    savePending.current = true;
    setSaving(true);
    setError(null);
    setSaved(false);
    try {
      const expected = { ...draft };
      if (changed.includes("cursor")) {
        const savedCursorModels = baseline.cursor.models;
        const selected = await ipc.updateCursorModelSelection(
          draft.cursor.models.filter(id => !savedCursorModels.includes(id)),
          savedCursorModels.filter(id => !draft.cursor.models.includes(id)),
        );
        expected.cursor = { mode: "restricted", models: selected };
      }
      const others = changed.filter(engine => engine !== "cursor");
      if (others.length || claudeAccountChanged) {
        const latest = await ipc.refreshAppSettings();
        if (!mounted.current) return;
        const leaderAllowedModels = { ...latest.leaderAllowedModels };
        let leaderCodexServiceTiers = latest.leaderCodexServiceTiers;
        if (others.includes("codex")) {
          expected.codex = mergeCodexPolicy(baseline.codex, draft.codex, policies(latest).codex);
          leaderCodexServiceTiers = expected.codex.codexTiers;
        }
        for (const engine of others) {
          const policy = expected[engine];
          if (policy.mode === "unrestricted") leaderAllowedModels[engine] = null;
          else leaderAllowedModels[engine] = policy.mode === "disabled" ? [] : [...policy.models];
        }
        await ipc.updateAppSettings({
          ...latest,
          leaderAllowedModels,
          leaderCodexServiceTiers,
          ...(claudeAccountChanged ? { leaderClaudeAccount: claudeAccount || null } : {}),
        });
      }
      const confirmed = await ipc.refreshAppSettings();
      if (!mounted.current) return;
      if (
        changed.some((engine) => policyChanged(expected[engine], policies(confirmed)[engine])) ||
        (claudeAccountChanged && normalizedClaudeAccount(confirmed) !== claudeAccount)
      ) {
        throw new Error(t("settings.leaderSaveMismatch"));
      }
      setSettings(confirmed);
      setDraft(policies(confirmed));
      setClaudeAccount(normalizedClaudeAccount(confirmed));
      setSaved(true);
    } catch (reason) {
      if (mounted.current) setError(errorText(reason));
    } finally {
      savePending.current = false;
      if (mounted.current) setSaving(false);
    }
  };

  return <div className="flex min-w-0 w-full flex-col gap-6">
    <TaskWorkspaceAccess />
    <p className="px-3 text-body-2-regular text-text-secondary">{t("settings.leaderDesc")}</p>
    {loading && <p role="status" className="px-3 text-body-2-regular text-text-secondary">{t("common.loading")}</p>}
    {error && <div className="flex flex-wrap items-center gap-2 px-3">
      <p role="alert" className="break-words text-body-2-regular text-text-error-primary">{t("common.error")}: {error}</p>
      {!settings && <Button variant="secondary" size="small" disabled={loading || retry.feedback === "running"}
        onClick={() => void retry.start(loadSettings).catch(() => {})}>
        <ActionFeedbackIcon icon={RefreshCw} feedback={retry.feedback} spin iconClassName="size-[18px]" />
        {t("settings.leaderRetry")}
      </Button>}
    </div>}
    {ENGINES.map((engine) => <EnginePolicyCard key={engine} engine={engine} settings={settings} policy={draft[engine]}
      disabled={loading || saving || !settings} onChange={(policy) => {
        setDraft((value) => ({ ...value, [engine]: policy })); setSaved(false);
      }}
      claudeAccount={engine === "claude" ? claudeAccount : undefined}
      claudeProfiles={engine === "claude" ? claudeProfiles : undefined}
      claudeLocalName={engine === "claude" ? claudeLocalName : undefined}
      claudeProfilesLoaded={engine === "claude" ? claudeProfilesLoaded : undefined}
      onClaudeAccountChange={engine === "claude" ? (account) => { setClaudeAccount(account); setSaved(false); } : undefined}
    />)}
    <p className="px-3 text-body-2-regular text-text-secondary">{t("settings.leaderModelsNote")}</p>
    <div className="flex flex-wrap items-center gap-3 px-3">
      <Button size="small" disabled={loading || saving || !settings || !hasChanges || invalidDraft} onClick={() => void save()}>
        {saving ? t("settings.leaderSaving") : t("common.save")}
      </Button>
      {saved && <p role="status" className="text-body-2-regular text-text-secondary">{t("settings.leaderSaved")}</p>}
    </div>
  </div>;
}
