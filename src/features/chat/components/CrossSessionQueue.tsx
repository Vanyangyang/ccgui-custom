import { useCallback, useMemo } from "react";
import { useTranslation } from "react-i18next";
import { useShallow } from "zustand/react/shallow";
import { MessageQueue } from "@/components/application/ai-chat/message-queue";
import { Button } from "@/components/base/buttons/button";
import { CrossSessionCostApproval } from "./CrossSessionCostApproval";
import { useChatStore, sessionKey, type ActiveSession, type QueuedMessage } from "../store";
import {
  cancelCrossSessionMessage,
  crossSessionParticipantKey,
  disposeCrossSessionInboxMessage,
  inboxRecordVersionKey,
  isCrossSessionInboxFloatingRecord,
  sendCrossSessionMessageNow,
  useCrossSessionActivityStore,
} from "../cross-session";
import {
  abandonSuspendedTaskAnchor,
  resumeSuspendedTaskAnchor,
  usePeerThreadStore,
} from "../peer-reply-wakeup";

/** Messages from other chats still waiting for this one. They live in the
 *  host chat bridge, not the composer queue, so they get their own card with
 *  the same "send now" / remove controls. */
export function CrossSessionQueue({ active, className }: { active: ActiveSession | null; className?: string }) {
  const { t } = useTranslation();
  const setSessionError = useChatStore((s) => s.setSessionError);
  const participantKey = active?.sessionId
    ? crossSessionParticipantKey({ engine: active.engine, sessionId: active.sessionId, workspacePath: active.workspacePath })
    : undefined;
  const key = active ? sessionKey(active.engine, active.sessionId, active.workspacePath) : "";
  const activeSession = useChatStore((s) => (key ? s.bySession[key] : undefined));
  const records = useCrossSessionActivityStore(useShallow((state) => participantKey
    ? state.records.filter((record) => !record.mailbox && (record.status === "queued" || record.status === "received") &&
      crossSessionParticipantKey(record.target) === participantKey)
    : []));
  const dismissedInboxByKey = useCrossSessionActivityStore((state) => state.dismissedInboxByKey);
  const dismissInboxNotice = useCrossSessionActivityStore((state) => state.dismissInboxNotice);
  const inbox = useCrossSessionActivityStore(useShallow((state) => participantKey
    ? state.records.filter((record) => isCrossSessionInboxFloatingRecord(record, participantKey, state.dismissedInboxByKey))
    : []));
  const approvals = useCrossSessionActivityStore(useShallow((state) => participantKey
    ? state.records.filter((record) => record.status === "awaiting_cost_approval" &&
      [record.sender, record.target].some((side) => crossSessionParticipantKey(side) === participantKey))
    : []));
  const suspendedAnchor = usePeerThreadStore((state) => {
    if (!key || activeSession?.streaming) return undefined;
    const anchor = state.suspendedAnchors[key];
    return anchor && !anchor.autoResume ? anchor : undefined;
  });
  const sessions = useChatStore((s) => s.sessions);
  // The activity store lists newest first; the bridge sends oldest first.
  const queue = useMemo<QueuedMessage[]>(() => [...records].reverse().map((record) => ({
    id: record.scopedId,
    text: t("crossSession.queuedFrom", {
      title: record.sender.title || `${record.sender.engine} ${record.sender.sessionId.slice(0, 8)}`,
      message: record.message,
    }),
    images: [],
    queuedAt: record.acceptedAt,
  })), [records, t]);
  const report = useCallback((error: unknown) => {
    if (key) setSessionError(key, t("crossSession.queueActionFailed", { error: error instanceof Error ? error.message : String(error) }));
  }, [key, setSessionError, t]);
  const handleSendNow = useCallback((id: string) => { sendCrossSessionMessageNow(id).catch(report); }, [report]);
  const handleRemove = useCallback((id: string) => { cancelCrossSessionMessage(id).catch(report); }, [report]);
  const handleDispose = useCallback((id: string, action: "verified" | "dropped") => {
    disposeCrossSessionInboxMessage(id, action).catch(report);
  }, [report]);
  const handleResumeSuspended = useCallback(() => {
    if (suspendedAnchor) resumeSuspendedTaskAnchor(suspendedAnchor).catch(report);
  }, [suspendedAnchor, report]);

  void dismissedInboxByKey;

  return <>
    {approvals.length > 0 && <div className="flex max-h-[45vh] flex-col gap-2 overflow-y-auto">
    {approvals.map((record) => <section key={record.scopedId} className={className} data-testid="cross-session-approval-queue">
      <div className="flex flex-col gap-2 rounded-xl border border-border-secondary bg-background-secondary-default p-2">
        <p className="text-caption-1-medium text-text-primary [overflow-wrap:anywhere]">
          {[record.sender, record.target].map((side) => {
            const meta = sessions.find((s) => s.engine === side.engine && s.sessionId === side.sessionId && s.workspacePath === side.workspacePath);
            return meta?.customTitle || meta?.title || side.title || `${side.engine} · ${side.sessionId.slice(0, 8)}`;
          }).join(" → ")}
        </p>
        <p className="max-h-28 overflow-y-auto whitespace-pre-wrap text-caption-1-regular text-text-secondary [overflow-wrap:anywhere]">{record.message}</p>
        <CrossSessionCostApproval record={record} />
      </div>
    </section>)}
    </div>}
    {suspendedAnchor && <section className={className} data-testid="suspended-task-anchor" aria-label={t("crossSession.suspendedTaskTitle")}>
      <div className="flex flex-col gap-2 rounded-xl border border-border-secondary bg-background-secondary-default p-2 text-caption-1-regular text-text-secondary [overflow-wrap:anywhere]">
        <h3 className="text-caption-1-medium text-text-primary">{t("crossSession.suspendedTaskTitle")}</h3>
        <p>{t("crossSession.suspendedTaskHint")}</p>
        <p className="line-clamp-3 whitespace-pre-wrap text-text-primary">{suspendedAnchor.originalPromptExcerpt}</p>
        {suspendedAnchor.lastProgressExcerpt && (
          <p className="line-clamp-2 whitespace-pre-wrap text-text-secondary">{suspendedAnchor.lastProgressExcerpt}</p>
        )}
        {suspendedAnchor.observedTools.length > 0 && (
          <p>{t("crossSession.suspendedTaskTools", { tools: suspendedAnchor.observedTools.join(", ") })}</p>
        )}
        {suspendedAnchor.backgroundTasksTerminated && (
          <p className="text-text-warning-primary">{t("crossSession.suspendedTaskAgyBgNotice")}</p>
        )}
        <div className="flex flex-wrap gap-1">
          <Button size="xs" onClick={handleResumeSuspended}>{t("crossSession.suspendedTaskResume")}</Button>
          <Button size="xs" onClick={() => abandonSuspendedTaskAnchor(suspendedAnchor.sessionKey)}>{t("crossSession.suspendedTaskAbandon")}</Button>
        </div>
      </div>
    </section>}
    {inbox.length > 0 && <section className={className} data-testid="cross-session-inbox" aria-label={t("crossSession.inboxTitle")}>
      <div className="flex max-h-[45vh] flex-col gap-2 overflow-y-auto rounded-xl border border-border-secondary bg-background-secondary-default p-2">
        <h3 className="text-caption-1-medium text-text-primary">{t(inbox.every(record => record.mailbox?.relation === "task") ? "crossSession.managedParentTitle" : "crossSession.inboxTitle")}</h3>
        {inbox.map((record) => {
          const mailbox = record.mailbox!;
          const canInterruptReceived = mailbox.phase === "received"
            && !["permission", "cost_approval", "stopped", "target_unavailable"].includes(mailbox.waitReason ?? "")
            && record.status !== "awaiting_permission";
          const isDeferred = mailbox.phase === "deferred";
          const needsHumanReview = !canInterruptReceived && mailbox.phase !== "received" && !isDeferred;
          return <div key={record.scopedId} data-testid="cross-session-inbox-message" className="flex flex-col gap-2 text-caption-1-regular text-text-secondary [overflow-wrap:anywhere]">
            <p>{t("crossSession.inboxFrom", { title: sessions.find((s) => crossSessionParticipantKey(s) === crossSessionParticipantKey(record.sender))?.customTitle || record.sender.title || `${record.sender.engine} · ${record.sender.sessionId.slice(0, 8)}` })} · {t(`crossSession.mailboxPhase.${mailbox.phase}`)} · {t(`crossSession.mailboxKind.${mailbox.kind}`)}</p>
            {mailbox.waitReason && <p>{t(`crossSession.mailboxWait.${mailbox.waitReason}`)}</p>}
            <details>
              <summary className="cursor-pointer rounded outline-none transition-colors duration-150 focus-visible:ring-2 focus-visible:ring-border-focus-ring motion-reduce:transition-none">{t("crossSession.inboxOriginal")}</summary>
              <p className="whitespace-pre-wrap">{record.message}</p>
              {record.replyText && <p className="whitespace-pre-wrap">{t("crossSession.inboxReceipt")}： {record.replyText}</p>}
              {mailbox.impactReview && <p className="whitespace-pre-wrap">{t("crossSession.inboxImpactReview")}： {mailbox.impactReview}</p>}
              {mailbox.observedTools && mailbox.observedTools.length > 0 && (
                <p className="whitespace-pre-wrap">{t("crossSession.observedToolsLabel")}： {mailbox.observedTools.join(", ")}</p>
              )}
            </details>
            {canInterruptReceived && <div className="flex flex-wrap gap-1">
              {mailbox.relation !== "task" &&
              <Button size="xs" title={t("crossSession.inboxInterruptTooltip")} onClick={() => handleSendNow(record.scopedId)}>{t("crossSession.inboxInterrupt")}</Button>
              }
              <Button size="xs" onClick={() => handleRemove(record.scopedId)}>{t("crossSession.costCancel")}</Button>
            </div>}
            {isDeferred && <div className="flex flex-wrap gap-1">
              <Button size="xs" onClick={() => dismissInboxNotice(record.scopedId, inboxRecordVersionKey(record))}>{t("crossSession.inboxMoveDeferred")}</Button>
              <Button size="xs" onClick={() => handleDispose(record.scopedId, "dropped")}>{t("crossSession.inboxDrop")}</Button>
            </div>}
            {needsHumanReview && <div className="flex flex-wrap gap-1">
              <Button size="xs" onClick={() => handleDispose(record.scopedId, "verified")}>{t("crossSession.inboxVerify")}</Button>
              <Button size="xs" onClick={() => handleDispose(record.scopedId, "dropped")}>{t("crossSession.inboxDrop")}</Button>
              <Button size="xs" onClick={() => dismissInboxNotice(record.scopedId, inboxRecordVersionKey(record))}>{t("crossSession.inboxDismissReminder")}</Button>
            </div>}
          </div>;
        })}
      </div>
    </section>}
    <MessageQueue
      queue={queue}
      title={t("crossSession.queueTitle")}
      onSendNow={handleSendNow}
      sendNowLabel={t("crossSession.sendNow")}
      sendNowTitle={t("crossSession.sendNowTooltip")}
      onRemove={handleRemove}
      className={className}
    />
  </>;
}
