import { useCallback, useEffect, useRef, useState } from "react";
import { useTranslation } from "react-i18next";
import RefreshCw from "lucide-react/dist/esm/icons/refresh-cw";
import { Button } from "@/components/base/buttons/button";
import { Input } from "@/components/base/input/input";
import { TextArea } from "@/components/base/input/textarea";
import { Select, SelectItem } from "@/components/base/select/select";
import { Switch } from "@/components/base/switch/switch";
import { ActionFeedbackIcon, useActionFeedback } from "@/components/base/action-feedback";
import { invoke, isWeb, listen } from "@/lib/transport";
import { ProjectWorkbench } from "./SpellcastSection";
import { spellcastErrorKey, type SpellcastRecord } from "./api";
import { workbenchApi, workbenchProjectReader, unwrap, type ApiReply, type WorkbenchRead, type WorkbenchStatus, type ProjectSummary, type RecordFields, type SigilSummary, type SigilView, type SigilPlan } from "./workbench-api";
import { useWorkbenchMutation } from "./use-workbench-mutation";
import CanvasWorkbench from "./CanvasWorkbench";

export function workbenchErrorKey(code: string): string {
  if (code === "ledger_unavailable") return "spellcast.workbenchErrors.storage_unavailable";
  if (code === "ledger_full") return "spellcast.workbenchErrors.capacity";
  if (code === "request_id_conflict") return "spellcast.workbenchErrors.idempotency_conflict";
  const known = ["pin_required", "grant_required", "identity_unknown", "identity_changed", "revoked", "stale_session", "scope_denied", "not_draft", "credential_required", "device_unauthorized", "conflict", "idempotency_conflict", "outcome_unknown", "storage_unavailable", "capacity", "invalid_state", "unsupported", "proposed"];
  return known.includes(code) ? `spellcast.workbenchErrors.${code}` : spellcastErrorKey(`[spellcast:${code}]`);
}

export function useWorkbenchRead<T>(request: WorkbenchRead | "status") {
  const signature = JSON.stringify(request);
  const canvasRead = request !== "status" && request.op === "canvas";
  const [data, setData] = useState<T | null>(null);
  const [error, setError] = useState("");
  const [loading, setLoading] = useState(true);
  const generation = useRef(0);
  const alive = useRef(false);
  const reading = useRef(false);
  const reload = useCallback(async () => {
    if (reading.current) return;
    const turn = ++generation.current;
    reading.current = true; setLoading(true); setError(""); setData(null);
    try {
      const result = unwrap(signature === '"status"' ? await workbenchApi.status() as ApiReply<T> : await workbenchApi.read<T>(JSON.parse(signature) as WorkbenchRead));
      if (alive.current && turn === generation.current) setData(result);
    } catch (cause) {
      if (alive.current && turn === generation.current) {
        const key = spellcastErrorKey(cause);
        setError(canvasRead && key === "spellcast.errors.response_too_large" ? "spellcast.workbench.canvasReadTooLarge" : key);
      }
      throw cause;
    }
    finally { if (alive.current && turn === generation.current) { reading.current = false; setLoading(false); } }
  }, [signature, canvasRead]);
  useEffect(() => {
    alive.current = true; reading.current = false;
    void reload().catch(() => {});
    return () => { alive.current = false; generation.current++; reading.current = false; };
  }, [reload]);
  return { data, error, loading, reload };
}

export function ReadFeedback({ loading, error, reload }: { loading: boolean; error: string; reload: () => Promise<unknown> }) {
  const { t } = useTranslation();
  const feedback = useActionFeedback({ spin: true });
  return <div className="flex flex-wrap items-center gap-2">
    <Button size="small" variant="secondary" disabled={loading || feedback.feedback === "running"} onClick={() => { void feedback.start(reload).catch(() => {}); }}>
      <ActionFeedbackIcon icon={RefreshCw} feedback={feedback.feedback} spin />{t("spellcast.workbench.refresh")}
    </Button>
    {loading && <p role="status">{t("common.loading")}</p>}
    {error && <p role="alert" className="text-body-2-regular text-notification-error-foreground">{t(error)}</p>}
  </div>;
}

export function SpellcastSection() {
  const { t } = useTranslation();
  const [status, setStatus] = useState<WorkbenchStatus | null>(null);
  const [loading, setLoading] = useState(true);
  const [saving, setSaving] = useState(false);
  const [error, setError] = useState("");
  const [subscriptionError, setSubscriptionError] = useState(false);
  const alive = useRef(false);
  const epoch = useRef(0);
  const writing = useRef(false);
  const refreshAfterSave = useRef(false);
  const feedback = useActionFeedback({ spin: true });
  const reload = useCallback(async () => {
    if (!alive.current) return;
    if (writing.current) { refreshAfterSave.current = true; return; }
    const turn = ++epoch.current;
    setLoading(true); setError("");
    let received = false;
    try {
      const next = unwrap(await workbenchApi.status());
      received = true;
      if (!alive.current || turn !== epoch.current) return;
      setStatus(next);
      // A saved connection preference is valid even when the probe fails,
      // but a failed reconnect must never receive a success checkmark.
      if (next.enabled && !next.connected) throw new Error(`[spellcast:${next.connectionError ?? "unavailable"}]`);
    } catch (cause) {
      if (alive.current && turn === epoch.current) {
        setError(spellcastErrorKey(cause));
        // A settings failure must not leave a writable stale preference.
        if (!received) setStatus(null);
      }
      throw cause;
    } finally {
      if (alive.current && turn === epoch.current) setLoading(false);
    }
  }, []);
  useEffect(() => {
    alive.current = true;
    void reload().catch(() => {});
    let unlisten: (() => void) | undefined;
    let disposed = false;
    void listen("settings://changed", () => {
      if (!disposed) void reload().catch(() => {});
    }).then(stop => { if (!disposed) unlisten = stop; else stop(); })
      .catch(() => { if (!disposed) setSubscriptionError(true); });
    return () => { disposed = true; alive.current = false; epoch.current++; unlisten?.(); };
  }, [reload]);
  async function saveEnabled(enabled: boolean) {
    if (!status || writing.current) return;
    writing.current = true;
    const turn = ++epoch.current;
    setSaving(true); setLoading(false); setError("");
    try {
      const next = unwrap(await workbenchApi.setEnabled(enabled));
      if (alive.current && turn === epoch.current) setStatus(next);
    } catch (cause) {
      if (alive.current && turn === epoch.current) {
        setError(String(cause instanceof Error ? cause.message : cause).startsWith("[spellcast:")
          ? spellcastErrorKey(cause) : "spellcast.workbench.connectionSaveFailed");
        if (spellcastErrorKey(cause) === "spellcast.errors.invalid_config") setStatus(null);
      }
    } finally {
      writing.current = false;
      if (alive.current && turn === epoch.current) {
        setSaving(false);
        if (refreshAfterSave.current) { refreshAfterSave.current = false; void reload().catch(() => {}); }
      }
    }
  }
  async function confirmInstallation(command: "spellcast_native_pin" | "spellcast_native_unpin") {
    if (isWeb || writing.current || !alive.current) return;
    writing.current = true;
    const turn = ++epoch.current;
    setSaving(true); setError("");
    try {
      await invoke<boolean>(command);
      refreshAfterSave.current = true;
    } catch (cause) {
      if (alive.current && turn === epoch.current) setError(spellcastErrorKey(cause));
    } finally {
      writing.current = false;
      if (alive.current && turn === epoch.current) {
        setSaving(false);
        if (refreshAfterSave.current) { refreshAfterSave.current = false; void reload().catch(() => {}); }
      }
    }
  }
  const connectionError = status?.enabled && !status.connected
    ? spellcastErrorKey(`[spellcast:${status.connectionError ?? "unavailable"}]`) : "";
  return <section className="space-y-4" aria-label={t("spellcast.title")}>
    <div className="space-y-2">
      <Switch isSelected={status?.enabled ?? false} isDisabled={!status || saving} onChange={enabled => void saveEnabled(enabled)}>
        {t("spellcast.workbench.connection")}
      </Switch>
      <p role="status" className="text-body-2-regular text-text-secondary">{t(saving ? "spellcast.workbench.connectionSaving"
        : loading ? "common.loading" : !status ? "spellcast.workbench.connectionUnknown"
          : status.enabled ? status.connected ? "spellcast.workbench.connected" : "spellcast.workbench.disconnected" : "spellcast.workbench.connectionClosed")}</p>
      <p className="text-caption-1-regular text-text-tertiary">{t("spellcast.workbench.connectionLifecycle")}</p>
      {status?.environmentDisabled && <p className="text-body-2-regular text-text-secondary">{t("spellcast.workbench.environmentDisabled")}</p>}
      {status?.enabled && status.writeState && status.writeState !== "granted" && <p role="status" className="text-body-2-regular text-text-secondary">{t(workbenchErrorKey(status.writeState))}</p>}
      {!isWeb && <Button size="small" variant="secondary" disabled={loading || saving} onClick={() => void confirmInstallation("spellcast_native_pin")}>{t("spellcast.workbench.pinInstallation")}</Button>}
      {!isWeb && status?.pinned && <Button size="small" variant="secondary" disabled={loading || saving} onClick={() => void confirmInstallation("spellcast_native_unpin")}>{t("spellcast.workbench.unpinInstallation")}</Button>}
      <Button size="small" variant="secondary" disabled={loading || saving || feedback.feedback === "running"}
        onClick={() => void feedback.start(reload).catch(() => {})}>
        <ActionFeedbackIcon icon={RefreshCw} feedback={feedback.feedback} spin />{t("spellcast.workbench.reconnect")}
      </Button>
      {(error || connectionError) && <p role="alert" className="text-notification-error-foreground">{t(error || connectionError)}</p>}
      {subscriptionError && <p role="alert" className="text-notification-error-foreground">{t("spellcast.workbench.connectionUpdatesUnavailable")}</p>}
    </div>
    {status?.enabled && status.connected && !saving && <EnabledWorkbench status={status} />}
  </section>;
}

export type MutationController = ReturnType<typeof useWorkbenchMutation>;
function EnabledWorkbench({ status }: { status: WorkbenchStatus }) {
  const { t } = useTranslation();
  const [tab, setTab] = useState("canvas");
  const [revision, setRevision] = useState(0);
  const mutation = useWorkbenchMutation(() => setRevision(value => value + 1));
  const canClaim = Boolean(status.sigilClaimAvailable);
  const canRun = Boolean(status.sigilRunAvailable);
  const capabilityKey = canClaim || canRun
    ? "spellcast.workbench.remoteLifecycle"
    : "spellcast.workbench.noExecution";
  return <section className="space-y-4" aria-label={t("spellcast.title")}>
    <p className="text-body-2-regular text-text-secondary">{t("spellcast.workbench.scope")}</p>
    <p className="text-caption-1-regular text-text-tertiary">{t(capabilityKey)}</p>
    {mutation.pending && <div className="space-y-2 rounded-lg border border-border-primary p-3">
      <p role="status">{t("spellcast.workbench.pending")}</p>
      <Button size="small" variant="secondary" disabled={mutation.busy || mutation.pending === "storage_unavailable"} onClick={() => void mutation.check()}>{t("spellcast.workbench.checkReceipt")}</Button>
    </div>}
    {mutation.error && <p role="alert" className="text-notification-error-foreground">{t(workbenchErrorKey(mutation.error.code))}</p>}
    <div className="flex flex-wrap gap-1" role="group" aria-label={t("spellcast.workbench.views")}>
      {["canvas", "projects", "sigils", "bubbles"].map(value => <Button key={value} size="small" variant={tab === value ? "secondary" : "ghost"} aria-pressed={tab === value} onClick={() => setTab(value)}>{t(`spellcast.workbench.${value}`)}</Button>)}
    </div>
    {tab === "canvas" && <CanvasWorkbench key={revision} mutation={mutation} />}
    {tab === "projects" && <ProjectPane key={revision} mutation={mutation} writeAvailable={status.recordWriteAvailable} />}
    {tab === "sigils" && <SigilPane key={revision} mutation={mutation} writeAvailable={status.sigilWriteAvailable} claimAvailable={canClaim} runAvailable={canRun} />}
    {tab === "bubbles" && <BubblePane key={revision} mutation={mutation} />}
  </section>;
}

function ProjectPane({ mutation, writeAvailable }: { mutation: MutationController; writeAvailable: boolean }) {
  const { t } = useTranslation();
  const read = useWorkbenchRead<{ projects: ProjectSummary[] }>({ op: "projects" });
  const [id, setId] = useState("");
  const selected = read.data?.projects.find(project => project.id === id) ?? read.data?.projects[0];
  return <div className="space-y-3">
    <ReadFeedback {...read} />
    {read.data?.projects.length === 0 && <p>{t("spellcast.empty")}</p>}
    {selected && <>
      <Select aria-label={t("spellcast.project")} selectedKey={selected.id} onSelectionChange={key => setId(String(key))}>
        {read.data?.projects.map(project => <SelectItem key={project.id} id={project.id}>{project.name}</SelectItem>)}
      </Select>
      {!writeAvailable && <p>{t("spellcast.workbench.credentialGap")}</p>}
      <ProjectWorkbench key={selected.id} projectId={selected.id} label={selected.name} reader={workbenchProjectReader}
        renderEditor={record => <RecordEditor key={`${record.id}:${record.revision}`} record={record} mutation={mutation} writeAvailable={writeAvailable} />} />
      <RecordEditor key={`new:${selected.id}`} projectId={selected.id} mutation={mutation} writeAvailable={writeAvailable} />
    </>}
  </div>;
}

function RecordEditor({ record, projectId, mutation, writeAvailable }: { record?: SpellcastRecord; projectId?: string; mutation: MutationController; writeAvailable: boolean }) {
  const { t } = useTranslation();
  const initial: RecordFields = record ? { title: record.title, goal: record.goal, scope: record.scope, status: record.status, result: record.result,
    boundaries: record.boundaries, next_step: record.next_step, object_id: record.object_id, references: record.references } :
    { title: "", goal: "", scope: "", status: "planned", result: "", boundaries: "", next_step: "", object_id: null, references: [] };
  return <JsonEditor label={t(record ? "spellcast.workbench.editRecord" : "spellcast.workbench.createRecord")}
    initial={initial} disabled={!writeAvailable || mutation.blocked} onSave={fields => mutation.send({ op: "put_record", projectId: record?.project_id ?? projectId!,
      id: record?.id ?? crypto.randomUUID(), expectedRevision: record?.revision ?? 0, fields })} />;
}

export function JsonEditor<T>({ label, initial, disabled, onSave }: { label: string; initial: T; disabled: boolean; onSave: (value: T) => Promise<unknown> }) {
  const { t } = useTranslation();
  const [text, setText] = useState(() => JSON.stringify(initial, null, 2));
  const [invalid, setInvalid] = useState(false);
  return <form className="space-y-2 rounded-lg border border-border-primary p-3" onSubmit={event => {
    event.preventDefault(); if (disabled) return;
    let value: T;
    try { value = JSON.parse(text) as T; setInvalid(false); } catch { setInvalid(true); return; }
    void onSave(value);
  }}>
    <TextArea label={label} mono rows={8} value={text} onChange={setText} />
    {invalid && <p role="alert">{t("spellcast.workbench.invalidJson")}</p>}
    <Button type="submit" size="small" variant="secondary" disabled={disabled}>{t("spellcast.workbench.saveOnly")}</Button>
  </form>;
}

const EMPTY_PLAN: SigilPlan = { title: "", goal: "", repository: "", base_ref: "", location: "in_place", worktree_path: "", materials: [], open_questions: [],
  steps: [{ id: "step-1", title: "", instructions: "", inputs: [], scope: [], checks: [{ kind: "manual", label: "", description: "" }], depends_on: [], stop_when: [] }] };
function SigilPane({ mutation, writeAvailable, claimAvailable, runAvailable }: { mutation: MutationController; writeAvailable: boolean; claimAvailable: boolean; runAvailable: boolean }) {
  const { t } = useTranslation();
  const read = useWorkbenchRead<{ sigils: SigilSummary[] }>({ op: "sigils" });
  const [selected, setSelected] = useState("");
  const lifecycle = claimAvailable || runAvailable;
  return <div className="space-y-3">
    <ReadFeedback {...read} />
    <p>{t(lifecycle ? "spellcast.workbench.lifecycleHint" : "spellcast.workbench.draftOnly")}</p>
    {!writeAvailable && !lifecycle && <p>{t("spellcast.workbench.credentialGap")}</p>}
    {!writeAvailable && lifecycle && <p>{t("spellcast.workbench.draftCredentialGap")}</p>}
    <ul className="space-y-1">{read.data?.sigils.map(sigil => <li key={sigil.id}>
      <Button size="small" variant="ghost" onClick={() => setSelected(sigil.id)}>{sigil.title} · {t(`spellcast.workbench.sigilState.${sigil.state}`)} · {t("spellcast.revision", { revision: sigil.revision })}</Button>
    </li>)}</ul>
    {selected && <SigilDetails key={selected} id={selected} mutation={mutation} writeAvailable={writeAvailable} claimAvailable={claimAvailable} runAvailable={runAvailable} />}
    <JsonEditor label={t("spellcast.workbench.createSigil")} initial={EMPTY_PLAN} disabled={!writeAvailable || mutation.blocked}
      onSave={plan => mutation.send({ op: "sigil_create", plan })} />
  </div>;
}
function SigilDetails({ id, mutation, writeAvailable, claimAvailable, runAvailable }: { id: string; mutation: MutationController; writeAvailable: boolean; claimAvailable: boolean; runAvailable: boolean }) {
  const { t } = useTranslation();
  const read = useWorkbenchRead<SigilView>({ op: "sigil", id });
  const state = read.data?.sigil.state ?? "";
  const running = state === "running" || state === "paused";
  const executorEpoch = read.data?.sigil.executor_epoch ?? undefined;
  const startable = state === "draft" || state === "frozen";
  const nextStep = read.data?.sigil.plan.steps.find(step => {
    const light = read.data?.lights[step.id] ?? "pending";
    return light === "ready" || light === "pending" || light === "failed" || light === "needs_you";
  });
  const activeStep = read.data?.sigil.plan.steps.find(step => (read.data?.lights[step.id] ?? "") === "running");
  return <div className="space-y-2"><ReadFeedback {...read} />{read.data && <>
    <ul>{read.data.sigil.plan.steps.map(step => <li key={step.id}>{step.title} · {t(`spellcast.workbench.stepState.${read.data?.lights[step.id] ?? "pending"}`)}</li>)}</ul>
    <div className="flex flex-wrap gap-2">
      {runAvailable && startable && <Button size="small" variant="secondary" disabled={mutation.blocked}
        onClick={() => void mutation.send({ op: "sigil_execute", sigilId: id, expectedRevision: read.data!.sigil.revision })}>{t("spellcast.workbench.startSigil")}</Button>}
      {claimAvailable && running && <Button size="small" variant="secondary" disabled={mutation.blocked}
        onClick={() => void mutation.send({ op: "sigil_claim", sigilId: id, label: "CCGUI" })}>{t("spellcast.workbench.claimSigil")}</Button>}
      {runAvailable && state === "running" && nextStep && !activeStep && <Button size="small" variant="secondary" disabled={mutation.blocked}
        onClick={() => void mutation.send({ op: "sigil_start_step", sigilId: id, stepId: nextStep.id, executorEpoch })}>{t("spellcast.workbench.advanceStep")}</Button>}
      {runAvailable && state === "running" && activeStep && <Button size="small" variant="secondary" disabled={mutation.blocked}
        onClick={() => void mutation.send({ op: "sigil_report_step", sigilId: id, stepId: activeStep.id, executorEpoch, summary: "Reported from CC GUI workbench", evidence: [] })}>{t("spellcast.workbench.reportStep")}</Button>}
    </div>
    <JsonEditor label={t("spellcast.workbench.editSigil")} initial={read.data.sigil.plan}
      disabled={!writeAvailable || mutation.blocked || read.data.sigil.state !== "draft"}
      onSave={plan => mutation.send({ op: "sigil_put_plan", sigilId: id, expectedRevision: read.data!.sigil.revision, plan })} />
  </>}</div>;
}
function BubblePane({ mutation }: { mutation: MutationController }) {
  const { t } = useTranslation();
  const read = useWorkbenchRead<{ events: { seq: number; kind: string; at_ms: number; bubble_id?: string | null }[]; last_seq: number }>({ op: "bubble_events" });
  const [tease, setTease] = useState("");
  const [body, setBody] = useState("");
  return <div className="space-y-3"><ReadFeedback {...read} />
    <p>{t("spellcast.workbench.bubbleGap")}</p>
    <form className="space-y-2" onSubmit={event => { event.preventDefault(); if (!mutation.blocked && tease.trim()) void mutation.send({ op: "bubble_create", fields: { tease, body, title: tease, kind: "idea", shape: "card", size: "note" } }); }}>
      <Input label={t("spellcast.workbench.bubbleTease")} value={tease} onChange={setTease} />
      <TextArea label={t("spellcast.workbench.bubbleBody")} value={body} onChange={setBody} />
      <Button type="submit" size="small" variant="secondary" disabled={mutation.blocked || !tease.trim()}>{t("spellcast.workbench.showBubble")}</Button>
    </form>
    <ul className="max-h-64 overflow-auto text-caption-1-regular">{read.data?.events.filter(event => event.bubble_id).map(event => <li key={event.seq}>{event.kind} · {event.bubble_id}</li>)}</ul>
  </div>;
}
