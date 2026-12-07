import { useCallback, useMemo, useState } from "react";
import { useTranslation } from "react-i18next";
import { ModalShell, ConfirmDialog } from "@/components/dialogs";
import { Button } from "@/components/base/buttons/button";
import { useChatStore, sessionKey } from "@/features/chat/store";
import { errorText } from "@/lib/errors";
import { branchDeletionState, useLeaderStore } from "./store";
import {
  effectiveGroupAnchor,
  findExplicitGroupForSession,
  findExplicitGroupWithLeaderTree,
  groupHasActiveDelegation,
  useChatGroupStore,
  type ChatGroupIdentity,
} from "./chat-groups";
import { archivedBranchIds, isDirectChild, leaderGroupRoot, leaderGroupBranches, sameIdentity, type LeaderBranch, type LeaderIdentity } from "./types";
import RefreshCw from "lucide-react/dist/esm/icons/refresh-cw";
import { ActionFeedbackIcon, useActionFeedback } from "@/components/base/action-feedback";
import { useClaudeContextWindow } from "@/features/chat/components/use-claude-context-window";
import { effectiveBranchState, leaderContextInfo, leaderDeadlineInfo, leaderRenewSeconds } from "./branch-health";
import { cx } from "@/utils/cx";
import { useBranchUsage } from "./use-branch-usage";
import { CollaborationReturnBudget } from "./CollaborationReturnBudget";

export function LeaderManagementHost() {
  const parent = useLeaderStore((s) => s.managing);
  const deleting = useLeaderStore((s) => s.deletingBranch);
  return <>{parent && <LeaderManagement key={`${parent.engine}/${parent.sessionId}/${parent.workspacePath}`} parent={parent} />}{deleting && <BranchDeleteConfirmation parent={deleting.parent} branchId={deleting.branchId} />}</>;
}

function BranchDeleteConfirmation({ parent, branchId }: { parent: LeaderIdentity; branchId: string }) {
  const { t } = useTranslation();
  const snapshot = useLeaderStore((s) => s.snapshot);
  const busy = useLeaderStore((s) => s.busy);
  const error = useLeaderStore((s) => s.error);
  const chat = useChatStore();
  const { branches, available, active } = branchDeletionState(snapshot, branchId, chat);
  const branch = branches[0];
  const session = branch?.sessionId ? chat.sessions.find((candidate) => sameIdentity(candidate, {
    engine: branch.engine, sessionId: branch.sessionId!, workspacePath: branch.workspacePath,
  })) : undefined;
  const title = session?.customTitle || session?.title || branch?.title || branchId;
  const close = () => { if (!useLeaderStore.getState().busy) useLeaderStore.setState({ deletingBranch: null, error: null }); };
  const label = t(branches.length > 1 ? "leader.deleteSubtree" : "leader.deleteBranch");
  return <ModalShell label={label} onClose={close}>
    <h2 className="text-body-medium text-text-primary">{label}</h2>
    <p className="mt-3 text-body-2-medium text-text-secondary">{t("leader.deleteBranchConfirm", { title, count: branches.length })}</p>
    {(!available || active) && <p role="alert" className="mt-2 text-body-2-medium text-text-error">{t(active ? "leader.deleteBranchIdle" : "leader.deleteBranchUnavailable")}</p>}
    {error && <p role="alert" className="mt-2 text-body-2-medium text-text-error">{error}</p>}
    <div className="mt-4 flex justify-end gap-2">
      <Button variant="secondary" size="small" disabled={busy} onClick={close}>{t("common.cancel")}</Button>
      <Button variant="danger" size="small" disabled={busy || !available || active} onClick={() => { void useLeaderStore.getState().deleteBranch(parent, branchId, branches.map((b) => b.id)).catch(() => {}); }}>{label}</Button>
    </div>
  </ModalShell>;
}

function LeaderManagement({ parent }: { parent: LeaderIdentity }) {
  const { t } = useTranslation();
  const snapshot = useLeaderStore((s) => s.snapshot);
  const focusedBranchId = useLeaderStore((s) => s.focusedBranchId);
  const focusBranchCard = useCallback((el: HTMLDivElement | null) => {
    el?.focus({ preventScroll: true });
    el?.scrollIntoView?.({ block: "nearest" });
  }, []);
  const error = useLeaderStore((s) => s.error);
  const busy = useLeaderStore((s) => s.busy);
  const chatGroups = useChatGroupStore((s) => s.snapshot);
  const groupError = useChatGroupStore((s) => s.error);
  const groupBusy = useChatGroupStore((s) => s.busy);
  const [ttlMinutes, setTtlMinutes] = useState("");
  const [memberQuery, setMemberQuery] = useState("");
  const [confirmDelete, setConfirmDelete] = useState(false);
  const [localError, setLocalError] = useState<string | null>(null);
  const sessions = useChatStore((s) => s.sessions);
  const bySession = useChatStore((s) => s.bySession);
  const archivedSessionKeys = useChatStore((s) => s.archivedSessionKeys);
  const refreshFeedback = useActionFeedback({ spin: true });
  const allBusy = busy || groupBusy;
  const children = snapshot.branches.filter((b) => isDirectChild(b, parent) && b.state !== "reclaimed");
  const usage = useBranchUsage(children, bySession);
  const claudeContext = useClaudeContextWindow(children.some((branch) => branch.engine === "claude") ? "claude" : "");
  const ttlSeconds = leaderRenewSeconds(ttlMinutes);
  const groupRoot = leaderGroupRoot(snapshot, parent);
  const explicitGroup = findExplicitGroupWithLeaderTree(chatGroups, snapshot, parent);
  const groupAnchor = effectiveGroupAnchor(chatGroups, snapshot, parent);
  const isAnchor = groupAnchor.engine === parent.engine && groupAnchor.sessionId === parent.sessionId;
  const descendants = leaderGroupBranches(snapshot, groupRoot);
  const hasGroupScope = !!explicitGroup || descendants.length > 0;
  const activeDelegationBlocked = hasGroupScope && groupHasActiveDelegation(chatGroups, snapshot, parent);
  const archivedGroup = snapshot.archivedGroups?.find((group) => sameIdentity(group.root, groupRoot));
  const archivedChildren = archivedBranchIds(snapshot);
  const anchorTitleMeta = sessions.find((s) => s.engine === groupAnchor.engine && s.sessionId === groupAnchor.sessionId);
  const title = anchorTitleMeta?.customTitle || anchorTitleMeta?.title || explicitGroup?.title || archivedGroup?.title || groupAnchor.sessionId.slice(0, 8);
  const displayedError = localError ?? error ?? groupError;

  const attachedMembers = explicitGroup?.members ?? [];
  const attachedMemberKeys = useMemo(
    () => new Set([
      `${groupAnchor.engine}/${groupAnchor.sessionId}`,
      ...attachedMembers.map((m) => `${m.engine}/${m.sessionId}`),
      ...descendants.flatMap((b) => b.sessionId ? [`${b.engine}/${b.sessionId}`] : []),
    ]),
    [groupAnchor, attachedMembers, descendants],
  );
  const managedChildSessionKeys = useMemo(
    () => new Set(snapshot.branches.filter((b) => b.state !== "reclaimed" && b.sessionId).map((b) => `${b.engine}/${b.sessionId}`)),
    [snapshot.branches],
  );
  const eligiblePeers = useMemo(() => {
    const query = memberQuery.trim().toLocaleLowerCase();
    return sessions
      .filter((s) => {
        if (s.remote || s.auxiliaryKind) return false;
        if (!["claude", "codex", "agy", "cursor"].includes(s.engine)) return false;
        const key = `${s.engine}/${s.sessionId}`;
        if (attachedMemberKeys.has(key) || managedChildSessionKeys.has(key)) return false;
        if (findExplicitGroupForSession(chatGroups, s)) return false;
        if (archivedSessionKeys[sessionKey(s.engine, s.sessionId, s.workspacePath)]) return false;
        if (!query) return true;
        const text = `${s.customTitle ?? ""} ${s.title} ${s.sessionId} ${s.workspacePath}`.toLocaleLowerCase();
        return text.includes(query);
      })
      .slice(0, 8);
  }, [sessions, memberQuery, attachedMemberKeys, managedChildSessionKeys, chatGroups, archivedSessionKeys]);

  const hasActivity = descendants.some((b) => ["starting", "running", "waiting", "awaiting_cost_approval", "reclaiming"].includes(b.state))
    || [groupAnchor, ...attachedMembers, ...descendants.flatMap((b) => b.sessionId ? [{ engine: b.engine, sessionId: b.sessionId, workspacePath: b.workspacePath }] : [])].some((identity) => {
      const session = bySession[sessionKey(identity.engine, identity.sessionId, identity.workspacePath)];
      return session && (session.streaming || session.queue.length > 0 || session.messages.some((m) => m.question?.status === "pending" || m.grant?.status === "pending" || ["awaiting_review", "deferred", "submitting"].includes(m.planReview?.status ?? "")));
    });
  const close = () => { if (!useLeaderStore.getState().busy && !useChatGroupStore.getState().busy) useLeaderStore.setState({ managing: null, focusedBranchId: null }); };
  const act = (branch: LeaderBranch, action: "stop" | "renew") => {
    if (useLeaderStore.getState().busy || useChatGroupStore.getState().busy) return;
    setLocalError(null);
    if (action === "renew" && ttlSeconds === null) return;
    void useLeaderStore.getState().act(parent, branch.id, action, action === "renew" ? ttlSeconds ?? undefined : undefined)
      .catch((error) => setLocalError(errorText(error)));
  };
  const groupAction = (action: "archive" | "delete") => {
    if (useLeaderStore.getState().busy || useChatGroupStore.getState().busy) return;
    setLocalError(null);
    setConfirmDelete(false);
    if (action === "archive" && explicitGroup) {
      void useChatGroupStore.getState().archiveGroup(explicitGroup.id).then(close).catch((error) => setLocalError(errorText(error)));
      return;
    }
    void useLeaderStore.getState().groupAction(groupRoot, action).then(close).catch((error) => setLocalError(errorText(error)));
  };
  const openIdentity = (identity: Pick<ChatGroupIdentity, "engine" | "sessionId" | "workspacePath">) => {
    void useChatStore.getState().selectSession(identity.engine, identity.sessionId, identity.workspacePath);
    close();
  };
  const open = (branch: LeaderBranch) => {
    if (!branch.sessionId) return;
    openIdentity({ engine: branch.engine, sessionId: branch.sessionId, workspacePath: branch.workspacePath });
  };
  const switchAnchor = (newAnchor: ChatGroupIdentity) => {
    if (useLeaderStore.getState().busy || useChatGroupStore.getState().busy) return;
    setLocalError(null);
    void useChatGroupStore.getState().setAnchor({
      groupId: explicitGroup?.id,
      currentAnchor: groupAnchor,
      newAnchor,
    }).then(() => {
      useLeaderStore.setState({ managing: newAnchor, focusedBranchId: null });
    }).catch((error) => setLocalError(errorText(error)));
  };
  const addPeer = (member: ChatGroupIdentity) => {
    if (useLeaderStore.getState().busy || useChatGroupStore.getState().busy) return;
    setLocalError(null);
    void useChatGroupStore.getState().addMember({
      groupId: explicitGroup?.id,
      anchor: explicitGroup ? undefined : groupAnchor,
      member,
    }).catch((error) => setLocalError(errorText(error)));
  };
  const removePeer = (member: ChatGroupIdentity) => {
    if (!explicitGroup || useLeaderStore.getState().busy || useChatGroupStore.getState().busy) return;
    setLocalError(null);
    void useChatGroupStore.getState().removeMember(explicitGroup.id, member).catch((error) => setLocalError(errorText(error)));
  };
  const memberLabel = (m: ChatGroupIdentity) => {
    const s = sessions.find((item) => item.engine === m.engine && item.sessionId === m.sessionId);
    return s?.customTitle || s?.title || m.sessionId.slice(0, 8);
  };
  return <>
    <ModalShell label={t("leader.manage")} onClose={close} className="w-[min(640px,calc(100vw-32px))] max-h-[85vh] overflow-y-auto">
      <div className="flex flex-col gap-3">
        <h2 className="text-body-medium text-text-primary">{t("leader.manage")}</h2>
        <p className="break-all text-caption-1-medium text-text-tertiary">{parent.engine} / {parent.sessionId}</p>
        <p className="text-body-2-medium text-text-secondary">{t("leader.managementHint")}</p>
        {hasGroupScope && (isAnchor ? <div className="rounded-lg border border-border-button-default p-3">
          {archivedGroup?.deletionStarted
            ? <p role="alert" className="text-body-2-medium text-text-error">{t("leader.groupDeletionIncomplete")}</p>
            : <p className="text-body-2-medium text-text-secondary">{t("leader.groupArchiveHint", { count: descendants.length + attachedMembers.length })}</p>}
          {hasActivity && <p className="mt-1 text-caption-1-medium text-text-tertiary">{t("leader.groupArchiveIdle")}</p>}
          <div className="mt-3 flex flex-wrap gap-2">
            <Button variant="secondary" size="small" disabled={allBusy || hasActivity || archivedGroup?.deletionStarted === true} onClick={() => groupAction("archive")}>{t("leader.archiveGroup")}</Button>
            {descendants.length > 0 && <Button variant="danger" size="small" disabled={allBusy || hasActivity} onClick={() => setConfirmDelete(true)}>{t(archivedGroup?.deletionStarted ? "leader.retryDeleteGroup" : "leader.deleteGroup")}</Button>}
          </div>
        </div> : <div className="text-body-2-medium text-text-secondary">
          <p>{t("leader.rootOnly")}</p>
          <Button variant="secondary" size="small" disabled={allBusy} onClick={() => useLeaderStore.setState({ managing: groupAnchor, focusedBranchId: null, error: null })}>{t("leader.manageRoot")}</Button>
        </div>)}
        {displayedError && <p role="alert" className="text-body-2-medium text-text-error">{displayedError}</p>}
        {!archivedGroup && <div className="rounded-lg border border-border-button-default p-3">
          <div className="flex flex-wrap items-center justify-between gap-2">
            <span className="text-body-2-medium text-text-primary">{t("leader.addMember")}</span>
            <input
              type="search"
              data-testid="chat-group-member-search"
              value={memberQuery}
              onChange={(e) => setMemberQuery(e.target.value)}
              placeholder={t("leader.addMemberSearch")}
              aria-label={t("leader.addMemberSearch")}
              className="h-7 w-56 rounded border border-border-button-default bg-background-primary-default px-2 text-caption-1-regular text-text-primary outline-none focus:border-border-brand"
            />
          </div>
          {eligiblePeers.length === 0
            ? <p className="mt-2 text-caption-1-medium text-text-tertiary">{t("leader.addMemberEmpty")}</p>
            : <div className="mt-2 flex max-h-40 flex-col gap-1.5 overflow-y-auto">
              {eligiblePeers.map((s) => (
                <div key={`${s.engine}/${s.sessionId}`} className="flex items-center justify-between gap-2 rounded border border-separator-border px-2 py-1">
                  <div className="min-w-0 flex-1">
                    <p className="truncate text-body-2-medium text-text-primary" title={s.customTitle || s.title}>{s.customTitle || s.title || s.sessionId.slice(0, 8)}</p>
                    <p className="truncate text-caption-1-medium text-text-tertiary">{s.engine} · {s.sessionId.slice(0, 8)}</p>
                  </div>
                  <Button
                    variant="secondary"
                    size="small"
                    data-testid={`chat-group-add-${s.engine}-${s.sessionId}`}
                    disabled={allBusy}
                    onClick={() => addPeer({ engine: s.engine, sessionId: s.sessionId, workspacePath: s.workspacePath })}
                  >
                    {t("leader.addMember")}
                  </Button>
                </div>
              ))}
            </div>}
        </div>}
        {attachedMembers.length > 0 && <div className="rounded-lg border border-border-button-default p-3">
          <p className="text-body-2-medium text-text-primary">{t("leader.attachedMembers")}</p>
          <div className="mt-2 flex flex-col gap-2">
            {attachedMembers.map((member) => (
              <div key={`${member.engine}/${member.sessionId}`} data-chat-group-member={`${member.engine}/${member.sessionId}`} className="flex flex-wrap items-center justify-between gap-2 rounded border border-separator-border p-2">
                <div className="min-w-0 flex-1">
                  <p className="truncate text-body-2-medium text-text-primary">{memberLabel(member)}</p>
                  <p className="truncate text-caption-1-medium text-text-tertiary">{member.engine} · {member.sessionId.slice(0, 8)}</p>
                </div>
                <div className="flex flex-wrap gap-1.5">
                  <Button variant="secondary" size="small" disabled={allBusy} onClick={() => openIdentity(member)}>{t("leader.openChild")}</Button>
                  <Button
                    variant="secondary"
                    size="small"
                    disabled={allBusy || activeDelegationBlocked}
                    title={activeDelegationBlocked ? t("leader.setAnchorBlocked") : undefined}
                    onClick={() => switchAnchor(member)}
                  >
                    {t("leader.setAsAnchor")}
                  </Button>
                  <Button variant="secondary" size="small" disabled={allBusy} onClick={() => removePeer(member)}>{t("leader.removeMember")}</Button>
                </div>
              </div>
            ))}
          </div>
        </div>}
        <div>
          <label className="flex flex-wrap items-center gap-2 text-body-2-medium text-text-secondary">
            {t("leader.ttlMinutes")}
            <input type="number" min={1} max={1440} step={1} value={ttlMinutes} placeholder={t("leader.ttlDefault")} aria-invalid={ttlSeconds === null} onChange={(e) => setTtlMinutes(e.target.value)} className="w-24 rounded border border-border-button-default p-1" />
          </label>
          <p className="mt-1 text-caption-1-medium text-text-tertiary">{t("leader.ttlDefaultHint")}</p>
          {ttlSeconds === null && <p className="mt-1 text-caption-1-medium text-text-error">{t("leader.ttlRangeError")}</p>}
        </div>
        {!children.length && !attachedMembers.length && <p className="text-body-2-medium text-text-tertiary">{t(explicitGroup ? "leader.emptyGroupHint" : "leader.noChildren")}</p>}
        {children.map((branch) => {
          const deadline = leaderDeadlineInfo(branch);
          const state = effectiveBranchState(branch);
          const stopUnavailable = [branch.state, state].some((value) =>
            ["completed", "failed", "stopped", "handed_off", "reclaiming"].includes(value));
          const branchError = branch.delegation?.error || branch.error;
          const focused = branch.id === focusedBranchId;
          const openUnavailable = !branch.sessionId ? t("leader.openChildUnavailable") : undefined;
          const deletion = !branch.sessionId ? branchDeletionState(snapshot, branch.id) : null;
          // A separately archived child is retained history until restored.
          const archived = archivedChildren.has(branch.id);
          const session = branch.sessionId ? bySession[sessionKey(branch.engine, branch.sessionId, branch.workspacePath)] : undefined;
          const context = leaderContextInfo({ branch, sample: usage.sampleFor(branch), cachedUsage: session?.usage,
            model: session?.activeModel, claudeWindow: claudeContext.window, claudeConfigKnown: claudeContext.block !== "unavailable" });
          const isCurrentAnchor = !!branch.sessionId && groupAnchor.engine === branch.engine && groupAnchor.sessionId === branch.sessionId;
          return <div key={branch.id} data-leader-branch={branch.id} data-focused={focused || undefined}
            ref={focused ? focusBranchCard : undefined} tabIndex={focused ? -1 : undefined}
            className={cx("rounded-lg border p-3", focused ? "border-border-button-active ring-1 ring-border-button-active" : "border-border-button-default")}>
          <div className="flex items-center justify-between gap-2">
            <span className="min-w-0 truncate text-body-2-medium text-text-primary" title={branch.title}>{branch.title}</span>
            <span className="shrink-0 text-caption-1-medium text-text-secondary">{branch.engine} · {t(`leader.state.${state}`)}{archived ? ` · ${t("leader.archivedChild")}` : ""}</span>
          </div>
          {branch.handoffFrom && <p className="mt-1 text-caption-1-medium text-text-tertiary">{t("leader.handoffFrom", { id: branch.handoffFrom.branchId.slice(0, 8) })}</p>}
          {branch.handoffTo && <p className="mt-1 text-caption-1-medium text-text-tertiary">{t("leader.handoffTo", { id: branch.handoffTo.branchId.slice(0, 8) })}</p>}
          <p className="mt-1 text-caption-1-medium text-text-tertiary">
            {deadline.known ? t(deadline.expired ? "leader.expiredDeadline" : "leader.deadline", { time: new Date(branch.deadlineAt).toLocaleString() }) : t("leader.deadlineUnknown")}
          </p>
          <p className="mt-1 text-caption-1-medium text-text-tertiary">
            {t("leader.contextUsage", { tokens: context.tokens?.toLocaleString() ?? t("leader.unknown"), max: context.max?.toLocaleString() ?? t("leader.unknown"), percent: context.percent === undefined ? t("leader.unknown") : `${context.percent}%` })}
          </p>
          {context.source === "history" && <p className="mt-1 text-caption-1-medium text-text-tertiary">{t("leader.contextHistory", { time: new Date(context.fetchedAt!).toLocaleString() })}</p>}
          {usage.readFailedFor(branch) && <p className="mt-1 text-caption-1-medium text-text-error">{t("leader.contextReadFailed")}</p>}
          {context.suggestCompact && <p className="mt-2 text-body-2-medium text-text-secondary">{t("leader.compactSuggestion")}</p>}
          <CollaborationReturnBudget budget={snapshot.returnBudgets?.[branch.id]} />
          {branch.task && <p className="mt-2 whitespace-pre-wrap break-words text-body-2-medium text-text-secondary">{branch.task}</p>}
          {!branch.sessionId && <p className="mt-2 text-body-2-medium text-text-secondary">
            {t(state === "starting" || state === "awaiting_cost_approval" ? "leader.noSessionStartingDetail" : "leader.noSessionFailedDetail")}
          </p>}
          {branchError && <p role="alert" className="mt-2 whitespace-pre-wrap break-words text-body-2-medium text-text-error">{branchError}</p>}
          {branch.result && <details className="mt-2 text-body-2-medium text-text-secondary"><summary>{t("leader.result")}{branch.resultTruncated ? ` · ${t("leader.truncated")}` : ""}</summary><pre className="mt-2 whitespace-pre-wrap break-words font-sans">{branch.result}</pre></details>}
          <div className="mt-3 flex flex-wrap gap-2">
            <span className="inline-flex" title={openUnavailable}>
              <Button variant="secondary" size="small" title={openUnavailable} disabled={!branch.sessionId || allBusy || archived} onClick={() => open(branch)}>{t("leader.openChild")}</Button>
            </span>
            <Button variant="secondary" size="small" disabled={allBusy || archived || ["reclaiming", "handed_off"].includes(branch.state) || ttlSeconds === null} onClick={() => act(branch, "renew")}>{t("leader.renew")}</Button>
            <Button variant="secondary" size="small" disabled={allBusy || archived || stopUnavailable} onClick={() => act(branch, "stop")}>{t("leader.stop")}</Button>
            {deletion?.available && <Button variant="danger" size="small" disabled={allBusy || deletion.active}
              title={deletion.active ? t("leader.deleteBranchIdle") : undefined}
              onClick={() => useLeaderStore.setState({ deletingBranch: { parent, branchId: branch.id }, error: null })}
            >{t(deletion.branches.length > 1 ? "leader.deleteSubtree" : "leader.deleteBranch")}</Button>}
            {branch.sessionId && !archived && !isCurrentAnchor && <Button
              variant="secondary"
              size="small"
              disabled={allBusy || activeDelegationBlocked}
              title={activeDelegationBlocked ? t("leader.setAnchorBlocked") : undefined}
              onClick={() => switchAnchor({ engine: branch.engine, sessionId: branch.sessionId!, workspacePath: branch.workspacePath })}
            >{t("leader.setAsAnchor")}</Button>}
          </div>
        </div>; })}
        <div className="flex justify-end gap-2">
          <Button variant="secondary" size="small" disabled={allBusy || refreshFeedback.feedback === "running"} onClick={() => { setLocalError(null); void refreshFeedback.start(async () => { await Promise.all([useLeaderStore.getState().refresh(), useChatGroupStore.getState().refresh(), usage.refresh(), claudeContext.refresh()]); }, () => !!useLeaderStore.getState().error || !!useChatGroupStore.getState().error || usage.hasReadFailure()); }}>
            <ActionFeedbackIcon icon={RefreshCw} feedback={refreshFeedback.feedback} spin />{t("leader.refresh")}
          </Button>
          <Button variant="secondary" size="small" disabled={allBusy} onClick={close}>{t("common.close")}</Button>
        </div>
      </div>
    </ModalShell>
    {confirmDelete && <ConfirmDialog danger message={t("leader.deleteGroupConfirm", { title, count: descendants.length })} confirmLabel={t("leader.deleteGroup")} onCancel={() => setConfirmDelete(false)} onConfirm={() => groupAction("delete")} />}
  </>;
}
