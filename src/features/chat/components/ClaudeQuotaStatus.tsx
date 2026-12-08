import { useEffect, useState, type ReactNode } from "react";
import { useTranslation } from "react-i18next";
import { ipc, type ClaudeProfile, type ClaudeQuotaSnapshot } from "@/lib/ipc";
import { CLI_CONFIG_CHANGED_EVENT, PSEUDO_LOCAL } from "@/features/settings/providers";
import { isNativeSubscriptionProvider } from "../subscription-quota";
import { useClaudeQuota } from "./use-claude-quota";
import { SubscriptionQuotaStatus } from "./SubscriptionQuotaStatus";
import { isWeb } from "@/lib/transport";

export function ClaudeQuotaControl({ providerId, workspacePath }: { providerId?: string; workspacePath?: string }) {
  const { t } = useTranslation();
  const [selection, setSelection] = useState("");
  const [accounts, setAccounts] = useState<{ profiles: ClaudeProfile[]; localName?: string; defaultProviderId?: string }>();
  const [configError, setConfigError] = useState(false);
  const accountId = selection || providerId?.trim();
  const quota = useClaudeQuota("claude", accountId, workspacePath);
  const profiles = accounts?.profiles ?? [];
  const localAccountName = accounts?.localName || t("chat.claudeQuotaLocal");
  const accountName = accounts && !configError
    ? profiles.find(profile => profile.id === accountId)?.name
      ?? (isNativeSubscriptionProvider(accountId || accounts.defaultProviderId) ? localAccountName : undefined)
    : undefined;
  useEffect(() => {
    let disposed = false;
    let revision = 0;
    const reload = async () => {
      const ticket = ++revision;
      try {
        const { claude } = await ipc.getCliConfig();
        if (disposed || ticket !== revision) return;
        const section = isWeb ? undefined : claude;
        const next = section?.claudeProfiles ?? [];
        setAccounts(section && {
          profiles: next,
          localName: section.claudeLocalAccountName?.trim(),
          defaultProviderId: section.current?.trim(),
        });
        setConfigError(false);
        setSelection(previous => previous && previous !== PSEUDO_LOCAL && !next.some(profile => profile.id === previous) ? "" : previous);
      } catch { if (!disposed && ticket === revision) setConfigError(true); }
    };
    void reload();
    window.addEventListener(CLI_CONFIG_CHANGED_EVENT, reload);
    return () => { disposed = true; window.removeEventListener(CLI_CONFIG_CHANGED_EVENT, reload); };
  }, []);
  return (
    <ClaudeQuotaStatus
      snapshot={quota.snapshot}
      now={quota.now}
      loading={quota.loading}
      refresh={quota.refresh}
      accountName={accountName}
      accountSelector={<>
        <label className="flex flex-col gap-1 text-caption-1-regular">
          {t("chat.claudeQuotaView")}
          <select
            aria-label={t("chat.claudeQuotaView")}
            value={selection}
            onChange={event => setSelection(event.target.value)}
            className="w-full rounded border border-border-button-default bg-background-primary-default p-1"
          >
            <option value="">{t("chat.claudeQuotaFollow")}</option>
            <option value={PSEUDO_LOCAL}>{localAccountName}</option>
            {profiles.map(profile => <option key={profile.id} value={profile.id}>{profile.name}</option>)}
          </select>
        </label>
        {configError && <p role="alert">{t("chat.claudeQuotaProfilesError")}</p>}
      </>}
    />
  );
}

export function ClaudeQuotaStatus(props: {
  snapshot?: ClaudeQuotaSnapshot;
  loading: boolean;
  refresh: () => Promise<void>;
  now?: number;
  accountName?: string;
  accountSelector?: ReactNode;
}) {
  return <SubscriptionQuotaStatus {...props} engine="claude" />;
}
