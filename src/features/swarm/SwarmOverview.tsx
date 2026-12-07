import { useMemo, useState } from "react";
import { useTranslation } from "react-i18next";
import ChevronRight from "lucide-react/dist/esm/icons/chevron-right";
import AlertTriangle from "lucide-react/dist/esm/icons/alert-triangle";
import { Collapsible } from "@/components/application/collapsible/collapsible";
import { cx } from "@/utils/cx";
import type { SwarmMemberSnapshot, SwarmPlan, SwarmSummary } from "@/lib/ipc";
import { SwarmMemberStatusIcon } from "./presentation";

export function SwarmOverview({
  plan,
  members,
  summary,
  selectedMember,
  onSelectMember,
}: {
  plan: SwarmPlan;
  members: SwarmMemberSnapshot[];
  summary: SwarmSummary;
  selectedMember: string | null;
  onSelectMember: (name: string) => void;
}) {
  const { t } = useTranslation();
  const [expanded, setExpanded] = useState(true);

  const memberMap = useMemo(() => {
    const map = new Map<string, SwarmMemberSnapshot>();
    for (const m of members) map.set(m.name, m);
    return map;
  }, [members]);

  const threadCount = plan.threads.length;
  const threadGridClass =
    threadCount <= 1
      ? "grid grid-cols-1 gap-2"
      : threadCount === 2
        ? "grid grid-cols-1 gap-2 sm:grid-cols-2"
        : "grid grid-cols-1 gap-2 sm:grid-cols-2 lg:grid-cols-3";

  return (
    <section
      data-testid="swarm-overview"
      className="shrink-0 rounded-2lg border border-separator-border bg-background-secondary-default/70"
    >
      <button
        type="button"
        aria-expanded={expanded}
        onClick={() => setExpanded((v) => !v)}
        className="flex w-full cursor-pointer items-center gap-2 px-3 py-2 text-left transition-colors duration-150 hover:bg-background-tertiary-default/50"
      >
        <ChevronRight
          aria-hidden
          className={cx(
            "size-3.5 shrink-0 text-foreground-icon-tertiary transition-transform duration-150 motion-reduce:transition-none",
            expanded && "rotate-90",
          )}
        />
        <span className="text-caption-1-medium text-text-secondary">
          {t("swarm.overviewHeading")}
        </span>
        {plan.goal?.title && (
          <span className="min-w-0 truncate text-body-2-medium text-text-primary">
            {plan.goal.title}
          </span>
        )}
        <div className="ml-auto flex shrink-0 items-center gap-2">
          {summary.stalled && (
            <span className="inline-flex items-center gap-1 rounded-md border border-amber-500/30 bg-amber-500/10 px-1.5 py-0.5 text-caption-2-medium text-text-warning-primary">
              <AlertTriangle aria-hidden className="size-3" />
              {t("swarm.statusStalled")}
            </span>
          )}
          {summary.totalTasks > 0 && (
            <span className="rounded-md bg-background-tertiary-default px-1.5 py-0.5 text-caption-2-medium tabular-nums text-text-secondary">
              {t("swarm.overviewProgress", {
                done: summary.completedTasks,
                total: summary.totalTasks,
              })}
            </span>
          )}
        </div>
      </button>

      <Collapsible
        open={expanded}
        seconds={0.2}
        className="motion-reduce:transition-none!"
        innerClassName="overflow-clip"
      >
        <div
          aria-hidden={!expanded || undefined}
          {...(!expanded ? { inert: "" } : {})}
          className="flex flex-col gap-2 border-t border-separator-border px-3 py-2.5"
        >
          {plan.goal?.line && (
            <p className="text-caption-1-regular text-text-secondary">{plan.goal.line}</p>
          )}
          {plan.threads.length > 0 && (
            <div data-testid="swarm-overview-threads" className={threadGridClass}>
              {plan.threads.map((thread) => (
                <div
                  key={thread.id}
                  className={cx(
                    "flex gap-1.5 rounded-lg border border-separator-border bg-background-primary-default/80 px-3 py-2",
                    threadCount === 1
                      ? "flex-col sm:flex-row sm:items-center sm:justify-between sm:gap-4"
                      : "flex-col",
                  )}
                >
                  <div className="min-w-0 flex-1">
                    <div className="truncate text-caption-1-medium text-text-primary" title={thread.title}>
                      {thread.title}
                    </div>
                    {thread.goal && (
                      <p className="mt-0.5 line-clamp-2 text-caption-2-regular text-text-tertiary">
                        {thread.goal}
                      </p>
                    )}
                  </div>
                  {thread.tasks.length > 0 && (
                    <div
                      className={cx(
                        "flex flex-wrap gap-1.5",
                        threadCount === 1 ? "shrink-0 sm:justify-end" : "mt-auto pt-0.5",
                      )}
                    >
                      {thread.tasks.map((memberName) => {
                        const member = memberMap.get(memberName);
                        const activeFilter = selectedMember === memberName;
                        const isAux = Boolean(member?.isAuxiliaryRole);
                        return (
                          <button
                            key={memberName}
                            type="button"
                            onClick={() => onSelectMember(memberName)}
                            title={plan.tasks[memberName] ?? memberName}
                            className={cx(
                              "inline-flex cursor-pointer items-center gap-1 rounded border px-1.5 py-0.5 text-caption-2-medium transition-colors duration-150",
                              activeFilter
                                ? "border-border-brand-default bg-background-brand-secondary text-text-primary"
                                : isAux
                                  ? "border-separator-border/70 bg-background-secondary-default/50 text-text-tertiary hover:bg-background-tertiary-default hover:text-text-secondary"
                                  : "border-separator-border bg-background-secondary-default text-text-secondary hover:bg-background-tertiary-default hover:text-text-primary",
                            )}
                          >
                            <SwarmMemberStatusIcon member={member} size="sm" />
                            <span>@{memberName}</span>
                          </button>
                        );
                      })}
                    </div>
                  )}
                </div>
              ))}
            </div>
          )}
        </div>
      </Collapsible>
    </section>
  );
}
