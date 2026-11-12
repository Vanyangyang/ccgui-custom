import { useEffect, useRef, useState } from "react";
import { useTranslation } from "react-i18next";
import RefreshCw from "lucide-react/dist/esm/icons/refresh-cw";
import Plus from "lucide-react/dist/esm/icons/plus";
import { ActionFeedbackIcon, useActionFeedback } from "@/components/base/action-feedback";
import { Button } from "@/components/base/buttons/button";
import { Select, SelectItem } from "@/components/base/select/select";
import { SettingsSectionLabel } from "@/components/application/settings/settings-rows";
import { errorText } from "@/lib/errors";
import { isWeb } from "@/lib/transport";
import { taskWorkspaceAccess, type TaskWorkspaceAccessCatalog } from "@/lib/task-workspace-access";

const reasonKeys = {
  unregistered: "settings.taskAccessUnregistered", archived: "settings.taskAccessArchived",
  remote: "settings.taskAccessRemote", missing: "settings.taskAccessMissing",
  changed: "settings.taskAccessChanged", reference: "settings.taskAccessReference",
  invalid_metadata: "settings.taskAccessInvalidMetadata", same_workspace: "settings.taskAccessSame",
} as const;

export function TaskWorkspaceAccess() {
  const { t } = useTranslation();
  const [catalog, setCatalog] = useState<TaskWorkspaceAccessCatalog>({ workspaces: [], grants: [] });
  const [parent, setParent] = useState("");
  const [target, setTarget] = useState("");
  const [busy, setBusy] = useState(!isWeb);
  const [error, setError] = useState<string | null>(null);
  const [notice, setNotice] = useState("");
  const pending = useRef(false);
  const generation = useRef(0);
  const refresh = useActionFeedback({ spin: true });
  const grant = useActionFeedback();
  const reason = (code: string | null) => t(code && Object.hasOwn(reasonKeys, code)
    ? reasonKeys[code as keyof typeof reasonKeys] : "settings.taskAccessUnavailable");

  useEffect(() => {
    const token = ++generation.current;
    if (!isWeb) {
      pending.current = true;
      setBusy(true);
      void taskWorkspaceAccess.list().then(value => {
        if (generation.current === token) { setCatalog(value); setError(null); }
      }).catch(cause => {
        if (generation.current === token) setError(errorText(cause));
      }).finally(() => {
        if (generation.current === token) { pending.current = false; setBusy(false); }
      });
    }
    return () => { generation.current++; };
  }, []);

  const run = async (action: (active: () => boolean) => Promise<boolean>): Promise<boolean> => {
    if (isWeb || pending.current) return false;
    pending.current = true;
    const token = generation.current;
    const active = () => generation.current === token;
    setBusy(true); setError(null); setNotice("");
    try { return await action(active); }
    catch (cause) { if (active()) setError(errorText(cause)); throw cause; }
    finally { if (active()) { pending.current = false; setBusy(false); } }
  };
  const source = catalog.workspaces.find(workspace => workspace.id === parent);
  const destination = catalog.workspaces.find(workspace => workspace.id === target);
  const duplicate = catalog.grants.some(item => item.available && item.parentWorkspaceId === parent && item.targetWorkspaceId === target);
  const valid = source?.available && destination?.available && destination.targetAllowed && parent !== target && !duplicate;
  const add = () => {
    if (!valid || pending.current || grant.feedback === "running") return;
    let succeeded = false;
    void grant.start(() => run(async active => {
      const result = await taskWorkspaceAccess.grant(parent, target);
      if (!active()) return false;
      setCatalog(result.catalog);
      if (!result.granted) { setNotice(t("settings.taskAccessCancelled")); return false; }
      const confirmed = await taskWorkspaceAccess.list();
      if (!active()) return false;
      setCatalog(confirmed);
      succeeded = confirmed.grants.some(item => item.available && item.parentWorkspaceId === parent && item.targetWorkspaceId === target);
      if (!succeeded) throw new Error(t("settings.taskAccessNotConfirmed"));
      setNotice(t("settings.taskAccessGranted"));
      return true;
    }), () => !succeeded).catch(() => {});
  };

  return <section className="flex min-w-0 flex-col gap-3 px-3" aria-label={t("settings.taskAccessTitle")}>
    <SettingsSectionLabel>{t("settings.taskAccessTitle")}</SettingsSectionLabel>
    <p className="text-body-2-regular text-text-secondary">{t("settings.taskAccessDescription")}</p>
    <p className="text-body-2-regular text-text-secondary">{t("settings.taskAccessRevokeNote")}</p>
    {isWeb ? <p className="text-body-2-regular text-text-secondary">{t("settings.taskAccessLocalOnly")}</p> : <>
      <p className="text-body-2-regular text-text-secondary">{t("settings.taskAccessRegisterFirst")}</p>
      <div className="grid min-w-0 gap-3 sm:grid-cols-2">
        {([false, true] as const).map(isTarget => <div key={String(isTarget)} className="flex min-w-0 flex-col gap-1">
          <span className="text-body-2-medium text-text-primary">{t(isTarget ? "settings.taskAccessTarget" : "settings.taskAccessSource")}</span>
          <Select aria-label={t(isTarget ? "settings.taskAccessTarget" : "settings.taskAccessSource")}
            placeholder={t("settings.taskAccessChoose")} selectedKey={(isTarget ? target : parent) || null}
            onSelectionChange={key => (isTarget ? setTarget : setParent)(String(key ?? ""))} isDisabled={busy}
            disabledKeys={catalog.workspaces.filter(item => !item.available || (isTarget && (!item.targetAllowed || item.id === parent))).map(item => item.id)}>
            {catalog.workspaces.map(item => {
              const unavailable = !item.available ? reason(item.reason) : isTarget && item.id === parent ? reason("same_workspace")
                : isTarget && !item.targetAllowed ? reason(item.targetReason) : null;
              const label = `${item.label} — ${item.path}${unavailable ? ` (${unavailable})` : ""}`;
              return <SelectItem key={item.id} id={item.id} textValue={label}><span className="[overflow-wrap:anywhere]">{label}</span></SelectItem>;
            })}
          </Select>
        </div>)}
      </div>
      <div className="flex flex-wrap items-center gap-2">
        <Button size="small" disabled={busy || !valid || grant.feedback === "running"} onClick={add}>
          <ActionFeedbackIcon icon={Plus} feedback={grant.feedback} />{t("settings.taskAccessGrant")}
        </Button>
        <Button size="small" variant="secondary" disabled={busy || refresh.feedback === "running"} onClick={() => {
          if (pending.current) return;
          void refresh.start(() => run(async active => {
            const value = await taskWorkspaceAccess.list(); if (active()) setCatalog(value); return active();
          })).catch(() => {});
        }}><ActionFeedbackIcon icon={RefreshCw} feedback={refresh.feedback} spin />{t("settings.taskAccessRefresh")}</Button>
      </div>
      <div className="min-h-10 text-body-2-regular [overflow-wrap:anywhere]" aria-live="polite">
        {error ? <p role="alert" className="text-text-error-primary">{error}</p> :
          <p role="status" className="text-text-secondary">{busy ? t("common.loading") : notice || (duplicate ? t("settings.taskAccessDuplicate") : "")}</p>}
      </div>
      <ul className="flex min-w-0 flex-col gap-3">
        {catalog.grants.map(item => <li key={item.id} className="flex min-w-0 flex-wrap items-center justify-between gap-2 rounded-lg border border-border-secondary p-3">
          <div className="min-w-0 flex-1 text-body-2-regular [overflow-wrap:anywhere]">
            <p className="text-text-primary">{item.parentPath} → {item.targetPath}</p>
            <p className="text-text-secondary">{item.available ? t("settings.taskAccessActive") : reason(item.reason)}</p>
          </div>
          <Button size="small" variant="secondary" disabled={busy} aria-label={t("settings.taskAccessRevokePair", { source: item.parentPath, target: item.targetPath })}
            onClick={() => void run(async active => {
              const value = await taskWorkspaceAccess.revoke(item.id);
              if (active()) { setCatalog(value); setNotice(t("settings.taskAccessRevoked")); }
              return active();
            }).catch(() => {})}>{t("settings.taskAccessRevoke")}</Button>
        </li>)}
      </ul>
      {!catalog.grants.length && <p className="text-body-2-regular text-text-secondary">{t("settings.taskAccessEmpty")}</p>}
    </>}
  </section>;
}
