import { memo, useEffect, useMemo } from "react";
import { useTranslation } from "react-i18next";
import Network from "lucide-react/dist/esm/icons/network";
import { Button } from "@/components/base/buttons/button";
import { BreathingDot } from "@/features/chat/components/RunStatusStrip";
import { shortcutActions, resolveShortcut } from "@/features/shortcuts/actions";
import { formatShortcutForPlatform } from "@/features/shortcuts/shortcuts";
import { useShortcutsStore } from "@/features/shortcuts/store";
import { useSwarmBoardStore, useSwarmSnapshotCache } from "./store";

/**
 * Interactive action card rendered right beneath AGY coordinator messages that
 * emit `Run /swarm board (default shortcut alt+s) to open the live board.`.
 * Leaves the stored/copied Markdown untouched while making the CLI cue directly
 * clickable inside CC GUI.
 */
export const SwarmMessageBanner = memo(function SwarmMessageBanner({
  sessionId,
  workspacePath,
}: {
  sessionId: string | null;
  workspacePath: string;
}) {
  const { t } = useTranslation();
  const openBoard = useSwarmBoardStore((s) => s.openBoard);
  const cached = useSwarmSnapshotCache((s) =>
    sessionId ? s.bySessionId[sessionId] : undefined,
  );
  const refresh = useSwarmSnapshotCache((s) => s.refresh);
  const shortcutValues = useShortcutsStore((s) => s.values);

  useEffect(() => {
    if (!sessionId) return;
    if (cached && Date.now() - cached.fetchedAt < 10_000) return;
    void refresh(sessionId).catch(() => undefined);
  }, [sessionId, cached, refresh]);

  const shortcutLabel = useMemo(() => {
    const action = shortcutActions.find((a) => a.id === "openSwarmBoard");
    const raw = action ? resolveShortcut(action, shortcutValues) : "alt+s";
    return formatShortcutForPlatform(raw ?? "alt+s");
  }, [shortcutValues]);

  const snapshot = cached?.snapshot ?? null;
  const statusLine = snapshot
    ? snapshot.summary.isActive
      ? t("swarm.bannerActive", {
          active: snapshot.summary.activeWorkers,
          posts: snapshot.summary.postCount,
        })
      : snapshot.summary.isDone
        ? t("swarm.bannerDone", { posts: snapshot.summary.postCount })
        : t("swarm.bannerWaiting", {
            waiting: snapshot.summary.waitingWorkers,
            posts: snapshot.summary.postCount,
          })
    : t("swarm.bannerHint");

  return (
    <div
      data-testid="swarm-message-banner"
      className="mt-2 flex flex-wrap items-center gap-2 rounded-xl border border-separator-border bg-background-secondary-default/70 px-3 py-2"
    >
      <div className="flex min-w-0 flex-1 items-center gap-2">
        {snapshot?.summary.isActive ? (
          <BreathingDot active={true} />
        ) : (
          <Network aria-hidden className="size-4 shrink-0 text-foreground-icon-secondary" />
        )}
        <div className="flex min-w-0 flex-col">
          <span className="truncate text-caption-1-medium text-text-primary">
            {snapshot ? snapshot.title : t("swarm.boardTitle")}
          </span>
          <span className="truncate text-caption-2-regular text-text-secondary">
            {statusLine}
          </span>
        </div>
      </div>
      <Button
        variant="secondary"
        size="xs"
        leadingIcon={Network}
        onClick={() =>
          openBoard({
            sessionId,
            workspacePath,
            engine: "agy",
          })
        }
      >
        {t("swarm.openBoardWithShortcut", { shortcut: shortcutLabel })}
      </Button>
    </div>
  );
});
