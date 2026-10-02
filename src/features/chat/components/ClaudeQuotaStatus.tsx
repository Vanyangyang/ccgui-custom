import { useRef, useState } from "react";
import { useTranslation } from "react-i18next";
import { Button as AriaButton, Dialog, DialogTrigger, Popover } from "react-aria-components";
import { Button } from "@/components/base/buttons/button";
import { ActionFeedbackIcon } from "@/components/base/action-feedback";
import RefreshCw from "lucide-react/dist/esm/icons/refresh-cw";
import type { ClaudeQuotaSnapshot } from "@/lib/ipc";
import { useDismissOnOutsidePress, useTriggerToggle } from "@/utils/use-dismiss-on-outside-press";
import { compactQuotaReset, quotaResetCountdown, validClaudeQuotaSnapshot } from "../claude-quota";

export function ClaudeQuotaStatus({ snapshot, loading, refresh, now = Date.now() / 1000 }: {
  snapshot?: ClaudeQuotaSnapshot;
  loading: boolean;
  refresh: () => Promise<void>;
  now?: number;
}) {
  const { t, i18n } = useTranslation();
  const [open, setOpen] = useState(false);
  const triggerRef = useRef<HTMLButtonElement>(null);
  const popoverRef = useRef<HTMLElement>(null);
  useDismissOnOutsidePress(open, () => setOpen(false), [triggerRef, popoverRef]);
  const allowOpenChange = useTriggerToggle(open, triggerRef);
  const quota = snapshot ? validClaudeQuotaSnapshot(snapshot, now) : undefined;
  const percentage = (value: number | undefined) => value === undefined ? "—" : `${new Intl.NumberFormat(i18n.language, { maximumFractionDigits: 2 }).format(value)}%`;
  const summary = t("chat.quotaSummary", {
    fiveHour: percentage(quota?.windows.fiveHour?.usedPercentage),
    sevenDay: percentage(quota?.windows.sevenDay?.usedPercentage),
  });
  const resets = (["fiveHour", "sevenDay"] as const).flatMap(name => {
    const resetsAt = quota?.windows[name]?.resetsAt;
    const time = compactQuotaReset(resetsAt, name, i18n.language, now);
    return time === undefined || resetsAt === undefined ? [] : [{
      name,
      date: new Date(resetsAt * 1000),
      label: t(name === "fiveHour" ? "chat.quotaFiveHourResetShort" : "chat.quotaSevenDayResetShort", { time }),
    }];
  });
  const resetSummary = resets.map(reset => reset.label).join(" · ");
  const stale = quota?.status === "stale";
  const error = quota?.errorCode;
  const errorKey = error && /proxy|guard|firewall|protection/.test(error)
    ? "chat.quotaProtectionUnavailable"
    : error && /auth|provider/.test(error) ? "chat.quotaAuthUnavailable"
    : error === "quota_expired" ? "chat.quotaExpired" : "chat.quotaUnavailable";
  const collectedAt = quota?.collectedAt;
  const validCollectedAt = collectedAt !== undefined && Number.isFinite(collectedAt) && collectedAt > 0 && collectedAt <= now && Number.isFinite(new Date(collectedAt * 1000).getTime());

  return <DialogTrigger isOpen={open} onOpenChange={next => { if (allowOpenChange(next)) setOpen(next); }}>
    <AriaButton
      ref={triggerRef}
      aria-label={`${t("chat.quotaPlan")} · ${summary}${resetSummary ? ` · ${resetSummary}` : ""}${stale ? ` · ${t("chat.quotaStaleShort")}` : ""}`}
      className="flex min-w-0 max-w-full cursor-pointer flex-wrap items-center justify-end gap-x-3 rounded-full px-1.5 py-1 text-caption-1-regular text-text-tertiary outline-none transition-colors duration-150 hover:bg-background-tertiary-default active:bg-background-tertiary-default focus-visible:ring-2 focus-visible:ring-border-focus-ring motion-reduce:transition-none"
    >
      {resets.length > 0 && <span className="flex min-w-0 flex-wrap items-center justify-end gap-x-2">
        {resets.map(reset => <time key={reset.name} dateTime={reset.date.toISOString()}
          title={t("chat.quotaResetAt", { time: reset.date.toLocaleString(i18n.language) })}
          className="whitespace-nowrap">{reset.label}</time>)}
      </span>}
      <span className="whitespace-nowrap">{summary}{stale && <span className="text-text-warning-primary" aria-hidden> · {t("chat.quotaStaleShort")}</span>}</span>
    </AriaButton>
    <Popover ref={popoverRef} isNonModal placement="top end" offset={8}
      className="w-72 max-w-[calc(100vw-2rem)] origin-bottom-right rounded-xl border border-border-button-default bg-background-primary-default p-3 shadow-dropdown outline-none transition duration-150 ease-out data-[entering]:scale-95 data-[entering]:opacity-0 data-[exiting]:scale-95 data-[exiting]:opacity-0 motion-reduce:transition-none">
      <Dialog aria-label={t("chat.quotaDetails")} className="flex flex-col gap-3 outline-none">
        <div className="flex flex-col gap-2">
          <h3 className="text-body-2-medium text-text-secondary">{t("chat.quotaPlan")}</h3>
          <dl className="flex flex-col gap-1 text-caption-1-regular">
            <div className="flex items-start justify-between gap-3">
              <dt className="shrink-0 text-text-tertiary">{t("chat.quotaAccount")}</dt>
              <dd className="min-w-0 break-all text-right text-text-secondary">{quota?.account?.email ?? t("chat.quotaIdentityUnknown")}</dd>
            </div>
            <div className="flex items-start justify-between gap-3">
              <dt className="shrink-0 text-text-tertiary">{t("chat.quotaSubscriptionPlan")}</dt>
              <dd className="min-w-0 break-words text-right text-text-secondary">{quota?.account?.plan ?? t("chat.quotaIdentityUnknown")}</dd>
            </div>
          </dl>
        </div>
        <dl className="flex flex-col gap-3">
          {(["fiveHour", "sevenDay"] as const).map(name => {
            const window = quota?.windows[name];
            return <div key={name}>
              <div className="flex items-center justify-between gap-3 text-caption-1-regular text-text-secondary">
                <dt>{t(name === "fiveHour" ? "chat.quotaFiveHour" : "chat.quotaSevenDay")}</dt>
                <dd>{percentage(window?.usedPercentage)}</dd>
              </div>
              <p className="mt-0.5 text-caption-1-regular text-text-tertiary">
                {window?.resetsAt === undefined ? t("chat.quotaResetUnknown") : <>
                  {t("chat.quotaResetAt", { time: new Date(window.resetsAt * 1000).toLocaleString(i18n.language) })}
                  {" · "}{t("chat.quotaResetCountdown", quotaResetCountdown(window.resetsAt, now))}
                </>}
              </p>
            </div>;
          })}
        </dl>
        <div className="flex flex-col gap-1 text-caption-1-regular text-text-tertiary" role="status">
          {stale && <p>{t("chat.quotaStale")}</p>}
          {(!quota || quota.status === "unavailable") && <p>{t(errorKey)}</p>}
          {validCollectedAt && <p>{t("chat.quotaUpdated", { time: new Date(collectedAt * 1000).toLocaleString(i18n.language) })}</p>}
        </div>
        <div className="flex items-center justify-between gap-2 border-t border-border-button-default pt-2">
          <span className="text-caption-1-regular text-text-tertiary">{t("chat.quotaProtected")}</span>
          <Button size="xs" disabled={loading} onClick={() => { void refresh(); }}>
            <ActionFeedbackIcon icon={RefreshCw} feedback={loading ? "running" : "idle"} spin iconClassName="size-3" />
            {t(loading ? "chat.quotaRefreshing" : "chat.quotaRefresh")}
          </Button>
        </div>
      </Dialog>
    </Popover>
  </DialogTrigger>;
}
