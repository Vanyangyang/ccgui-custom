import { useEffect, useRef, useState } from "react";
import { useTranslation } from "react-i18next";
import { Button } from "@/components/base/buttons/button";
import { Input } from "@/components/base/input/input";
import { TextArea } from "@/components/base/input/textarea";
import { invoke, isWeb, listen } from "@/lib/transport";
import type { ActiveSession } from "@/features/chat/store";

/** Host-owned rejection record. Event payloads never authorize or resolve it. */
export interface CollaborationDispatchCard {
  id: string;
  engine: string;
  sessionId: string;
  workspacePath: string;
  targetWorkspace: string | null;
  targetPath: string;
  action: string;
  goal: string;
  acceptance: string;
  canAllowOnce: boolean;
  reviewState?: "writing" | "dispatching" | "dispatchFailed";
  writePreview?: string;
  workspaces: string[];
}

type Decision = "dispatch" | "allowOnce" | "dismiss";

function DispatchCard({ card, onResolved }: { card: CollaborationDispatchCard; onResolved: (id: string) => void }) {
  const { t } = useTranslation();
  const [workspacePath, setWorkspacePath] = useState(card.targetWorkspace ?? "");
  const [goal, setGoal] = useState(card.goal);
  const [acceptance, setAcceptance] = useState(card.acceptance);
  const [busy, setBusy] = useState(false);
  const [error, setError] = useState<string | null>(null);
  const pending = useRef(false);
  const frozen = busy || Boolean(card.reviewState);
  const canDispatch = !card.reviewState || card.reviewState === "dispatching";
  const exactWrite = card.canAllowOnce && workspacePath.trim() === card.targetWorkspace;
  const mounted = useRef(true);
  useEffect(() => { mounted.current = true; return () => { mounted.current = false; }; }, []);

  const resolve = async (decision: Decision) => {
    if (pending.current || (decision === "allowOnce" && !exactWrite)) return;
    if (decision === "dispatch" && (!workspacePath.trim() || !goal.trim() || !acceptance.trim())) return;
    pending.current = true;
    setBusy(true);
    setError(null);
    try {
      await invoke<void>("collaboration_resolve_dispatch", {
        cardId: card.id, decision, workspacePath: workspacePath.trim(), goal, acceptance,
      });
      if (mounted.current) onResolved(card.id);
    } catch (cause) {
      if (mounted.current) setError(String(cause));
    } finally {
      pending.current = false;
      if (mounted.current) setBusy(false);
    }
  };

  return <section data-testid="collaboration-dispatch-card" className="rounded-xl border border-border-secondary bg-background-primary-default p-3 text-body-small text-text-primary" aria-label={t("collaborationDispatch.title")} aria-busy={busy}>
    <h3 className="font-semibold">{t("collaborationDispatch.title")}</h3>
    <p className="mt-1 text-text-secondary">{t("collaborationDispatch.description")}</p>
    <dl className="my-2 break-all">
      <dt>{t("collaborationDispatch.source")}</dt><dd>{card.workspacePath}</dd>
      <dt>{t("collaborationDispatch.action")}</dt><dd className="whitespace-pre-wrap">{card.action}</dd>
      <dt>{t("collaborationDispatch.targetPath")}</dt><dd>{card.targetPath}</dd>
    </dl>
    <div className="flex flex-col gap-2">
      <Input label={t("collaborationDispatch.workspace")} value={workspacePath} onChange={setWorkspacePath} isDisabled={frozen} />
      {card.workspaces.length > 0 && <label className="flex flex-col gap-1">
        {t("collaborationDispatch.registeredWorkspace")}
        <select className="rounded border border-border-secondary bg-background-primary-default p-1" value={card.workspaces.includes(workspacePath) ? workspacePath : ""} disabled={frozen} onChange={(event) => { if (event.target.value) setWorkspacePath(event.target.value); }}>
          <option value="">{t("collaborationDispatch.manualWorkspace")}</option>
          {card.workspaces.map((path) => <option key={path} value={path}>{path}</option>)}
        </select>
      </label>}
      <TextArea rows={2} label={t("collaborationDispatch.goal")} value={goal} onChange={setGoal} isDisabled={frozen} />
      <TextArea rows={2} label={t("collaborationDispatch.acceptance")} value={acceptance} onChange={setAcceptance} isDisabled={frozen} />
    </div>
    {card.canAllowOnce && <p className="mt-2 text-text-secondary">{t("collaborationDispatch.allowOnceHint")}</p>}
    {card.writePreview !== undefined && <details className="mt-2">
      <summary>{t("collaborationDispatch.writePreview")}</summary>
      <pre className="max-h-64 overflow-auto whitespace-pre-wrap break-all">{card.writePreview}</pre>
    </details>}
    {error && <p role="alert" className="mt-2 whitespace-pre-wrap break-words text-text-error-primary">{t("collaborationDispatch.failed", { error })}</p>}
    {card.reviewState && <p role="status" className="mt-2">{t(`collaborationDispatch.${card.reviewState}`)}</p>}
    {busy && <p role="status" className="mt-2">{t("collaborationDispatch.processing")}</p>}
    <div className="mt-3 flex flex-wrap gap-2">
      {canDispatch && <Button size="small" disabled={busy || !workspacePath.trim() || !goal.trim() || !acceptance.trim()} onClick={() => void resolve("dispatch")}>{t(card.reviewState === "dispatching" ? "collaborationDispatch.reconcile" : "collaborationDispatch.dispatch")}</Button>}
      {card.canAllowOnce && <Button size="small" color="secondary" disabled={busy || !exactWrite} onClick={() => void resolve("allowOnce")}>{t("collaborationDispatch.allowOnce")}</Button>}
      {card.reviewState !== "dispatching" && <Button size="small" color="secondary" disabled={busy} onClick={() => void resolve("dismiss")}>{t("collaborationDispatch.dismiss")}</Button>}
    </div>
  </section>;
}

function SessionDispatchCards({ active, className }: { active: ActiveSession; className?: string }) {
  const { t } = useTranslation();
  const [cards, setCards] = useState<CollaborationDispatchCard[]>([]);
  const [error, setError] = useState<string | null>(null);
  const [retry, setRetry] = useState(0);
  const [loading, setLoading] = useState(false);
  const resolved = useRef(new Set<string>());
  useEffect(() => {
    let alive = true;
    let revision = 0;
    let unlisten: (() => void) | undefined;
    const refresh = async () => {
      const request = ++revision;
      setLoading(true);
      try {
        const result = await invoke<CollaborationDispatchCard[]>("collaboration_dispatch_cards", { engine: active.engine, sessionId: active.sessionId });
        if (!alive || request !== revision) return;
        setCards(result.filter((card) => card.engine === active.engine && card.sessionId === active.sessionId && !resolved.current.has(card.id)));
        setError(null);
      } catch (cause) {
        if (alive && request === revision) setError(String(cause));
      } finally {
        if (alive && request === revision) setLoading(false);
      }
    };
    // Subscribe before reading: a rejection between these operations is not lost.
    void listen("collaboration://dispatch-changed", () => { if (alive) void refresh(); }).then((stop) => {
      if (!alive) { stop(); return; }
      unlisten = stop;
      void refresh();
    }).catch((cause) => { if (alive) setError(String(cause)); });
    return () => { alive = false; unlisten?.(); };
  }, [active.engine, active.sessionId, retry]);

  if (!cards.length && !error) return null;
  return <div className={className} data-testid="collaboration-dispatch-cards">
    <div className="flex flex-col gap-2">
      {cards.map((card) => <DispatchCard key={JSON.stringify([card.id, card.reviewState])} card={card} onResolved={(id) => {
        resolved.current.add(id);
        setCards((current) => current.filter((item) => item.id !== id));
      }} />)}
      {error && <div role="alert" className="rounded-xl border border-border-secondary bg-background-primary-default p-3">
        <p className="whitespace-pre-wrap break-words">{t("collaborationDispatch.loadFailed", { error })}</p>
        <Button size="small" color="secondary" disabled={loading} onClick={() => setRetry((value) => value + 1)}>{t(loading ? "collaborationDispatch.processing" : "collaborationDispatch.retry")}</Button>
      </div>}
    </div>
  </div>;
}

export function CollaborationDispatchCards({ active, className }: { active: ActiveSession | null; className?: string }) {
  if (isWeb || !active?.sessionId) return null;
  return <SessionDispatchCards key={JSON.stringify([active.engine, active.sessionId, active.workspacePath])} active={active} className={className} />;
}
