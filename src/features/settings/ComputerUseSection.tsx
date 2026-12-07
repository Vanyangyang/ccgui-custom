import { useCallback, useEffect, useRef, useState } from "react";
import { useTranslation } from "react-i18next";
import { Button } from "@/components/base/buttons/button";
import { Chip } from "@/components/base/chips/chip";
import {
  SettingsCard,
  SettingsRow,
  SettingsSectionLabel,
} from "@/components/application/settings/settings-rows";
import { EngineIcon } from "@/components/foundations/icons/engine-icon";
import { CLI_DISPLAY_NAMES } from "@/components/foundations/icons/engine-brands";
import { errorText } from "@/lib/errors";
import { IS_MAC } from "@/lib/platform";
import { ipc, type ComputerUsePermissionStatus } from "@/lib/ipc";
import { useChatStore } from "@/features/chat/store";
import { engineSupportsComputerUse } from "@/features/chat/computer-use";

/**
 * Setup and capability status for the per-turn `/ccgui-cua <task>` command.
 * Cua Driver supplies the permissions guide and draws the agent cursor.
 */
export function ComputerUseSection() {
  const { t } = useTranslation();
  const engines = useChatStore((s) => s.engines);
  const [status, setStatus] = useState<ComputerUsePermissionStatus | null>(null);
  const [error, setError] = useState<string | null>(null);
  const latestStatusRequest = useRef(0);

  const refreshStatus = useCallback(() => {
    const request = ++latestStatusRequest.current;
    void ipc
      .computerUsePermissionStatus()
      .then((next) => {
        if (request !== latestStatusRequest.current) return;
        setStatus(next);
        setError(null);
      })
      .catch((e) => {
        if (request !== latestStatusRequest.current) return;
        const message = errorText(e);
        setError(message.startsWith("CUA_DRIVER_NOT_FOUND:") ? t("settings.computerUseDriverMissing") : message);
      });
  }, [t]);

  useEffect(() => {
    refreshStatus();
    window.addEventListener("focus", refreshStatus);
    return () => {
      window.removeEventListener("focus", refreshStatus);
      latestStatusRequest.current += 1;
    };
  }, [refreshStatus]);

  const openPane = useCallback(
    (kind: "accessibility" | "screenRecording") => {
      void ipc
        .computerUseOpenPermissionSettings(kind)
        .then(() => refreshStatus())
        .catch((e) => setError(errorText(e)));
    },
    [refreshStatus],
  );

  const granted = (ok: boolean | undefined) => (
    <Chip selected={ok === true}>
      {ok ? t("settings.computerUseGranted") : t("settings.computerUseNotGranted")}
    </Chip>
  );

  return (
    <div className="flex w-full flex-col gap-6">
      {error && (
        <p role="alert" className="text-body-regular text-text-error-primary">
          {t("common.error")}: {error}
        </p>
      )}

      {status && !error && (
        <div className="flex w-full flex-col gap-2">
          <SettingsSectionLabel>{t("settings.computerUsePermissions")}</SettingsSectionLabel>
          <SettingsCard>
            {!status.osPermissionsRequired ? (
              <SettingsRow
                label={t("settings.computerUseNoGrantNeeded")}
                description={t("settings.computerUseNoGrantNeededDesc")}
              />
            ) : (
              <>
                <SettingsRow
                  label={t("settings.computerUseAccessibility")}
                  description={t("settings.computerUseAccessibilityDesc")}
                >
                  <div className="flex items-center gap-2">
                    {granted(status?.accessibility)}
                    {IS_MAC && (
                      <Button
                        variant="secondary"
                        size="small"
                        onClick={() => openPane("accessibility")}
                      >
                        {t("settings.computerUseOpenPane")}
                      </Button>
                    )}
                  </div>
                </SettingsRow>
                <SettingsRow
                  label={t("settings.computerUseScreenRecording")}
                  description={t("settings.computerUseScreenRecordingDesc")}
                >
                  <div className="flex items-center gap-2">
                    {granted(status?.screenRecording)}
                    {IS_MAC && (
                      <Button
                        variant="secondary"
                        size="small"
                        onClick={() => openPane("screenRecording")}
                      >
                        {t("settings.computerUseOpenPane")}
                      </Button>
                    )}
                  </div>
                </SettingsRow>
              </>
            )}
          </SettingsCard>
        </div>
      )}

      <div className="flex w-full flex-col gap-2">
        <SettingsSectionLabel>{t("settings.computerUseUsage")}</SettingsSectionLabel>
        <SettingsCard>
          <SettingsRow
            label={t("settings.computerUseTrigger")}
            description={t("settings.computerUseTriggerDesc")}
          />
          <SettingsRow
            label={t("settings.computerUseCursor")}
            description={t("settings.computerUseCursorDesc")}
          />
        </SettingsCard>
      </div>

      <div className="flex w-full flex-col gap-2">
        <SettingsSectionLabel>{t("settings.computerUseEngines")}</SettingsSectionLabel>
        <SettingsCard>
          {engines.map((engine) => (
            <SettingsRow
              key={engine.id}
              label={CLI_DISPLAY_NAMES[engine.id] ?? engine.id}
              labelAdornment={<EngineIcon engine={engine.id} size={14} />}
            >
              <Chip selected={engineSupportsComputerUse(engines, engine.id)}>
                {engineSupportsComputerUse(engines, engine.id)
                  ? t("settings.computerUseEngineSupported")
                  : t("settings.computerUseEngineUnsupported")}
              </Chip>
            </SettingsRow>
          ))}
        </SettingsCard>
        <p className="px-3 text-body-2-regular text-text-secondary">
          {t("settings.computerUseEnginesDesc")}
        </p>
      </div>
    </div>
  );
}
