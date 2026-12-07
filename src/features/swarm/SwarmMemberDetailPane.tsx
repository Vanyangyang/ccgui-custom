import { useEffect, useState } from "react";
import { useTranslation } from "react-i18next";
import ArrowLeft from "lucide-react/dist/esm/icons/arrow-left";
import ExternalLink from "lucide-react/dist/esm/icons/external-link";
import Wrench from "lucide-react/dist/esm/icons/wrench";
import MessageSquare from "lucide-react/dist/esm/icons/message-square";
import AlertCircle from "lucide-react/dist/esm/icons/alert-circle";
import Bell from "lucide-react/dist/esm/icons/bell";
import { Button } from "@/components/base/buttons/button";
import { CenteredSpinner, EmptyState } from "@/components/base/empty-state";
import { BreathingDot } from "@/features/chat/components/RunStatusStrip";
import { ipc, type SwarmMemberDetail, type SwarmMemberSnapshot } from "@/lib/ipc";
import { cx } from "@/utils/cx";
import { getMemberStateLabelKey } from "./presentation";

function stepKindIcon(kind: string) {
  switch (kind) {
    case "tool":
      return <Wrench aria-hidden className="size-3.5 shrink-0 text-foreground-icon-tertiary" />;
    case "error":
      return <AlertCircle aria-hidden className="size-3.5 shrink-0 text-text-error-primary" />;
    case "system":
      return <Bell aria-hidden className="size-3.5 shrink-0 text-text-warning-primary" />;
    default:
      return <MessageSquare aria-hidden className="size-3.5 shrink-0 text-foreground-icon-secondary" />;
  }
}

function formatStepClock(raw: string | null): string | null {
  if (!raw) return null;
  const parsed = new Date(raw);
  if (Number.isNaN(parsed.getTime())) return null;
  return `${String(parsed.getHours()).padStart(2, "0")}:${String(parsed.getMinutes()).padStart(2, "0")}:${String(parsed.getSeconds()).padStart(2, "0")}`;
}

export function SwarmMemberDetailPane({
  sessionId,
  member,
  canOpenConversation,
  onOpenConversation,
  onBack,
}: {
  sessionId: string;
  member: SwarmMemberSnapshot;
  canOpenConversation: boolean;
  onOpenConversation?: () => void;
  onBack: () => void;
}) {
  const { t } = useTranslation();
  const [detail, setDetail] = useState<SwarmMemberDetail | null>(null);
  const [loading, setLoading] = useState(true);
  const [error, setError] = useState<string | null>(null);

  useEffect(() => {
    let cancelled = false;
    const load = async (initial: boolean) => {
      if (initial) setLoading(true);
      try {
        const res = await ipc.agySwarmMemberTranscript(sessionId, member.conversationId, 60);
        if (!cancelled) {
          setDetail(res);
          setError(null);
        }
      } catch (err: unknown) {
        if (!cancelled) {
          setError(err instanceof Error ? err.message : String(err));
        }
      } finally {
        if (!cancelled && initial) setLoading(false);
      }
    };
    void load(true);
    const intervalMs = member.state === "working" ? 2000 : 6000;
    const timer = window.setInterval(() => void load(false), intervalMs);
    return () => {
      cancelled = true;
      window.clearInterval(timer);
    };
  }, [sessionId, member.conversationId, member.state]);

  const stateLabel = t(`swarm.memberState.${getMemberStateLabelKey(member)}`, {
    defaultValue: member.state,
  });

  return (
    <div data-testid="swarm-member-detail" className="flex min-h-0 flex-1 flex-col">
      <div className="flex shrink-0 items-center gap-2 border-b border-separator-border px-3 py-2">
        <Button variant="secondary" size="xs" leadingIcon={ArrowLeft} onClick={onBack}>
          {t("swarm.memberDetailBack")}
        </Button>
        <div className="flex min-w-0 flex-1 items-center gap-2">
          {member.state === "working" && <BreathingDot active={true} />}
          <span className="truncate font-mono text-body-2-medium text-text-primary">
            @{member.name}
          </span>
          <span className="shrink-0 rounded border border-separator-border bg-background-secondary-default px-1.5 py-0.5 text-caption-2-medium text-text-secondary">
            {stateLabel}
          </span>
          {member.model && (
            <span className="hidden truncate font-mono text-caption-2-regular text-text-tertiary sm:inline">
              {member.modelDisplayName ?? member.model}
            </span>
          )}
        </div>
        {detail && detail.totalStepsSeen > 0 && (
          <span className="shrink-0 text-caption-2-regular tabular-nums text-text-tertiary">
            {t("swarm.memberDetailStepsCount", { count: detail.totalStepsSeen })}
          </span>
        )}
        {canOpenConversation && onOpenConversation && (
          <Button
            variant="secondary"
            size="xs"
            leadingIcon={ExternalLink}
            onClick={onOpenConversation}
          >
            {t("swarm.openConversation")}
          </Button>
        )}
      </div>

      {member.taskSummary && (
        <div className="shrink-0 border-b border-separator-border bg-background-secondary-default/50 px-3 py-2 text-caption-1-regular text-text-secondary">
          {member.taskSummary}
        </div>
      )}

      <div className="min-h-0 flex-1 overflow-y-auto p-3">
        {loading && !detail ? (
          <CenteredSpinner className="py-10" />
        ) : error ? (
          <p role="alert" className="text-body-2-regular text-text-error-primary">
            {error}
          </p>
        ) : !detail || detail.steps.length === 0 ? (
          <EmptyState className="py-10">
            <p className="text-body-2-regular text-text-tertiary">
              {t("swarm.memberDetailEmpty")}
            </p>
          </EmptyState>
        ) : (
          <ol className="flex flex-col gap-1.5">
            {detail.steps.map((step, idx) => {
              const clock = formatStepClock(step.createdAt);
              return (
                <li
                  key={`${step.stepIndex ?? idx}-${step.kind}`}
                  className={cx(
                    "flex items-start gap-2 rounded-lg border px-2.5 py-2 text-caption-1-regular",
                    step.kind === "error"
                      ? "border-red-500/25 bg-red-500/10 text-text-error-primary"
                      : "border-separator-border bg-background-secondary-default/50 text-text-primary",
                  )}
                >
                  <div className="mt-0.5">{stepKindIcon(step.kind)}</div>
                  <div className="min-w-0 flex-1">
                    <div className="break-words whitespace-pre-wrap">{step.summary}</div>
                    {step.tools.length > 1 && (
                      <div className="mt-1 flex flex-wrap gap-1">
                        {step.tools.map((tool, tIdx) => (
                          <span
                            key={`${tool}-${tIdx}`}
                            className="rounded bg-background-tertiary-default px-1.5 py-0.5 font-mono text-[11px] text-text-secondary"
                          >
                            {tool}
                          </span>
                        ))}
                      </div>
                    )}
                  </div>
                  <div className="flex shrink-0 flex-col items-end gap-0.5 text-caption-2-regular tabular-nums text-text-tertiary">
                    {step.stepIndex !== null && <span>#{step.stepIndex}</span>}
                    {clock && <span>{clock}</span>}
                  </div>
                </li>
              );
            })}
          </ol>
        )}
      </div>
    </div>
  );
}
