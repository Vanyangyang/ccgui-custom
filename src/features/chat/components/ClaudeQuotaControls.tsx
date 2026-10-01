import { useTranslation } from "react-i18next";
import { Button } from "@/components/base/buttons/button";
import { ActionFeedbackIcon, useRunningFeedback } from "@/components/base/action-feedback";
import RefreshCw from "lucide-react/dist/esm/icons/refresh-cw";
import type { ClaudeQuotaSnapshot } from "@/lib/ipc";

export function ClaudeQuotaControls({ snapshot, loading, refresh }: {
  snapshot?: ClaudeQuotaSnapshot;
  loading: boolean;
  refresh: (force?: boolean) => Promise<void>;
}) {
  const { t, i18n } = useTranslation();
  const feedback = useRunningFeedback(loading);
  const error = snapshot?.errorCode;
  const errorKey = error && /proxy|guard|firewall|protection/.test(error)
    ? "chat.quotaProtectionUnavailable"
    : error && /auth|provider/.test(error) ? "chat.quotaAuthUnavailable" : "chat.quotaUnavailable";
  return <div className="flex flex-col gap-2 px-4 pb-3">
    <div className="flex items-center justify-between gap-3">
      <span className="text-caption-1-regular text-text-tertiary">{t("chat.quotaProtected")}</span>
      <Button size="small" disabled={loading} onClick={() => { void refresh(true); }}>
        <ActionFeedbackIcon icon={RefreshCw} feedback={feedback} spin iconClassName="size-3" runningClassName="text-blue-500" />
        {t(loading ? "chat.quotaRefreshing" : "chat.quotaRefresh")}
      </Button>
    </div>
    <p role="status" className="text-caption-1-regular text-text-tertiary">
      {loading ? t("chat.quotaRefreshing") : snapshot?.status === "unavailable" ? t(errorKey) : snapshot?.status === "stale" ? t("chat.quotaStale") : snapshot?.collectedAt ? t("chat.quotaUpdated", { time: new Date(snapshot.collectedAt * 1000).toLocaleTimeString(i18n.language) }) : t("chat.quotaUnavailable")}
    </p>
  </div>;
}
