import { useMemo } from "react";
import { useTranslation } from "react-i18next";
import { useShallow } from "zustand/react/shallow";
import Ban from "lucide-react/dist/esm/icons/ban";
import ShieldOff from "lucide-react/dist/esm/icons/shield-off";
import {
  SettingsCard,
  SettingsRow,
  SettingsSectionLabel,
} from "@/components/application/settings/settings-rows";
import { EngineIcon } from "@/components/foundations/icons/engine-icon";
import { CLI_DISPLAY_NAMES } from "@/components/foundations/icons/engine-brands";
import { useChatStore } from "@/features/chat/store";
import { worktreeMetaOf } from "@/lib/ipc";
import { normalizeEngineId } from "@/lib/workspace-engine-access";

const PRIMARY_ENGINES = ["claude", "codex", "agy", "cursor"] as const;

export function WorkspaceEngineAccessCard({
  onError,
}: {
  onError?: (e: unknown) => void;
}) {
  const { t } = useTranslation();
  const {
    workspaces,
    workspaceAliases,
    workspaceDeniedEngines,
    engines,
    setWorkspaceDeniedEngines,
  } = useChatStore(
    useShallow((s) => ({
      workspaces: s.workspaces,
      workspaceAliases: s.workspaceAliases,
      workspaceDeniedEngines: s.workspaceDeniedEngines,
      engines: s.engines,
      setWorkspaceDeniedEngines: s.setWorkspaceDeniedEngines,
    })),
  );

  // Top-level workspaces only; child worktrees inherit their parent workspace policy.
  const rootWorkspaces = useMemo(
    () =>
      workspaces.filter(
        (w) => !w.parentId && worktreeMetaOf(w) == null,
      ),
    [workspaces],
  );

  const engineIds = useMemo(() => {
    const ordered: string[] = [...PRIMARY_ENGINES];
    const seen = new Set<string>(ordered);
    for (const e of engines) {
      const id = normalizeEngineId(e.id);
      if (id && !seen.has(id) && (e.enabled || e.available)) {
        seen.add(id);
        ordered.push(id);
      }
    }
    for (const list of Object.values(workspaceDeniedEngines)) {
      for (const raw of list ?? []) {
        const id = normalizeEngineId(raw);
        if (id && !seen.has(id)) {
          seen.add(id);
          ordered.push(id);
        }
      }
    }
    return ordered;
  }, [engines, workspaceDeniedEngines]);

  if (rootWorkspaces.length === 0) return null;

  const toggleEngine = (workspaceId: string, engineId: string) => {
    const current = workspaceDeniedEngines[workspaceId] ?? [];
    const has = current.some((e) => normalizeEngineId(e) === engineId);
    const next = has
      ? current.filter((e) => normalizeEngineId(e) !== engineId)
      : [...current, engineId];
    void setWorkspaceDeniedEngines(workspaceId, next).catch((err) => {
      onError?.(err);
    });
  };

  const labelForEngine = (id: string) =>
    (CLI_DISPLAY_NAMES as Record<string, string>)[id] ?? id.toUpperCase();

  return (
    <div className="flex w-full flex-col gap-2" data-testid="settings-workspace-engine-access">
      <SettingsSectionLabel anchor="workspaceEngineAccess">
        {t("settings.workspaceEngineAccess")}
        <span className="ml-2 text-body-2-regular font-normal text-text-tertiary">
          {t("settings.workspaceEngineAccessDesc")}
        </span>
      </SettingsSectionLabel>
      <SettingsCard>
        {rootWorkspaces.map((ws) => {
          const denied = new Set(
            (workspaceDeniedEngines[ws.id] ?? []).map(normalizeEngineId),
          );
          const displayName = workspaceAliases[ws.id]?.trim() || ws.name;
          return (
            <SettingsRow
              key={ws.id}
              label={displayName}
              labelAdornment={
                denied.size > 0 ? (
                  <span className="inline-flex h-4 shrink-0 items-center gap-1 rounded-sm border border-status-amber-border bg-status-amber-bg px-1.5 text-caption-2-medium text-status-amber-text">
                    <ShieldOff className="size-2.5" aria-hidden />
                    {t("settings.workspaceEngineRestrictedCount", { count: denied.size })}
                  </span>
                ) : undefined
              }
              description={ws.path}
            >
              <div
                className="flex flex-wrap items-center justify-end gap-1.5"
                role="group"
                aria-label={t("settings.workspaceEngineAccessFor", { name: displayName })}
              >
                {engineIds.map((engineId) => {
                  const isDenied = denied.has(engineId);
                  const engineLabel = labelForEngine(engineId);
                  return (
                    <button
                      key={engineId}
                      type="button"
                      aria-pressed={isDenied}
                      title={
                        isDenied
                          ? t("settings.workspaceEngineDeniedTip", { engine: engineLabel })
                          : t("settings.workspaceEngineAllowedTip", { engine: engineLabel })
                      }
                      onClick={() => toggleEngine(ws.id, engineId)}
                      className={
                        isDenied
                          ? "inline-flex h-7 cursor-pointer items-center gap-1.5 rounded-md border border-border-error-primary bg-background-error-subtle px-2 text-caption-1-medium text-text-error-primary transition-colors duration-150 hover:opacity-90"
                          : "inline-flex h-7 cursor-pointer items-center gap-1.5 rounded-md border border-border-button-default bg-background-secondary-default px-2 text-caption-1-medium text-text-secondary transition-colors duration-150 hover:bg-background-secondary-hover hover:text-text-primary"
                      }
                    >
                      <EngineIcon engine={engineId} size={13} />
                      <span>{engineLabel}</span>
                      {isDenied && <Ban className="size-3 shrink-0" aria-hidden />}
                    </button>
                  );
                })}
              </div>
            </SettingsRow>
          );
        })}
      </SettingsCard>
    </div>
  );
}
