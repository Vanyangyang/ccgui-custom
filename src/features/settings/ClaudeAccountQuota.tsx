import { useEffect, useMemo, useState } from "react";
import { useTranslation } from "react-i18next";
import { ipc, type ClaudeQuotaSnapshot } from "@/lib/ipc";
import { listenClaudeQuotaChanged } from "@/lib/events";
import {
  compactQuotaReset,
  quotaResetCountdown,
  validClaudeQuotaSnapshot,
} from "@/features/chat/claude-quota";
import { quotaReadFailed } from "@/features/chat/subscription-quota";
import { QuotaMeter } from "@/features/chat/components/quota-meter";
import { Badge } from "./CliChannelRow";

const EMPTY: ClaudeQuotaSnapshot = {
  status: "unavailable",
  windows: {},
  errorCode: "not_loaded",
};

function hasQuotaWindows(snapshot: ClaudeQuotaSnapshot): boolean {
  return Object.values(snapshot.windows).some(
    (window) => window !== undefined && Number.isFinite(window.usedPercentage),
  );
}

// 【对话额度】空结果不盖掉同账号已显示的窗口；账号、渠道或认证变更立即切换为新结果。
function keepUntilNextQuota(
  previous: ClaudeQuotaSnapshot | undefined,
  next: ClaudeQuotaSnapshot,
): ClaudeQuotaSnapshot {
  if (!previous) return next;
  if (next.errorCode && /auth|provider|custom_channel|^not_loaded$/.test(next.errorCode)) {
    return next;
  }
  if (hasQuotaWindows(next)) return next;
  if (hasQuotaWindows(previous)) return previous;
  return next;
}

/**
 * 批量只读加载设置页各个 Claude 账号的本地对话额度缓存。
 * 严格遵守合规边界：仅以 cacheOnly=true, force=false 读取既有本地缓存，
 * 不启动 CLI 子进程、不发起网络请求、不读取凭据正文。
 */
export function useClaudeAccountQuotas(
  accountIds: readonly string[],
  enabled: boolean,
): { snapshots: Record<string, ClaudeQuotaSnapshot>; now: number } {
  const idsKey = JSON.stringify(accountIds);
  const stableIds = useMemo<string[]>(() => JSON.parse(idsKey), [idsKey]);
  const [snapshots, setSnapshots] = useState<Record<string, ClaudeQuotaSnapshot>>({});
  const [now, setNow] = useState(() => Date.now() / 1000);

  useEffect(() => {
    if (!enabled || !stableIds.length || typeof ipc.claudeQuotaRead !== "function") {
      setSnapshots({});
      return;
    }

    let disposed = false;
    let subscribed = false;
    let inFlight = false;
    let queued = false;
    let revision = 0;
    let unlisten: (() => void) | undefined;

    setSnapshots((previous) => {
      const next: Record<string, ClaudeQuotaSnapshot> = {};
      for (const id of stableIds) {
        if (previous[id]) next[id] = previous[id];
      }
      return next;
    });

    const readAll = async (): Promise<void> => {
      if (disposed || !subscribed) return;
      if (inFlight) {
        queued = true;
        return;
      }
      inFlight = true;
      const ticket = ++revision;
      try {
        const results = await Promise.all(
          stableIds.map(async (providerId) => {
            try {
              const snapshot = await ipc.claudeQuotaRead({
                cacheOnly: true,
                force: false,
                providerId,
              });
              return { providerId, ok: true as const, snapshot };
            } catch {
              return { providerId, ok: false as const };
            }
          }),
        );
        if (disposed || ticket !== revision) return;
        setNow(Date.now() / 1000);
        setSnapshots((previous) => {
          const next: Record<string, ClaudeQuotaSnapshot> = {};
          for (const item of results) {
            if (item.ok) {
              next[item.providerId] = keepUntilNextQuota(previous[item.providerId], item.snapshot);
            } else {
              next[item.providerId] = quotaReadFailed(previous[item.providerId] ?? EMPTY, EMPTY);
            }
          }
          return next;
        });
      } finally {
        inFlight = false;
        if (!disposed && queued) {
          queued = false;
          void readAll();
        }
      }
    };

    const refreshCache = () => {
      if (disposed) return;
      setNow(Date.now() / 1000);
      void readAll();
    };
    const refreshVisibleCache = () => {
      if (!disposed && document.visibilityState !== "hidden") refreshCache();
    };

    if (typeof listenClaudeQuotaChanged === "function") {
      void listenClaudeQuotaChanged(refreshCache)
        .then((stop) => {
          if (disposed) {
            stop();
            return;
          }
          unlisten = stop;
          subscribed = true;
          refreshCache();
        })
        .catch(() => {
          if (!disposed) {
            subscribed = true;
            refreshCache();
          }
        });
    } else {
      subscribed = true;
      refreshCache();
    }

    window.addEventListener("focus", refreshCache);
    document.addEventListener("visibilitychange", refreshVisibleCache);
    const timer = window.setInterval(refreshCache, 60_000);
    return () => {
      disposed = true;
      unlisten?.();
      window.removeEventListener("focus", refreshCache);
      document.removeEventListener("visibilitychange", refreshVisibleCache);
      window.clearInterval(timer);
    };
  }, [enabled, idsKey, stableIds]);

  // 任一账号的重置时间到达时及时刷新倒计时展示，不再显示已过期的倒计时。
  const nextDeadline = useMemo(() => {
    const deadlines: number[] = [];
    for (const snapshot of Object.values(snapshots)) {
      for (const window of Object.values(snapshot.windows)) {
        if (window?.resetsAt !== undefined && Number.isFinite(window.resetsAt) && window.resetsAt > now) {
          deadlines.push(window.resetsAt);
        }
      }
    }
    return deadlines.length ? Math.min(...deadlines) : undefined;
  }, [snapshots, now]);

  useEffect(() => {
    if (nextDeadline === undefined) return;
    const timer = window.setTimeout(
      () => setNow(Date.now() / 1000),
      Math.max(1, nextDeadline * 1000 - Date.now()),
    );
    return () => window.clearTimeout(timer);
  }, [nextDeadline]);

  return { snapshots, now };
}

export function ClaudeAccountQuota({
  snapshot,
  now,
}: {
  snapshot?: ClaudeQuotaSnapshot;
  now: number;
}) {
  const { t, i18n } = useTranslation();
  if (!snapshot) return null;
  const quota = validClaudeQuotaSnapshot(snapshot, now);
  const hasWindows =
    quota.status !== "unavailable" &&
    (quota.windows.fiveHour !== undefined || quota.windows.sevenDay !== undefined);

  const percentage = (used: number | undefined) =>
    used === undefined
      ? "—"
      : `${new Intl.NumberFormat(i18n.language, { maximumFractionDigits: 2 }).format(100 - used)}%`;

  if (!hasWindows) {
    const error = quota.errorCode;
    const authUnavailable = Boolean(error && /auth|provider|custom_channel/.test(error));
    return (
      <div className="rounded-lg border border-border-button-default/60 bg-background-primary-default/50 px-3 py-2 text-caption-1-regular text-text-tertiary">
        <p>{t(authUnavailable ? "chat.quotaAuthUnavailable" : "settings.claudeProfileQuotaEmpty")}</p>
      </div>
    );
  }

  const collectedAt = quota.collectedAt;
  const validCollectedAt =
    collectedAt !== undefined &&
    Number.isFinite(collectedAt) &&
    collectedAt > 0 &&
    collectedAt <= now &&
    Number.isFinite(new Date(collectedAt * 1000).getTime());
  const plan = quota.account?.plan;
  const email = quota.account?.email;

  return (
    <div className="flex flex-col gap-2.5 rounded-lg border border-border-button-default/60 bg-background-primary-default/50 p-3">
      {(plan || email) && (
        <div className="flex flex-wrap items-center gap-2 text-caption-1-regular">
          {plan && <Badge>{plan}</Badge>}
          {email && <span className="break-all text-text-secondary">{email}</span>}
        </div>
      )}
      <dl className="grid grid-cols-1 gap-3 sm:grid-cols-2">
        {(["fiveHour", "sevenDay"] as const).map((name) => {
          const window = quota.windows[name];
          const resetDate = window?.resetsAt !== undefined ? new Date(window.resetsAt * 1000) : undefined;
          const resetCompact =
            window?.resetsAt !== undefined && window.resetsAt > now
              ? compactQuotaReset(window.resetsAt, name, i18n.language, now) ??
                resetDate?.toLocaleString(i18n.language)
              : undefined;
          return (
            <div key={name} className="flex flex-col gap-1">
              <div className="flex items-center justify-between gap-2 text-caption-1-regular text-text-secondary">
                <dt>{t(name === "fiveHour" ? "chat.quotaFiveHourRemaining" : "chat.quotaSevenDayRemaining")}</dt>
                <dd className="tabular-nums text-text-primary">{percentage(window?.usedPercentage)}</dd>
              </div>
              <QuotaMeter usedPercentage={window?.usedPercentage} remaining />
              <p className="text-caption-1-regular text-text-tertiary">
                {window?.resetsAt !== undefined && window.resetsAt > now && resetDate && resetCompact ? (
                  <>
                    <time
                      dateTime={resetDate.toISOString()}
                      title={t("chat.quotaResetAt", { time: resetDate.toLocaleString(i18n.language) })}
                    >
                      {t("chat.quotaResetAt", { time: resetCompact })}
                    </time>
                    {" · "}
                    {t("chat.quotaResetCountdown", quotaResetCountdown(window.resetsAt, now))}
                  </>
                ) : window?.resetsAt === undefined ? (
                  t("chat.quotaResetUnknown")
                ) : null}
              </p>
            </div>
          );
        })}
      </dl>
      {validCollectedAt && collectedAt !== undefined && (
        <p className="text-caption-1-regular text-text-tertiary">
          {t("chat.quotaUpdated", { time: new Date(collectedAt * 1000).toLocaleString(i18n.language) })}
        </p>
      )}
    </div>
  );
}
