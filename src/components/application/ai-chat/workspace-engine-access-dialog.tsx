import { useMemo, useState } from "react";
import { useTranslation } from "react-i18next";
import { useShallow } from "zustand/react/shallow";
import ShieldOff from "lucide-react/dist/esm/icons/shield-off";
import { ModalShell } from "@/components/dialogs";
import { Button } from "@/components/base/buttons/button";
import { Checkbox } from "@/components/base/checkbox/checkbox";
import { EngineIcon } from "@/components/foundations/icons/engine-icon";
import { CLI_DISPLAY_NAMES } from "@/components/foundations/icons/engine-brands";
import { useChatStore } from "@/features/chat/store";
import { normalizeEngineId } from "@/lib/workspace-engine-access";

const PRIMARY_ENGINES = ["claude", "codex", "agy", "cursor"] as const;

export function WorkspaceEngineAccessDialog({
  workspaceId,
  onClose,
}: {
  workspaceId: string;
  onClose: () => void;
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

  const workspace = workspaces.find((w) => w.id === workspaceId);
  const [selectedDenied, setSelectedDenied] = useState<string[]>(() =>
    (workspaceDeniedEngines[workspaceId] ?? []).map(normalizeEngineId),
  );
  const [saving, setSaving] = useState(false);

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
    for (const raw of selectedDenied) {
      const id = normalizeEngineId(raw);
      if (id && !seen.has(id)) {
        seen.add(id);
        ordered.push(id);
      }
    }
    return ordered;
  }, [engines, selectedDenied]);

  if (!workspace) return null;

  const displayName = workspaceAliases[workspace.id]?.trim() || workspace.name;
  const labelForEngine = (id: string) =>
    (CLI_DISPLAY_NAMES as Record<string, string>)[id] ?? id.toUpperCase();

  const toggle = (engineId: string, denied: boolean) => {
    setSelectedDenied((prev) =>
      denied
        ? prev.includes(engineId)
          ? prev
          : [...prev, engineId]
        : prev.filter((id) => id !== engineId),
    );
  };

  const handleSave = async () => {
    setSaving(true);
    try {
      await setWorkspaceDeniedEngines(workspace.id, selectedDenied);
      onClose();
    } finally {
      setSaving(false);
    }
  };

  return (
    <ModalShell
      label={t("chat.workspaceEngineAccessTitle")}
      onClose={onClose}
      className="w-[28rem] max-w-[calc(100vw-2rem)]"
    >
      <div className="flex items-center gap-2">
        <ShieldOff className="size-4 shrink-0 text-text-secondary" aria-hidden />
        <h2 className="text-body-medium font-semibold text-text-primary">
          {t("chat.workspaceEngineAccessTitle")}
        </h2>
      </div>
      <p className="mt-1 break-all text-caption-1-regular text-text-tertiary">
        {displayName} — {workspace.path}
      </p>
      <p className="mt-2 text-body-2-regular text-text-secondary">
        {t("chat.workspaceEngineAccessHint")}
      </p>

      <div className="mt-3 flex flex-col gap-2 rounded-xl border border-border-primary bg-background-secondary-default p-3">
        {engineIds.map((engineId) => {
          const isDenied = selectedDenied.includes(engineId);
          const engineLabel = labelForEngine(engineId);
          return (
            <Checkbox
              key={engineId}
              size="sm"
              isDisabled={saving}
              isSelected={isDenied}
              onChange={(checked) => toggle(engineId, checked)}
            >
              <span className="inline-flex items-center gap-2 text-body-2-medium text-text-primary">
                <EngineIcon engine={engineId} size={14} />
                <span>
                  {t("chat.workspaceEngineDenyCheckbox", { engine: engineLabel })}
                </span>
              </span>
            </Checkbox>
          );
        })}
      </div>

      <div className="mt-4 flex justify-end gap-2">
        <Button variant="secondary" size="small" disabled={saving} onClick={onClose}>
          {t("common.cancel")}
        </Button>
        <Button variant="primary" size="small" disabled={saving} onClick={() => void handleSave()}>
          {t("common.save")}
        </Button>
      </div>
    </ModalShell>
  );
}
