import { lazy, Suspense, useCallback, useEffect, useRef, useState, type ReactNode } from "react";
import { useTranslation } from "react-i18next";
import RefreshCw from "lucide-react/dist/esm/icons/refresh-cw";
import { Button } from "@/components/base/buttons/button";
import { Input } from "@/components/base/input/input";
import { Select, SelectItem } from "@/components/base/select/select";
import { ActionFeedbackIcon, useActionFeedback } from "@/components/base/action-feedback";
import { RECORD_STATUSES, spellcastApi, spellcastErrorKey, type RecordFilters, type SpellcastAccessInfo, type SpellcastHistory, type SpellcastObject, type SpellcastRecord } from "./api";

const RelationshipView = lazy(() => import("./RelationshipView"));

export function SpellcastSection() {
  const { t } = useTranslation();
  const [access, setAccess] = useState<SpellcastAccessInfo | null>(null);
  const [projectId, setProjectId] = useState("");
  const [error, setError] = useState("");
  const alive = useRef(false);
  const epoch = useRef(0);
  const reading = useRef(false);
  const feedback = useActionFeedback({ spin: true });
  const loadAccess = useCallback(async () => {
    if (reading.current) return;
    reading.current = true;
    const turn = ++epoch.current;
    setError("");
    try {
      const next = await spellcastApi.status();
      if (!alive.current || turn !== epoch.current) return;
      setAccess(next);
      setProjectId(current => next.projects.some(project => project.projectId === current) ? current : next.projects[0]?.projectId ?? "");
    } catch (cause) {
      if (alive.current && turn === epoch.current) { setAccess(null); setError(spellcastErrorKey(cause)); }
      throw cause;
    } finally { if (turn === epoch.current) reading.current = false; }
  }, []);
  useEffect(() => {
    alive.current = true;
    reading.current = false;
    void loadAccess().catch(() => {});
    return () => { alive.current = false; epoch.current++; reading.current = false; };
  }, [loadAccess]);

  const selected = access?.projects.find(project => project.projectId === projectId);
  return <section className="space-y-4" aria-label={t("spellcast.title")}>
    <p className="text-body-2-regular text-text-secondary">{t("spellcast.description")}</p>
    <p className="text-caption-1-regular text-text-tertiary">{t("spellcast.boundaries")}</p>
    {error ? <div className="space-y-2">
      <p role="alert" className="text-body-2-regular text-notification-error-foreground">{t(error)}</p>
      <Button variant="secondary" size="small" disabled={feedback.feedback === "running"}
        onClick={() => { void feedback.start(loadAccess).catch(() => {}); }}>
        <ActionFeedbackIcon icon={RefreshCw} feedback={feedback.feedback} spin />{t("spellcast.reloadAccess")}
      </Button>
    </div> : access === null ? <p role="status">{t("common.loading")}</p> : !access.enabled ?
      <p role="status" className="text-body-2-regular text-text-secondary">{t("spellcast.disabled")}</p> : <>
      <Select aria-label={t("spellcast.project")} selectedKey={projectId} onSelectionChange={key => setProjectId(String(key))}>
        {access.projects.map(project => <SelectItem key={project.projectId} id={project.projectId} textValue={project.label}>{project.label}</SelectItem>)}
      </Select>
      {selected && <ProjectWorkbench key={projectId} projectId={projectId} label={selected.label} />}
    </>}
  </section>;
}

export interface ProjectReader {
  records: (projectId: string, filters: RecordFilters) => Promise<{ records: SpellcastRecord[] }>;
  objects: (projectId: string) => Promise<{ objects: SpellcastObject[] }>;
  history: (projectId: string, id: string) => Promise<{ history: SpellcastHistory[] }>;
}
export function ProjectWorkbench({ projectId, label, reader = spellcastApi, renderEditor }: {
  projectId: string; label: string; reader?: ProjectReader; renderEditor?: (record: SpellcastRecord) => ReactNode;
}) {
  const { t } = useTranslation();
  const [query, setQuery] = useState("");
  const [status, setStatus] = useState<RecordFilters["status"]>("");
  const [includeArchived, setIncludeArchived] = useState(false);
  const [data, setData] = useState<{ records: SpellcastRecord[]; objects: SpellcastObject[] } | null>(null);
  const [selectedId, setSelectedId] = useState("");
  const [loading, setLoading] = useState(true);
  const [error, setError] = useState("");
  const [graph, setGraph] = useState(false);
  const [applied, setApplied] = useState<RecordFilters>({});
  const alive = useRef(false);
  const epoch = useRef(0);
  const reading = useRef(false);
  const feedback = useActionFeedback({ spin: true });
  const load = useCallback(async (filters: RecordFilters) => {
    if (reading.current) return;
    reading.current = true;
    const turn = ++epoch.current;
    setLoading(true); setError(""); setData(null);
    try {
      const [records, objects] = await Promise.all([reader.records(projectId, filters), reader.objects(projectId)]);
      if (!alive.current || turn !== epoch.current) return;
      setData({ records: records.records, objects: objects.objects }); setApplied(filters);
      setSelectedId(current => records.records.some(record => record.id === current) ? current : "");
    } catch (cause) {
      if (alive.current && turn === epoch.current) setError(spellcastErrorKey(cause));
      throw cause;
    } finally {
      if (alive.current && turn === epoch.current) { reading.current = false; setLoading(false); }
    }
  }, [projectId, reader]);
  useEffect(() => {
    alive.current = true; reading.current = false;
    void load({}).catch(() => {});
    return () => { alive.current = false; epoch.current++; reading.current = false; };
  }, [load]);
  const reload = () => { void feedback.start(() => load({ query, status, includeArchived })).catch(() => {}); };
  const selected = data?.records.find(record => record.id === selectedId);
  return <div className="space-y-4">
    <form className="flex flex-wrap items-end gap-2" onSubmit={event => { event.preventDefault(); if (!reading.current) reload(); }}>
      <Input label={t("spellcast.search")} value={query} onChange={setQuery} className="min-w-0 flex-1" />
      <Select size="sm" aria-label={t("spellcast.status")} selectedKey={status || "all"} onSelectionChange={key => setStatus(key === "all" ? "" : String(key) as RecordFilters["status"])}>
        <SelectItem id="all">{t("spellcast.allStatuses")}</SelectItem>
        {RECORD_STATUSES.map(value => <SelectItem key={value} id={value}>{t(`spellcast.recordStatus.${value}`)}</SelectItem>)}
      </Select>
      <Button type="submit" size="small" variant="secondary" disabled={loading || feedback.feedback === "running"}>
        <ActionFeedbackIcon icon={RefreshCw} feedback={feedback.feedback} spin />{t("spellcast.readRecords")}
      </Button>
      <label className="flex items-center gap-2 text-caption-1-regular text-text-secondary">
        <input type="checkbox" checked={includeArchived} onChange={event => setIncludeArchived(event.target.checked)} />{t("spellcast.includeArchived")}
      </label>
    </form>
    <p className="text-caption-1-regular text-text-tertiary">{t("spellcast.searchScope")}</p>
    {loading && <p role="status">{t("common.loading")}</p>}
    {error && <p role="alert" className="text-body-2-regular text-notification-error-foreground">{t(error)}</p>}
    {data && <>
      <div className="flex flex-wrap items-center gap-2">
        <p role="status" className="text-body-2-regular text-text-secondary">{t("spellcast.readResult", { count: data.records.length, query: applied.query || t("spellcast.noQuery") })}</p>
        <Button variant="ghost" size="small" aria-pressed={graph} onClick={() => setGraph(current => !current)}>{t("spellcast.relationships")}</Button>
      </div>
      {graph && <Suspense fallback={<p role="status">{t("common.loading")}</p>}>
        <RelationshipView records={data.records} objects={data.objects} projectId={projectId} label={label} onSelect={setSelectedId} />
      </Suspense>}
      {!data.records.length ? <p className="text-body-2-regular text-text-tertiary">{t("spellcast.empty")}</p> :
        <ul className="max-h-72 space-y-1 overflow-auto" aria-label={t("spellcast.records")}>
          {data.records.map(record => <li key={record.id}>
            <Button variant={record.id === selectedId ? "secondary" : "ghost"} size="small" className="w-full justify-start" onClick={() => setSelectedId(record.id)} aria-pressed={record.id === selectedId}>
              <span className="min-w-0 truncate">{record.title}</span>
              <span className="shrink-0 text-caption-1-regular text-text-tertiary">{t(`spellcast.recordStatus.${record.status}`)} · {t("spellcast.revision", { revision: record.revision })}{record.archived ? ` · ${t("spellcast.archived")}` : ""}</span>
            </Button>
          </li>)}
        </ul>}
      {selected && <RecordDetails key={`${projectId}:${selected.id}:${selected.revision}`} record={selected} reader={reader} />}
      {selected && renderEditor?.(selected)}
    </>}
  </div>;
}

function RecordDetails({ record, reader }: { record: SpellcastRecord; reader: ProjectReader }) {
  const { t, i18n } = useTranslation();
  const [history, setHistory] = useState<SpellcastHistory[] | null>(null);
  const [revision, setRevision] = useState("current");
  const [loading, setLoading] = useState(false);
  const [error, setError] = useState("");
  const alive = useRef(false);
  const reading = useRef(false);
  const feedback = useActionFeedback({ spin: true });
  useEffect(() => { alive.current = true; return () => { alive.current = false; }; }, []);
  const loadHistory = async () => {
    if (reading.current) return;
    reading.current = true; setLoading(true); setError("");
    try {
      const result = await reader.history(record.project_id, record.id);
      if (alive.current) setHistory([...result.history].sort((a, b) => b.revision - a.revision));
    } catch (cause) { if (alive.current) setError(spellcastErrorKey(cause)); throw cause; }
    finally { if (alive.current) { reading.current = false; setLoading(false); } }
  };
  const version = revision === "current" ? null : history?.find(item => String(item.revision) === revision);
  return <article className="space-y-3 rounded-lg border border-border-primary p-3" aria-label={t("spellcast.recordDetails")}>
    <div className="flex flex-wrap items-center gap-2">
      <h3 className="text-body-medium text-text-primary">{record.title}</h3>
      <Button variant="secondary" size="small" disabled={loading || feedback.feedback === "running"}
        onClick={() => { void feedback.start(loadHistory).catch(() => {}); }}>
        <ActionFeedbackIcon icon={RefreshCw} feedback={feedback.feedback} spin />{t("spellcast.history")}
      </Button>
    </div>
    {loading && <p role="status">{t("common.loading")}</p>}
    {error && <p role="alert" className="text-body-2-regular text-notification-error-foreground">{t(error)}</p>}
    {history && <Select size="sm" aria-label={t("spellcast.version")} selectedKey={revision} onSelectionChange={key => setRevision(String(key))}>
      <SelectItem id="current">{t("spellcast.currentVersion", { revision: record.revision })}</SelectItem>
      {history.map(item => <SelectItem key={item.revision} id={String(item.revision)}>{t("spellcast.revision", { revision: item.revision })} · {new Date(item.at_ms).toLocaleString(i18n.language)}</SelectItem>)}
    </Select>}
    {history?.length === 0 && <p className="text-caption-1-regular text-text-tertiary">{t("spellcast.noHistory")}</p>}
    <RecordBody record={version?.snapshot ?? record} />
  </article>;
}

function RecordBody({ record }: { record: SpellcastRecord }) {
  const { t } = useTranslation();
  const fields = ["goal", "scope", "result", "boundaries", "next_step"] as const;
  return <div className="space-y-3 text-body-2-regular text-text-primary">
    <p className="text-caption-1-regular text-text-secondary">{t("spellcast.revision", { revision: record.revision })} · {t(`spellcast.recordStatus.${record.status}`)}{record.archived ? ` · ${t("spellcast.archived")}` : ""}</p>
    <dl className="space-y-2">
      {fields.map(field => <div key={field}><dt className="text-text-secondary">{t(`spellcast.fields.${field}`)}</dt><dd className="whitespace-pre-wrap break-words">{record[field] || t("spellcast.notProvided")}</dd></div>)}
    </dl>
    <h4 className="text-body-medium">{t("spellcast.references")}</h4>
    <p className="text-caption-1-regular text-text-tertiary">{t("spellcast.referencesHint")}</p>
    {record.references.length ? <ul className="space-y-2">
      {record.references.map((reference, index) => <li key={index} className="break-all">
        <p>{reference.label}</p><p className="whitespace-pre-wrap text-text-secondary">{reference.uri}</p>
        <p className="text-caption-1-regular text-text-tertiary">{t("spellcast.referenceVersion", { version: reference.version || t("spellcast.notProvided") })}</p>
      </li>)}
    </ul> : <p className="text-text-tertiary">{t("spellcast.noReferences")}</p>}
  </div>;
}
