import { useEffect, useMemo, useRef, useState } from "react";
import { Button } from "@/components/base/buttons/button";
import { Input } from "@/components/base/input/input";
import { SettingsCard, SettingsSectionLabel } from "@/components/application/settings/settings-rows";
import { ipc, type ClaudeProfile, type ClaudeProfileCandidate, type ClaudeProfileDiscoverResult, type ClaudeProfileScanResult } from "@/lib/ipc";
import { pickDirectory } from "@/lib/platform";
import { isWeb } from "@/lib/transport";
import { errorText } from "@/lib/errors";
import { PSEUDO_LOCAL } from "./providers";
import { Badge } from "./CliChannelRow";
import type { CliConfigState } from "./useCliConfig";
import { ClaudeAccountSetupDialog } from "./ClaudeAccountSetupDialog";
import { ClaudeAccountQuota, useClaudeAccountQuotas } from "./ClaudeAccountQuota";

export function ClaudeProfilesSection({ cli }: { cli: CliConfigState }) {
  const { t, busy, mutate } = cli;
  const [pending, setPending] = useState(false);
  const change = <T,>(fn: () => Promise<T>) => mutate(async () => {
    setPending(true);
    try { return await fn(); }
    catch (error) {
      const message = errorText(error);
      const code = message.match(/claude_profile_([a-z_]+)/)?.[1];
      throw new Error(code ? t(`chat.claudeProfileErrors.${code}`, { defaultValue: message }) : message);
    }
    finally { setPending(false); }
  });
  const section = cli.config?.claude;
  const [directory, setDirectory] = useState(section?.claudeProfileScanRoot ?? "");
  const directoryEdited = useRef(false);
  const [scan, setScan] = useState<ClaudeProfileScanResult | null>(null);
  const [discovery, setDiscovery] = useState<ClaudeProfileDiscoverResult | null>(null);
  const [discoveryError, setDiscoveryError] = useState<string | null>(null);
  const [registeredPaths, setRegisteredPaths] = useState<string[]>([]);
  const [forgottenIds, setForgottenIds] = useState<string[]>([]);
  const pathKey = (path: string) => path.replace(/\\/g, "/").replace(/\/+$/, "").toLowerCase();
  useEffect(() => {
    if (isWeb) return;
    let active = true;
    void ipc.claudeProfileDiscover().then(result => { if (active) setDiscovery(result); }, error => {
      if (active) setDiscoveryError(errorText(error));
    });
    return () => { active = false; };
  }, []);
  const [commands, setCommands] = useState<Record<string, string>>({});
  const [copied, setCopied] = useState<string | null>(null);
  const disabled = busy || pending || isWeb;
  useEffect(() => {
    if (directoryEdited.current) return;
    const saved = section?.claudeProfileScanRoot ?? "";
    setDirectory(saved);
    setScan(current => current?.directory === saved ? current : null);
  }, [section?.claudeProfileScanRoot]);
  const selectDirectory = (path: string) => { directoryEdited.current = true; setDirectory(path); setScan(null); };
  const scanDirectory = () => change(async () => {
    setScan(null);
    const result = await ipc.claudeProfileScan(directory.trim());
    directoryEdited.current = false;
    setDirectory(result.directory);
    setScan(result);
  });
  const register = (path: string, profileName: string, create: boolean) => change(async () => {
    const profile = await ipc.claudeProfileRegister(path, profileName, create);
    setResumingAccount(profile);
    setRegisteredPaths(current => [...current, pathKey(profile.directory)]);
    setScan(current => current ? { ...current, canCreate: create ? false : current.canCreate, candidates: current.candidates.map(candidate => candidate.directory === path ? { ...candidate, registeredId: profile.id } : candidate) } : null);
    if (create) setCustomName("");
  });
  const [addingAccount, setAddingAccount] = useState(false);
  const [resumingAccount, setResumingAccount] = useState<ClaudeProfile | null>(null);
  const latestDraft = section?.claudeAccountDrafts?.at(-1);
  const [customName, setCustomName] = useState("");
  const [renamingId, setRenamingId] = useState<string | null>(null);
  const [renameValue, setRenameValue] = useState("");
  const localCustomName = section?.claudeLocalAccountName?.trim() || "";
  const localAccountName = localCustomName || t("settings.claudeProfileLocalAccount");
  const startRename = (id: string, currentName: string) => {
    setRenamingId(id);
    setRenameValue(currentName);
  };
  const cancelRename = () => {
    setRenamingId(null);
    setRenameValue("");
  };
  const saveRename = (id: string) => {
    const trimmed = renameValue.trim();
    if (id !== PSEUDO_LOCAL && !trimmed) return;
    void change(async () => {
      await ipc.claudeProfileRename(id, trimmed);
      setRenamingId(null);
      setRenameValue("");
    });
  };
  const renderRenameForm = (id: string, allowEmpty: boolean) => (
    <form
      className="flex flex-wrap items-end gap-2"
      onSubmit={(event) => {
        event.preventDefault();
        saveRename(id);
      }}
      onKeyDown={(event) => {
        if (event.key === "Escape") {
          event.stopPropagation();
          cancelRename();
        }
      }}
    >
      <Input
        size="small"
        className="min-w-[180px] flex-1"
        aria-label={t("settings.claudeProfileName")}
        placeholder={allowEmpty ? t("settings.claudeProfileRenameLocalPlaceholder") : undefined}
        value={renameValue}
        onChange={setRenameValue}
        isDisabled={disabled}
        autoFocus
      />
      <Button size="small" type="submit" disabled={disabled || (!allowEmpty && !renameValue.trim())}>{t("common.save")}</Button>
      <Button size="small" variant="secondary" type="button" disabled={disabled} onClick={cancelRename}>{t("common.cancel")}</Button>
    </form>
  );
  const knownPaths = new Set([
    ...registeredPaths,
    ...(section?.claudeAccountDrafts ?? []).map(profile => pathKey(profile.directory)),
    ...(section?.claudeProfiles ?? []).filter(profile => !forgottenIds.includes(profile.id)).map(profile => pathKey(profile.directory)),
    ...(discovery?.existing ? [pathKey(discovery.existing.directory)] : []),
  ]);
  const seen = new Set<string>();
  const available = (candidate: ClaudeProfileCandidate) => {
    const key = pathKey(candidate.directory);
    if (knownPaths.has(key) || seen.has(key) || (candidate.registeredId && !forgottenIds.includes(candidate.registeredId))) return false;
    seen.add(key);
    return true;
  };
  const discoveredCandidates = (discovery?.candidates ?? []).filter(available);
  const scannedCandidates = (scan?.candidates ?? []).filter(available);
  const existingDirectory = discovery?.existing?.directory ?? "";
  const activeProfiles = useMemo(
    () =>
      (section?.claudeProfiles ?? []).filter(
        profile => !forgottenIds.includes(profile.id) && pathKey(profile.directory) !== pathKey(existingDirectory),
      ),
    [section?.claudeProfiles, forgottenIds, existingDirectory],
  );
  const quotaAccountIds = useMemo(
    () => [
      ...(discovery?.existing ? [PSEUDO_LOCAL] : []),
      ...activeProfiles.map(profile => profile.id),
    ],
    [discovery?.existing, activeProfiles],
  );
  const { snapshots: quotaSnapshots, now: quotaNow } = useClaudeAccountQuotas(quotaAccountIds, !isWeb);
  const renderCandidate = (candidate: ClaudeProfileCandidate, automatic: boolean) => <div key={candidate.directory} className="flex flex-col gap-2 border-t border-border-button-default pt-3">
    <Input label={t("settings.claudeProfileName")} value={candidate.name} isDisabled={disabled} onChange={value => {
      const rename = (items: ClaudeProfileCandidate[]) => items.map(item => item.directory === candidate.directory ? { ...item, name: value } : item);
      if (automatic) setDiscovery(current => current ? { ...current, candidates: rename(current.candidates) } : null);
      else setScan(current => current ? { ...current, candidates: rename(current.candidates) } : null);
    }} />
    <code className="break-all text-caption-1-regular">{candidate.directory}</code>
    <p>{t(candidate.hasLoginFile ? "settings.claudeProfileLoginFileFound" : "settings.claudeProfileLoginFileMissing")}</p>
    <Button size="small" disabled={disabled || !!latestDraft || !candidate.name.trim()} onClick={() => void register(candidate.directory, candidate.name.trim(), false)}>{t("settings.claudeProfileImport")}</Button>
  </div>;
  return <section className="flex flex-col gap-2">
    <SettingsSectionLabel>{t("settings.claudeProfiles")}</SettingsSectionLabel>
    <SettingsCard><div className="flex flex-col gap-3 p-4">
      <p className="text-body-2-regular text-text-secondary">{t("settings.claudeProfilesHint")}</p>
      {isWeb && <p role="alert">{t("settings.claudeProfilesNativeOnly")}</p>}
      {discoveryError && <p role="alert">{t("settings.claudeProfileDiscoverError", { error: discoveryError })}</p>}
      {(discovery?.existing || activeProfiles.length > 0) && <div className="flex flex-col gap-3">
        {discovery?.existing && <div data-claude-account="local" className="flex flex-col gap-2.5 rounded-xl border border-border-button-default bg-background-secondary-default/40 p-3">
          {renamingId === PSEUDO_LOCAL ? renderRenameForm(PSEUDO_LOCAL, true) : (
            <div className="flex flex-wrap items-center justify-between gap-2">
              <div className="flex flex-wrap items-center gap-2">
                <span className="text-body-2-medium text-text-primary">{localAccountName}</span>
                <Badge>{t("settings.claudeProfileDefaultBadge")}</Badge>
                <Badge>{t("settings.claudeProfileExisting")}</Badge>
              </div>
              <Button size="small" variant="secondary" disabled={disabled} onClick={() => startRename(PSEUDO_LOCAL, localCustomName)}>{t("settings.claudeProfileRename")}</Button>
            </div>
          )}
          <code className="break-all text-caption-1-regular text-text-secondary">{discovery.existing.directory}</code>
          <p className="text-caption-1-regular text-text-secondary">{t("settings.claudeProfileExistingAccountHint")}</p>
          {discovery.existing.hasHistory && <p className="text-caption-1-regular text-text-secondary">{t("settings.claudeProfileHistoryFound")}</p>}
          {!isWeb && <ClaudeAccountQuota snapshot={quotaSnapshots[PSEUDO_LOCAL]} now={quotaNow} />}
        </div>}
        {activeProfiles.map(profile => <div key={profile.id} data-claude-account={profile.id} className="flex flex-col gap-2.5 rounded-xl border border-border-button-default bg-background-secondary-default/40 p-3">
          {renamingId === profile.id ? renderRenameForm(profile.id, false) : (
            <div className="flex flex-wrap items-center justify-between gap-2">
              <span className="text-body-2-medium text-text-primary">{profile.name}</span>
              <div className="flex flex-wrap items-center gap-2">
                <Button size="small" variant="secondary" disabled={disabled} onClick={() => startRename(profile.id, profile.name)}>{t("settings.claudeProfileRename")}</Button>
                <Button size="small" disabled={disabled} onClick={() => void change(async () => {
                  await ipc.claudeProfileForget(profile.id);
                  if (renamingId === profile.id) cancelRename();
                  setForgottenIds(current => [...current, profile.id]);
                  setRegisteredPaths(current => current.filter(path => path !== pathKey(profile.directory)));
                  setScan(current => current ? { ...current, candidates: current.candidates.map(candidate => candidate.registeredId === profile.id ? { ...candidate, registeredId: undefined } : candidate) } : null);
                })}>{t("settings.claudeProfileForget")}</Button>
              </div>
            </div>
          )}
          <code className="break-all text-caption-1-regular text-text-secondary">{profile.directory}</code>
          {!isWeb && <ClaudeAccountQuota snapshot={quotaSnapshots[profile.id]} now={quotaNow} />}
          <div>
            <p className="mb-2 text-caption-1-regular text-text-secondary">{t("settings.claudeProfileLoginHint")}</p>
            <div className="flex flex-wrap gap-2">
              <Button size="small" disabled={disabled} onClick={() => void change(() => ipc.claudeProfileOpenPowershell(profile.id))}>{t("settings.claudeProfileOpenPowershell")}</Button>
              <Button size="small" disabled={disabled} onClick={() => void change(async () => {
                setCopied(null);
                const command = await ipc.claudeProfileLoginCommand(profile.id);
                setCommands(current => ({ ...current, [profile.id]: command }));
                await navigator.clipboard.writeText(command);
                setCopied(profile.id);
              })}>{t("settings.claudeProfileCopyCommand")}</Button>
            </div>
            {copied === profile.id && <p role="status" className="mt-2 text-caption-1-regular text-text-secondary">{t("settings.claudeProfileCommandCopied")}</p>}
            {commands[profile.id] && <pre className="mt-2 whitespace-pre-wrap break-all text-caption-1-regular">{commands[profile.id]}</pre>}
          </div>
        </div>)}
      </div>}
      {!!discoveredCandidates.length && <div className="flex flex-col gap-2"><p>{t("settings.claudeProfileCandidates")}</p>{discoveredCandidates.map(candidate => renderCandidate(candidate, true))}</div>}
      <Button size="small" disabled={disabled} onClick={() => latestDraft ? setResumingAccount(latestDraft) : setAddingAccount(true)}>{t(latestDraft ? "settings.claudeAccountContinue" : "settings.claudeProfileAdd")}</Button>
      <p className="text-caption-1-regular text-text-secondary">{t("settings.claudeProfileCreateHint")}</p>
      <details><summary className="cursor-pointer text-body-2-regular">{t("settings.claudeProfileOtherDirectories")}</summary><div className="mt-3 flex flex-col gap-3">
      <Input label={t("settings.claudeProfileDirectory")} value={directory} onChange={selectDirectory} isDisabled={disabled} />
      <div className="flex flex-wrap gap-2">
        <Button size="small" disabled={disabled} onClick={() => void change(async () => { const path = await pickDirectory(t("settings.claudeProfileDirectory")); if (path) selectDirectory(path); })}>{t("settings.claudeProfileBrowse")}</Button>
        <Button size="small" disabled={disabled || !directory.trim()} onClick={() => void scanDirectory()}>{t("settings.claudeProfileScan")}</Button>
      </div>
      <p className="text-caption-1-regular text-text-secondary">{t("settings.claudeProfileScanHint")}</p>
      {scan && <div className="flex flex-col gap-2">
        <p>{t("settings.claudeProfileCandidates")}</p>
        {scan.truncated && <p role="status">{t("settings.claudeProfileScanTruncated")}</p>}
        {!scannedCandidates.length && <p>{t("settings.claudeProfileNoCandidates")}</p>}
        {scannedCandidates.map(candidate => renderCandidate(candidate, false))}
        {scan.canCreate && <>
          <Input label={t("settings.claudeProfileName")} value={customName} onChange={setCustomName} isDisabled={disabled} />
          <Button size="small" disabled={disabled || !!latestDraft || !customName.trim()} onClick={() => void register(scan.directory, customName.trim(), true)}>{t("settings.claudeProfileRegisterNew")}</Button>
        </>}
      </div>}
      </div></details>
      <p className="text-caption-1-regular text-text-secondary">{t("settings.claudeProfileForgetHint")}</p>
    </div></SettingsCard>
    {(addingAccount || resumingAccount) && <ClaudeAccountSetupDialog cli={cli} initialProfile={resumingAccount} onDraftResolved={(profile, abandoned) => {
      if (abandoned) {
        setRegisteredPaths(current => current.filter(path => path !== pathKey(profile.directory)));
        setScan(current => current ? { ...current, candidates: current.candidates.map(candidate => candidate.registeredId === profile.id ? { ...candidate, registeredId: undefined } : candidate) } : null);
      } else {
        setForgottenIds(current => current.filter(id => id !== profile.id));
      }
    }} onClose={() => { setAddingAccount(false); setResumingAccount(null); }} />}
  </section>;
}
