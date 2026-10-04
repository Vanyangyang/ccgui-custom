import { useState } from "react";
import { useTranslation } from "react-i18next";
import { ModalShell, ConfirmDialog } from "@/components/dialogs";
import { Button } from "@/components/base/buttons/button";
import { useChatStore, sessionKey } from "@/features/chat/store";
import { isWeb } from "@/lib/transport";
import { errorText } from "@/lib/errors";
import { useLeaderStore } from "./store";
import { isDirectChild, leaderGroupRoot, leaderGroupBranches, sameIdentity, type LeaderBranch, type LeaderIdentity } from "./types";
import RefreshCw from "lucide-react/dist/esm/icons/refresh-cw";
import { ActionFeedbackIcon, useActionFeedback } from "@/components/base/action-feedback";

export function LeaderManagementHost() {
  const parent = useLeaderStore((s) => s.managing);
  return parent ? <LeaderManagement key={`${parent.engine}/${parent.sessionId}/${parent.workspacePath}`} parent={parent} /> : null;
}

function LeaderManagement({ parent }: { parent: LeaderIdentity }) {
  const { t } = useTranslation();
  const snapshot = useLeaderStore((s) => s.snapshot);
  const error = useLeaderStore((s) => s.error);
  const busy = useLeaderStore((s) => s.busy);
  const [ttlMinutes, setTtlMinutes] = useState(30);
  const [confirmDelete, setConfirmDelete] = useState(false);
  const [localError, setLocalError] = useState<string | null>(null);
  const sessions = useChatStore((s) => s.sessions);
  const bySession = useChatStore((s) => s.bySession);
  const refreshFeedback = useActionFeedback({ spin: true });
  const children = snapshot.branches.filter((b) => isDirectChild(b, parent) && b.state !== "reclaimed");
  const groupRoot = leaderGroupRoot(snapshot, parent);
  const isRoot = sameIdentity(groupRoot, parent);
  const descendants = leaderGroupBranches(snapshot, groupRoot);
  const archivedGroup = snapshot.archivedGroups?.find((group) => sameIdentity(group.root, groupRoot));
  const groupTitle = sessions.find((s) => s.engine === groupRoot.engine && s.sessionId === groupRoot.sessionId && s.workspacePath === groupRoot.workspacePath);
  const title = groupTitle?.customTitle || groupTitle?.title || archivedGroup?.title || groupRoot.sessionId.slice(0, 8);
  const displayedError = localError ?? error;
  const hasActivity = descendants.some((b) => ["starting", "running", "waiting", "reclaiming"].includes(b.state))
    || [groupRoot, ...descendants.flatMap((b) => b.sessionId ? [{ engine: b.engine, sessionId: b.sessionId, workspacePath: b.workspacePath }] : [])].some((identity) => {
      const session = bySession[sessionKey(identity.engine, identity.sessionId, identity.workspacePath)];
      return session && (session.streaming || session.queue.length > 0 || session.messages.some((m) => m.question?.status === "pending" || m.grant?.status === "pending" || ["awaiting_review", "deferred", "submitting"].includes(m.planReview?.status ?? "")));
    });
  const close = () => { if (!busy) useLeaderStore.setState({ managing: null }); };
  const act = (branch: LeaderBranch, action: "stop" | "renew") => {
    if (useLeaderStore.getState().busy) return;
    setLocalError(null);
    void useLeaderStore.getState().act(parent, branch.id, action, action === "renew" ? ttlMinutes * 60 : undefined)
      .catch((error) => setLocalError(errorText(error)));
  };
  const groupAction = (action: "archive" | "delete") => {
    if (useLeaderStore.getState().busy) return;
    setLocalError(null);
    setConfirmDelete(false);
    void useLeaderStore.getState().groupAction(groupRoot, action).then(close).catch((error) => setLocalError(errorText(error)));
  };
  const open = (branch: LeaderBranch) => {
    if (!branch.sessionId) return;
    void useChatStore.getState().selectSession(branch.engine, branch.sessionId, branch.workspacePath);
    close();
  };
  return <>
    <ModalShell label={t("leader.manage")} onClose={close} className="w-[min(640px,calc(100vw-32px))] max-h-[85vh] overflow-y-auto">
      <div className="flex flex-col gap-3">
        <h2 className="text-body-medium text-text-primary">{t("leader.manage")}</h2>
        <p className="break-all text-caption-1-medium text-text-tertiary">{parent.engine} / {parent.sessionId}</p>
        <p className="text-body-2-medium text-text-secondary">{t("leader.managementHint")}</p>
        {isRoot ? <div className="rounded-lg border border-border-button-default p-3">
          {archivedGroup?.deletionStarted
            ? <p role="alert" className="text-body-2-medium text-text-error">{t("leader.groupDeletionIncomplete")}</p>
            : <p className="text-body-2-medium text-text-secondary">{t("leader.groupArchiveHint", { count: descendants.length })}</p>}
          {hasActivity && <p className="mt-1 text-caption-1-medium text-text-tertiary">{t("leader.groupArchiveIdle")}</p>}
          {!isWeb && <div className="mt-3 flex flex-wrap gap-2">
            <Button variant="secondary" size="small" disabled={busy || hasActivity || archivedGroup?.deletionStarted === true} onClick={() => groupAction("archive")}>{t("leader.archiveGroup")}</Button>
            <Button variant="danger" size="small" disabled={busy || hasActivity} onClick={() => setConfirmDelete(true)}>{t(archivedGroup?.deletionStarted ? "leader.retryDeleteGroup" : "leader.deleteGroup")}</Button>
          </div>}
        </div> : <div className="text-body-2-medium text-text-secondary">
          <p>{t("leader.rootOnly")}</p>
          <Button variant="secondary" size="small" disabled={busy} onClick={() => useLeaderStore.setState({ managing: groupRoot, error: null })}>{t("leader.manageRoot")}</Button>
        </div>}
        {displayedError && <p role="alert" className="text-body-2-medium text-text-error">{displayedError}</p>}
        {!isWeb && <label className="flex items-center gap-2 text-body-2-medium text-text-secondary">
          {t("leader.ttlMinutes")}
          <input type="number" min={1} max={1440} value={ttlMinutes} onChange={(e) => setTtlMinutes(Math.max(1, Math.min(1440, Number(e.target.value) || 30)))} className="w-20 rounded border border-border-button-default p-1" />
        </label>}
        {!children.length && <p className="text-body-2-medium text-text-tertiary">{t("leader.noChildren")}</p>}
        {children.map((branch) => <div key={branch.id} className="rounded-lg border border-border-button-default p-3">
          <div className="flex items-center justify-between gap-2">
            <span className="min-w-0 truncate text-body-2-medium text-text-primary" title={branch.title}>{branch.title}</span>
            <span className="shrink-0 text-caption-1-medium text-text-secondary">{branch.engine} · {t(`leader.state.${branch.state}`)}</span>
          </div>
          <p className="mt-1 text-caption-1-medium text-text-tertiary">{branch.expired ? t("leader.needsCheck") : t("leader.deadline", { time: new Date(branch.deadlineAt).toLocaleString() })}</p>
          {branch.task && <p className="mt-2 whitespace-pre-wrap break-words text-body-2-medium text-text-secondary">{branch.task}</p>}
          {branch.error && <p role="alert" className="mt-2 whitespace-pre-wrap text-body-2-medium text-text-error">{branch.error}</p>}
          {branch.result && <details className="mt-2 text-body-2-medium text-text-secondary"><summary>{t("leader.result")}{branch.resultTruncated ? ` · ${t("leader.truncated")}` : ""}</summary><pre className="mt-2 whitespace-pre-wrap break-words font-sans">{branch.result}</pre></details>}
          <div className="mt-3 flex flex-wrap gap-2">
            <Button variant="secondary" size="small" disabled={!branch.sessionId || busy} onClick={() => open(branch)}>{t("leader.openChild")}</Button>
            {!isWeb && <>
              <Button variant="secondary" size="small" disabled={busy || branch.state === "reclaiming"} onClick={() => act(branch, "renew")}>{t("leader.renew")}</Button>
              <Button variant="secondary" size="small" disabled={busy || ["completed", "failed", "stopped", "reclaiming"].includes(branch.state)} onClick={() => act(branch, "stop")}>{t("leader.stop")}</Button>
            </>}
          </div>
        </div>)}
        <div className="flex justify-end gap-2">
          <Button variant="secondary" size="small" disabled={busy || refreshFeedback.feedback === "running"} onClick={() => { setLocalError(null); void refreshFeedback.start(() => useLeaderStore.getState().refresh(), () => !!useLeaderStore.getState().error); }}>
            <ActionFeedbackIcon icon={RefreshCw} feedback={refreshFeedback.feedback} spin />{t("leader.refresh")}
          </Button>
          <Button variant="secondary" size="small" disabled={busy} onClick={close}>{t("common.close")}</Button>
        </div>
      </div>
    </ModalShell>
    {confirmDelete && <ConfirmDialog danger message={t("leader.deleteGroupConfirm", { title, count: descendants.length })} confirmLabel={t("leader.deleteGroup")} onCancel={() => setConfirmDelete(false)} onConfirm={() => groupAction("delete")} />}
  </>;
}
