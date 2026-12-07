import { useRef, useState } from "react";
import { Button } from "@/components/base/buttons/button";
import { Input } from "@/components/base/input/input";
import { ModalShell } from "@/components/dialogs";
import { ipc, type ClaudeProfile } from "@/lib/ipc";
import { errorText } from "@/lib/errors";
import { openExternal } from "@/lib/platform";
import type { CliConfigState } from "./useCliConfig";

export function ClaudeAccountSetupDialog({ cli, initialProfile = null, onDraftResolved, onClose }: { cli: CliConfigState; initialProfile?: ClaudeProfile | null; onDraftResolved: (profile: ClaudeProfile, abandoned: boolean) => void; onClose: () => void }) {
  const { t } = cli;
  const [name, setName] = useState("");
  const [profile, setProfile] = useState<ClaudeProfile | null>(initialProfile);
  const [loggedIn, setLoggedIn] = useState(false);
  const [checked, setChecked] = useState(false);
  const [pending, setPending] = useState(false);
  const running = useRef(false);
  const [error, setError] = useState("");
  const [status, setStatus] = useState("");
  const [command, setCommand] = useState("");
  const run = async (operation: () => Promise<unknown>, success: string) => {
    if (running.current) return;
    running.current = true;
    setPending(true); setError(""); setStatus("");
    try { await operation(); setStatus(success); }
    catch (reason) {
      const message = errorText(reason);
      const code = message.match(/claude_profile_([a-z_]+)/)?.[1];
      setError(code ? t(`chat.claudeProfileErrors.${code}`, { defaultValue: message }) : message);
    } finally { running.current = false; setPending(false); }
  };
  // Native config changes are published on engine-config://changed. A failed
  // check or terminal launch stays local to this dialog.
  const create = () => run(async () => {
    const created = await ipc.claudeProfileCreate(name.trim());
    setProfile(created);
    await ipc.claudeProfileOpenPowershell(created.id);
  }, t("settings.claudeAccountLoginOpened"));
  const checkLogin = () => run(async () => {
    setChecked(false);
    if (profile) {
      const confirmed = await ipc.claudeProfileCheckLogin(profile.id);
      setLoggedIn(confirmed); setChecked(true);
      if (confirmed) onDraftResolved(profile, false);
    }
  }, "");
  const abandon = () => run(async () => {
    if (!profile) return;
    await ipc.claudeProfileDiscardDraft(profile.id);
    onDraftResolved(profile, true);
    onClose();
  }, "");
  const disabled = pending || cli.busy;
  return <ModalShell label={t("settings.claudeProfileAdd")} onClose={() => { if (!running.current) onClose(); }} className="max-h-[calc(100vh-48px)] w-[640px] max-w-[calc(100vw-32px)] overflow-y-auto p-6">
    <div className="flex flex-col gap-4 text-body-2-regular">
      <h2 className="text-title-3-medium">{t("settings.claudeProfileAdd")}</h2>
      {!profile ? <>
        <Input label={t("settings.claudeProfileName")} value={name} onChange={setName} isDisabled={disabled} />
        <p className="text-text-secondary">{t("settings.claudeAccountAllocateHint")}</p>
        <Button disabled={disabled || !name.trim()} onClick={() => void create()}>{t("settings.claudeAccountAllocate")}</Button>
      </> : <>
        <p>{profile.name}</p>
        <p role="status">{t(loggedIn ? "settings.claudeAccountLoggedIn" : checked ? "settings.claudeAccountNotLoggedIn" : "settings.claudeAccountPending")}</p>
        {!loggedIn && <>
          <p>{t("settings.claudeAccountFinishHint")}</p>
          <div className="flex flex-wrap gap-2">
            <Button disabled={disabled} onClick={() => void checkLogin()}>{t("settings.claudeAccountCheckLogin")}</Button>
            <Button variant="secondary" disabled={disabled} onClick={() => void run(() => ipc.claudeProfileOpenPowershell(profile.id), t("settings.claudeAccountLoginOpened"))}>{t("settings.claudeAccountReopen")}</Button>
          </div>
          <p className="text-text-secondary">{t("settings.claudeAccountAbandonHint")}</p>
          <Button variant="secondary" disabled={disabled} onClick={() => void abandon()}>{t("settings.claudeAccountAbandon")}</Button>
        </>}
      </>}
      <details><summary className="cursor-pointer">{t("settings.claudeAccountAdvanced")}</summary><div className="mt-3 flex flex-col gap-3">
        <p>{t("settings.claudeAccountIsolation")}</p>
        <button type="button" className="self-start text-text-brand-primary underline" onClick={() => openExternal("https://code.claude.com/docs/en/authentication#log-in-with-multiple-accounts")}>{t("settings.claudeAccountDocs")}</button>
        {profile && <>
        <div><p>CLAUDE_CONFIG_DIR</p><code className="break-all">{profile.directory}</code></div>
        <p>{t("settings.claudeProfileCreateHint")}</p>
        <div><code>claude auth login</code><p>{t("settings.claudeAccountLoginSteps")}</p></div>
        <div className="flex flex-wrap gap-2">
          <Button variant="secondary" disabled={disabled} onClick={() => void run(async () => {
            const value = await ipc.claudeProfileLoginCommand(profile.id);
            setCommand(value);
            await navigator.clipboard.writeText(value);
          }, t("settings.claudeProfileCommandCopied"))}>{t("settings.claudeProfileCopyCommand")}</Button>
        </div>
        {command && <pre className="whitespace-pre-wrap break-all text-caption-1-regular">{command}</pre>}
        <div><code>claude auth status</code><p>{t("settings.claudeAccountVerifyHint")}</p></div>
        <div className="flex flex-col gap-2 border-t border-border-button-default pt-3">
          <code>claude setup-token</code>
          <p className="text-text-secondary">{t("settings.claudeAccountTokenHint")}</p>
          <Button variant="secondary" disabled={disabled} onClick={() => void run(() => ipc.claudeProfileOpenPowershell(profile.id, "setup-token"), t("settings.claudeAccountTokenOpened"))}>{t("settings.claudeAccountSetupToken")}</Button>
        </div>
        </>}
      </div></details>
      {error && <p role="alert" className="text-text-error-primary">{error}</p>}
      {status && <p role="status">{status}</p>}
      <div className="flex justify-end"><Button variant={loggedIn ? "primary" : "secondary"} disabled={disabled} onClick={onClose}>{t(profile ? loggedIn ? "settings.claudeAccountDone" : "settings.claudeAccountLater" : "common.cancel")}</Button></div>
    </div>
  </ModalShell>;
}
