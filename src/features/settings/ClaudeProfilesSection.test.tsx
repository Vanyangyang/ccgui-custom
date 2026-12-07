import { act } from 'react';
import { createRoot } from 'react-dom/client';
import { afterEach, beforeEach, expect, it, vi } from 'vitest';
import i18n from '@/lib/i18n';
import { listenClaudeQuotaChanged } from '@/lib/events';
import { ipc, type ClaudeQuotaSnapshot } from '@/lib/ipc';
import { pickDirectory } from '@/lib/platform';
import { PSEUDO_LOCAL } from './providers';
import { ClaudeProfilesSection } from './ClaudeProfilesSection';
import type { CliConfigState } from './useCliConfig';
const transport = vi.hoisted(() => ({ web: false }));
vi.mock('@/lib/transport', () => ({ get isWeb() { return transport.web; } }));
vi.mock('@/lib/platform', () => ({ pickDirectory: vi.fn(), openExternal: vi.fn() }));
vi.mock('@/features/browser/occlusion', () => ({ useBrowserOcclusion: vi.fn() }));
vi.mock('@/lib/events', () => ({ listenClaudeQuotaChanged: vi.fn(async () => () => {}) }));
vi.mock('@/lib/ipc', () => ({ ipc: { claudeProfileScan: vi.fn(), claudeProfileRegister: vi.fn(), claudeProfileRename: vi.fn(), claudeProfileForget: vi.fn(), claudeProfileDiscardDraft: vi.fn(), claudeProfileDiscover: vi.fn(), claudeProfileCreate: vi.fn(), claudeProfileCheckLogin: vi.fn(), claudeProfileOpenPowershell: vi.fn(), claudeProfileLoginCommand: vi.fn(), claudeQuotaRead: vi.fn() } }));
Object.assign(globalThis, { IS_REACT_ACT_ENVIRONMENT: true });
let container: HTMLDivElement;
let root: ReturnType<typeof createRoot>;
let error: string | undefined;
let cli: CliConfigState;
const click = async (label: string) => { await act(async () => { const button = [...container.querySelectorAll('button')].find(b => b.textContent === label); expect(button).toBeTruthy(); button!.click(); }); };
const dialog = () => document.body.querySelector('[role="dialog"]')!;
const clickDialog = async (label: string) => { await act(async () => { const button = [...dialog().querySelectorAll('button')].find(b => b.textContent === label); expect(button).toBeTruthy(); button!.click(); }); };
const enter = async (input: HTMLInputElement, value: string) => { await act(async () => {
  Object.getOwnPropertyDescriptor(HTMLInputElement.prototype, 'value')!.set!.call(input, value);
  input.dispatchEvent(new Event('input', { bubbles: true }));
}); };
beforeEach(async () => {
  vi.resetAllMocks(); error = undefined; transport.web = false;
  vi.mocked(ipc.claudeProfileDiscover).mockResolvedValue({ candidates: [] });
  vi.mocked(ipc.claudeQuotaRead).mockResolvedValue({ status: 'unavailable', windows: {}, errorCode: 'not_loaded' });
  vi.mocked(listenClaudeQuotaChanged).mockResolvedValue(() => {});
  await i18n.changeLanguage('en');
  container = document.createElement('div'); document.body.appendChild(container); root = createRoot(container);
  cli = { t: i18n.t.bind(i18n), busy: false, mutate: async (fn: () => Promise<unknown>) => {
    try { return await fn(); } catch (reason) { error = (reason as Error).message; return undefined; }
  }, config: { claude: { claudeProfileScanRoot: 'C:/profiles', claudeProfiles: [{ id: 'a', name: 'A', directory: 'C:/profiles/a' }] } } } as unknown as CliConfigState;
  await act(async () => root.render(<ClaudeProfilesSection cli={cli} />));
});
afterEach(async () => { await act(async () => root.unmount()); container.remove(); });
it('restores only the path, scans explicitly and permits renaming before import', async () => {
  expect(container.querySelector<HTMLInputElement>('details input')!.value).toBe('C:/profiles');
  expect(ipc.claudeProfileScan).not.toHaveBeenCalled();
  vi.mocked(ipc.claudeProfileScan).mockResolvedValue({ directory: 'C:/profiles', candidates: [{ directory: 'C:/profiles/b/.claude', name: '.claude', hasLoginFile: true }], canCreate: false, truncated: true });
  await click('Scan / rescan directory');
  expect(ipc.claudeProfileScan).toHaveBeenCalledWith('C:/profiles');
  expect(ipc.claudeProfileRegister).not.toHaveBeenCalled();
  expect(container.textContent).toContain('Login file found. Check sign-in status in the official CLI.');
  expect(container.textContent).toContain('Results were limited');
  await enter([...container.querySelectorAll('input')].find(input => input.value === '.claude')!, 'Account B');
  vi.mocked(ipc.claudeProfileRegister).mockResolvedValue({ id: 'b', name: 'Account B', directory: 'C:/profiles/b/.claude' });
  await click('Import account');
  expect(ipc.claudeProfileRegister).toHaveBeenCalledWith('C:/profiles/b/.claude', 'Account B', false);
  expect(container.textContent).not.toContain('Import account');
  expect(dialog().textContent).toContain('Pending sign-in');
  expect(ipc.claudeProfileOpenPowershell).not.toHaveBeenCalled();
  vi.mocked(ipc.claudeProfileCheckLogin).mockResolvedValueOnce(true);
  await clickDialog('Check sign-in status');
  expect(ipc.claudeProfileCheckLogin).toHaveBeenCalledWith('b');
  expect(dialog().textContent).toContain('Signed in');
});
it('immediately makes a forgotten scanned profile available for import again', async () => {
  vi.mocked(ipc.claudeProfileScan).mockResolvedValue({ directory: 'C:/profiles', candidates: [{ directory: 'C:/profiles/a', name: 'A', hasLoginFile: true, registeredId: 'a' }], canCreate: false, truncated: false });
  await click('Scan / rescan directory');
  expect(container.textContent).not.toContain('Import account');
  await click('Remove account from CCGUI');
  expect(ipc.claudeProfileForget).toHaveBeenCalledWith('a');
  expect(ipc.claudeProfileDiscardDraft).not.toHaveBeenCalled();
  expect(container.textContent).not.toContain('Already registered');
  expect(container.textContent).toContain('Import account');
});
it('does not overwrite a user-entered path when saved configuration arrives later', async () => {
  await enter(container.querySelector<HTMLInputElement>('details input')!, 'C:/typing');
  cli.config!.claude!.claudeProfileScanRoot = 'C:/late-saved';
  await act(async () => root.render(<ClaudeProfilesSection cli={{ ...cli }} />));
  expect(container.querySelector<HTMLInputElement>('details input')!.value).toBe('C:/typing');
  expect(ipc.claudeProfileScan).not.toHaveBeenCalled();
});
it('clears old candidates when a rescan fails', async () => {
  vi.mocked(ipc.claudeProfileScan).mockResolvedValueOnce({ directory: 'C:/profiles', candidates: [{ directory: 'C:/profiles/b', name: 'B', hasLoginFile: false }], canCreate: false, truncated: false });
  await click('Scan / rescan directory');
  expect(container.textContent).toContain('Import account');
  vi.mocked(ipc.claudeProfileScan).mockRejectedValueOnce('claude_profile_directory_invalid');
  await click('Scan / rescan directory');
  expect(container.textContent).not.toContain('Import account');
  expect(error).toBe(i18n.t('chat.claudeProfileErrors.directory_invalid'));
});
it('picks and scans an empty directory, preserves results after persistence and invalidates them on edits', async () => {
  vi.mocked(pickDirectory).mockResolvedValue('C:/new');
  await click('Choose directory');
  vi.mocked(ipc.claudeProfileScan).mockResolvedValue({ directory: 'C:/new', candidates: [], canCreate: true, truncated: false });
  await click('Scan / rescan directory');
  cli.config!.claude!.claudeProfileScanRoot = 'C:/new';
  await act(async () => root.render(<ClaudeProfilesSection cli={{ ...cli }} />));
  await enter([...container.querySelectorAll<HTMLInputElement>('details input')][1], 'New');
  vi.mocked(ipc.claudeProfileRegister).mockResolvedValue({ id: 'new', name: 'New', directory: 'C:/new' });
  await click('Add account using this directory');
  expect(ipc.claudeProfileRegister).toHaveBeenCalledWith('C:/new', 'New', true);
  expect(dialog().textContent).toContain('Pending sign-in');
  expect(ipc.claudeProfileOpenPowershell).not.toHaveBeenCalled();
  await clickDialog('Finish later');
  await enter(container.querySelector<HTMLInputElement>('details input')!, 'C:/other');
  expect(container.textContent).not.toContain('Discovered account configurations');
});
it('uses backend commands for PowerShell and clipboard without egress controls', async () => {
  const writeText = vi.fn().mockResolvedValue(undefined);
  Object.defineProperty(navigator, 'clipboard', { configurable: true, value: { writeText } });
  const command = 'backend protected proxy command';
  vi.mocked(ipc.claudeProfileLoginCommand).mockResolvedValue(command);
  await click('Copy login command');
  expect(ipc.claudeProfileLoginCommand).toHaveBeenCalledWith('a');
  expect(writeText).toHaveBeenCalledWith(command);
  expect(container.textContent).toContain(command);
  expect(container.textContent).toContain('Login command copied.');
  await click('Open Windows PowerShell');
  expect(ipc.claudeProfileOpenPowershell).toHaveBeenCalledWith('a');
  expect(container.textContent).not.toMatch(/public IP|verification URL|egress settings/i);
});
it.each(['directory_invalid', 'directory_in_use', 'directory_not_profile', 'powershell_failed', 'proxy_unavailable', 'protection_required', 'settings_unverified', 'login_required', 'onboarding_in_progress'])('translates backend %s errors in both languages', async code => {
  for (const language of ['en', 'zh']) {
    await act(async () => { await i18n.changeLanguage(language); root.render(<ClaudeProfilesSection cli={{ ...cli }} />); });
    vi.mocked(ipc.claudeProfileOpenPowershell).mockRejectedValueOnce(`claude_profile_${code}`);
    await click(i18n.t('settings.claudeProfileOpenPowershell'));
    expect(error).toBe(i18n.t(`chat.claudeProfileErrors.${code}`));
    expect(error).not.toContain('claude_profile_');
  }
});

it('discovers on mount without scanning, mutating, or requesting login for the existing configuration', async () => {
  expect(ipc.claudeProfileDiscover).toHaveBeenCalledTimes(1);
  expect(ipc.claudeProfileScan).not.toHaveBeenCalled();
  expect(ipc.claudeProfileRegister).not.toHaveBeenCalled();
  expect(ipc.claudeProfileCreate).not.toHaveBeenCalled();
  vi.mocked(ipc.claudeProfileDiscover).mockResolvedValue({ existing: { directory: 'C:/local/.claude', hasSettings: true, hasHistory: true, hasLoginFile: false }, candidates: [] });
  await act(async () => root.render(<ClaudeProfilesSection key="existing" cli={{ ...cli, config: { ...cli.config!, claude: { ...cli.config!.claude!, claudeProfiles: [] } } }} />));
  expect(container.textContent).toContain('Existing local configuration');
  expect(container.textContent).toContain('C:/local/.claude');
  expect(container.textContent).toContain('Existing conversation history found.');
  expect(container.textContent).not.toMatch(/No login file|login is still needed|Copy login command|Import account/);
});
it.each([
  ['en', 'Claude accounts', 'Account name', 'Add account'],
  ['zh', 'Claude 账号', '账号名称', '添加账号'],
])('creates an account by name with the %s account labels', async (language, title, label, action) => {
  await act(async () => { await i18n.changeLanguage(language); root.render(<ClaudeProfilesSection cli={{ ...cli }} />); });
  expect(container.textContent).toContain(title);
  await click(action);
  expect(ipc.claudeProfileCreate).not.toHaveBeenCalled();
  expect(dialog().querySelector('label')?.textContent).toBe(label);
  await enter(dialog().querySelector('input')!, ' New account ');
  vi.mocked(ipc.claudeProfileCreate).mockResolvedValue({ id: 'new', name: 'New account', directory: 'D:/actual/allocated-account' });
  await clickDialog(i18n.t('settings.claudeAccountAllocate'));
  expect(ipc.claudeProfileCreate).toHaveBeenCalledWith('New account');
  expect(ipc.claudeProfileScan).not.toHaveBeenCalled();
  expect(ipc.claudeProfileRegister).not.toHaveBeenCalled();
  expect(dialog().textContent).toContain('D:/actual/allocated-account');
  expect(dialog().textContent).toContain('CLAUDE_CONFIG_DIR');
  expect(dialog().textContent).toContain('claude auth login');
  expect(dialog().textContent).toContain('claude auth status');
  expect(dialog().querySelector('input')).toBeNull();
  expect(ipc.claudeProfileOpenPowershell).toHaveBeenCalledWith('new');
});
it('cancels before confirmation without creating an account or launching Claude', async () => {
  await click('Add account');
  await enter(dialog().querySelector('input')!, 'Cancelled');
  await clickDialog(i18n.t('common.cancel'));
  expect(dialog()).toBeNull();
  expect(ipc.claudeProfileCreate).not.toHaveBeenCalled();
  expect(ipc.claudeProfileOpenPowershell).not.toHaveBeenCalled();
  await click('Add account');
  expect(dialog().querySelector<HTMLInputElement>('input')!.value).toBe('');
});
it('keeps login, token and clipboard feedback in the dialog using the created ID', async () => {
  await click('Add account');
  await enter(dialog().querySelector('input')!, 'New');
  vi.mocked(ipc.claudeProfileCreate).mockResolvedValue({ id: 'created-id', name: 'New', directory: 'D:/real' });
  await clickDialog(i18n.t('settings.claudeAccountAllocate'));
  expect(ipc.claudeProfileOpenPowershell).toHaveBeenCalledWith('created-id');
  await clickDialog('Reopen PowerShell');
  expect(ipc.claudeProfileOpenPowershell).toHaveBeenLastCalledWith('created-id');
  expect(dialog().textContent).toContain(i18n.t('settings.claudeAccountLoginOpened'));
  const advanced = dialog().querySelector('details')!;
  expect(advanced.open).toBe(false);
  expect(advanced.textContent).toContain('D:/real');
  expect(advanced.textContent).toContain('claude auth login');
  expect(advanced.textContent).toContain('Copy login command');
  expect(advanced.textContent).toContain('Official multi-account documentation');
  await act(async () => advanced.querySelector('summary')!.click());
  expect(advanced.open).toBe(true);
  await clickDialog(i18n.t('settings.claudeAccountSetupToken'));
  expect(ipc.claudeProfileOpenPowershell).toHaveBeenLastCalledWith('created-id', 'setup-token');
  expect(dialog().textContent).toContain(i18n.t('settings.claudeAccountTokenHint'));
  expect(dialog().textContent).toContain(i18n.t('settings.claudeAccountTokenOpened'));
  const writeText = vi.fn().mockResolvedValue(undefined);
  Object.defineProperty(navigator, 'clipboard', { configurable: true, value: { writeText } });
  vi.mocked(ipc.claudeProfileLoginCommand).mockResolvedValue('backend protected login');
  await clickDialog('Copy login command');
  expect(ipc.claudeProfileLoginCommand).toHaveBeenCalledWith('created-id');
  expect(writeText).toHaveBeenCalledWith('backend protected login');
  expect(dialog().textContent).toContain('Login command copied.');
  writeText.mockRejectedValueOnce(new Error('clipboard denied'));
  await clickDialog('Copy login command');
  expect(dialog().querySelector('[role="alert"]')?.textContent).toBe('clipboard denied');
  expect(dialog().textContent).not.toContain('Login command copied.');
  vi.mocked(ipc.claudeProfileOpenPowershell).mockRejectedValueOnce('claude_profile_powershell_failed');
  await clickDialog(i18n.t('settings.claudeAccountSetupToken'));
  expect(dialog().querySelector('[role="alert"]')?.textContent).toBe(i18n.t('chat.claudeProfileErrors.powershell_failed'));
});
it('shows creation failures inside the dialog and permits retry', async () => {
  await click('Add account');
  await enter(dialog().querySelector('input')!, 'Retry');
  vi.mocked(ipc.claudeProfileCreate).mockRejectedValueOnce('claude_profile_directory_invalid');
  await clickDialog(i18n.t('settings.claudeAccountAllocate'));
  expect(dialog().querySelector('[role="alert"]')?.textContent).toBe(i18n.t('chat.claudeProfileErrors.directory_invalid'));
  expect(dialog().querySelector<HTMLInputElement>('input')!.value).toBe('Retry');
  vi.mocked(ipc.claudeProfileCreate).mockResolvedValueOnce({ id: 'retry', name: 'Retry', directory: 'D:/retry' });
  await clickDialog(i18n.t('settings.claudeAccountAllocate'));
  expect(dialog().querySelector('[role="alert"]')).toBeNull();
  expect(dialog().textContent).toContain('D:/retry');
});
it('preserves the created account when PowerShell fails and supports retry, false and true checks', async () => {
  await click('Add account');
  await enter(dialog().querySelector('input')!, 'New');
  vi.mocked(ipc.claudeProfileCreate).mockResolvedValue({ id: 'new', name: 'New', directory: 'D:/real' });
  vi.mocked(ipc.claudeProfileOpenPowershell).mockRejectedValueOnce('claude_profile_powershell_failed');
  await clickDialog(i18n.t('settings.claudeAccountAllocate'));
  expect(dialog().textContent).toContain('Pending sign-in');
  expect(dialog().querySelector('[role="alert"]')?.textContent).toBe(i18n.t('chat.claudeProfileErrors.powershell_failed'));
  expect(dialog().querySelector('input')).toBeNull();
  await clickDialog('Reopen PowerShell');
  expect(ipc.claudeProfileCreate).toHaveBeenCalledTimes(1);
  expect(ipc.claudeProfileOpenPowershell).toHaveBeenLastCalledWith('new');
  vi.mocked(ipc.claudeProfileCheckLogin).mockResolvedValueOnce(false);
  await clickDialog('Check sign-in status');
  expect(ipc.claudeProfileCheckLogin).toHaveBeenCalledWith('new');
  expect(dialog().querySelector('[role="status"]')?.textContent).toBe(i18n.t('settings.claudeAccountNotLoggedIn'));
  expect(dialog().textContent).toContain('Finish later');
  vi.mocked(ipc.claudeProfileCheckLogin).mockRejectedValueOnce('claude_profile_login_check_failed');
  await clickDialog('Check sign-in status');
  expect(dialog().querySelector('[role="alert"]')?.textContent).toBe(i18n.t('chat.claudeProfileErrors.login_check_failed'));
  vi.mocked(ipc.claudeProfileCheckLogin).mockResolvedValueOnce(true);
  await clickDialog('Check sign-in status');
  expect(dialog().querySelector('[role="status"]')?.textContent).toBe('Signed in');
  await clickDialog('Done');
  expect(dialog()).toBeNull();
});
it('resumes only the latest draft from the primary action without draft account rows', async () => {
  cli.config!.claude!.claudeAccountDrafts = [
    { id: 'older', name: 'Older draft', directory: 'C:/older' },
    { id: 'latest', name: 'Latest draft', directory: 'C:/latest' },
  ];
  await act(async () => root.render(<ClaudeProfilesSection cli={{ ...cli }} />));
  expect(container.textContent).not.toContain('Pending sign-in');
  expect(container.textContent).not.toContain('Latest draft');
  expect(container.textContent).not.toContain('Older draft');
  expect(container.textContent).toContain('C:/profiles/a');
  expect([...container.querySelectorAll('button')].filter(button => button.textContent === 'Continue previous sign-in')).toHaveLength(1);
  expect([...container.querySelectorAll('button')].some(button => button.textContent === 'Add account')).toBe(false);
  await click('Continue previous sign-in');
  expect(dialog().textContent).toContain('Pending sign-in');
  expect(dialog().querySelector('input')).toBeNull();
  expect(dialog().querySelector('details')!.open).toBe(false);
  expect(dialog().querySelector('details')!.textContent).toContain('C:/latest');
  expect(ipc.claudeProfileCreate).not.toHaveBeenCalled();
  expect(ipc.claudeProfileOpenPowershell).not.toHaveBeenCalled();
  await clickDialog('Finish later');
  expect(dialog()).toBeNull();
});
it('deduplicates automatic, scanned, existing and registered directories', async () => {
  const candidate = { directory: 'C:/profiles/b', name: 'B', hasLoginFile: false };
  vi.mocked(ipc.claudeProfileDiscover).mockResolvedValue({ existing: { directory: 'C:/local', hasSettings: true, hasHistory: false, hasLoginFile: false }, candidates: [candidate, { ...candidate, directory: 'c:/profiles/B/' }, { ...candidate, directory: 'C:/local' }, { ...candidate, directory: 'C:/profiles/a' }] });
  await act(async () => root.render(<ClaudeProfilesSection key="dedupe" cli={cli} />));
  vi.mocked(ipc.claudeProfileScan).mockResolvedValue({ directory: 'C:/profiles', candidates: [candidate], canCreate: false, truncated: false });
  await click('Scan / rescan directory');
  expect([...container.querySelectorAll('button')].filter(button => button.textContent === 'Import account')).toHaveLength(1);
  expect(container.textContent).toContain('Authentication may use an existing setup-token');
  await enter([...container.querySelectorAll('input')].find(input => input.value === 'B')!, 'Renamed');
  vi.mocked(ipc.claudeProfileRegister).mockResolvedValue({ id: 'b', name: 'Renamed', directory: candidate.directory });
  await click('Import account');
  expect(ipc.claudeProfileRegister).toHaveBeenCalledWith(candidate.directory, 'Renamed', false);
  expect(container.textContent).not.toContain('Import account');
});
it('keeps a reimported account in the draft dialog until login is confirmed', async () => {
  vi.mocked(ipc.claudeProfileScan).mockResolvedValue({ directory: 'C:/profiles', candidates: [{ directory: 'C:/profiles/a', name: 'A', hasLoginFile: true, registeredId: 'a' }], canCreate: false, truncated: false });
  await click('Scan / rescan directory');
  await click('Remove account from CCGUI');
  expect(container.textContent).not.toContain('Copy login command');
  vi.mocked(ipc.claudeProfileRegister).mockResolvedValue({ id: 'a', name: 'A', directory: 'C:/profiles/a' });
  await click('Import account');
  expect(container.textContent).not.toContain('Copy login command');
  expect(container.textContent).not.toContain('Import account');
  expect(dialog().textContent).toContain('Pending sign-in');
  vi.mocked(ipc.claudeProfileCheckLogin).mockResolvedValueOnce(true);
  await clickDialog('Check sign-in status');
  expect(container.textContent).toContain('Copy login command');
});
it('resumes a newly created draft after finishing later and abandons it without a placeholder', async () => {
  await click('Add account');
  await enter(dialog().querySelector('input')!, 'Draft');
  vi.mocked(ipc.claudeProfileCreate).mockResolvedValue({ id: 'draft', name: 'Draft', directory: 'D:/draft' });
  await clickDialog(i18n.t('settings.claudeAccountAllocate'));
  cli.config!.claude!.claudeAccountDrafts = [{ id: 'draft', name: 'Draft', directory: 'D:/draft' }];
  await act(async () => root.render(<ClaudeProfilesSection cli={{ ...cli }} />));
  await clickDialog('Finish later');
  expect(container.textContent).not.toContain('D:/draft');
  await click('Continue previous sign-in');
  expect(ipc.claudeProfileCreate).toHaveBeenCalledTimes(1);
  vi.mocked(ipc.claudeProfileDiscardDraft).mockRejectedValueOnce(new Error('discard failed'));
  await clickDialog('Abandon this addition');
  expect(dialog().querySelector('[role="alert"]')?.textContent).toBe('discard failed');
  await clickDialog('Abandon this addition');
  expect(ipc.claudeProfileDiscardDraft).toHaveBeenLastCalledWith('draft');
  expect(ipc.claudeProfileForget).not.toHaveBeenCalled();
  cli.config!.claude!.claudeAccountDrafts = [];
  await act(async () => root.render(<ClaudeProfilesSection cli={{ ...cli }} />));
  expect(dialog()).toBeNull();
  expect(container.textContent).not.toContain('Continue previous sign-in');
  expect(container.textContent).not.toContain('D:/draft');
  await click('Add account');
  expect(dialog().querySelector('input')).not.toBeNull();
});
it('uses refreshed configuration when another window resolves the latest draft', async () => {
  cli.config!.claude!.claudeAccountDrafts = [{ id: 'draft', name: 'Draft', directory: 'D:/draft' }];
  vi.mocked(ipc.claudeProfileDiscover).mockResolvedValue({ candidates: [{ directory: 'C:/candidate', name: 'Candidate', hasLoginFile: true }] });
  await act(async () => root.render(<ClaudeProfilesSection key="refresh" cli={{ ...cli }} />));
  vi.mocked(ipc.claudeProfileScan).mockResolvedValue({ directory: 'C:/profiles', candidates: [], canCreate: true, truncated: false });
  await click('Scan / rescan directory');
  await enter([...container.querySelectorAll<HTMLInputElement>('details input')][1], 'New');
  const button = (label: string) => [...container.querySelectorAll('button')].find(item => item.textContent === label)!;
  expect(button('Import account').disabled).toBe(true);
  expect(button('Add account using this directory').disabled).toBe(true);
  expect(button('Choose directory').disabled).toBe(false);
  expect(button('Scan / rescan directory').disabled).toBe(false);
  expect(button('Continue previous sign-in').disabled).toBe(false);
  await click('Import account');
  await click('Add account using this directory');
  expect(ipc.claudeProfileRegister).not.toHaveBeenCalled();
  await click('Continue previous sign-in');
  await clickDialog('Finish later');
  cli.config!.claude!.claudeAccountDrafts = [];
  await act(async () => root.render(<ClaudeProfilesSection key="refresh" cli={{ ...cli }} />));
  expect(container.textContent).not.toContain('Continue previous sign-in');
  expect(button('Import account').disabled).toBe(false);
  expect(button('Add account using this directory').disabled).toBe(false);
  await click('Add account');
  expect(dialog().querySelector('input')).not.toBeNull();
});
it('makes an abandoned imported draft available for import again', async () => {
  vi.mocked(ipc.claudeProfileScan).mockResolvedValue({ directory: 'C:/profiles', candidates: [{ directory: 'C:/draft', name: 'Draft', hasLoginFile: true }], canCreate: false, truncated: false });
  await click('Scan / rescan directory');
  vi.mocked(ipc.claudeProfileRegister).mockResolvedValue({ id: 'draft', name: 'Draft', directory: 'C:/draft' });
  await click('Import account');
  await clickDialog('Abandon this addition');
  expect(dialog()).toBeNull();
  expect(container.textContent).toContain('Import account');
  expect(container.textContent).not.toContain('Continue previous sign-in');
});
it('shows discovery errors and ignores completion after unmount', async () => {
  vi.mocked(ipc.claudeProfileDiscover).mockRejectedValueOnce(new Error('discovery failed'));
  await act(async () => root.render(<ClaudeProfilesSection key="failed" cli={cli} />));
  expect(container.querySelector('[role="alert"]')?.textContent).toContain('discovery failed');
  let resolve!: (value: { candidates: [] }) => void;
  vi.mocked(ipc.claudeProfileDiscover).mockReturnValueOnce(new Promise(done => { resolve = done; }));
  await act(async () => root.render(<ClaudeProfilesSection key="pending" cli={cli} />));
  await act(async () => root.render(<div>gone</div>));
  await act(async () => resolve({ candidates: [] }));
  expect(container.textContent).toBe('gone');
});
it('does not discover in web mode and disables native actions', async () => {
  transport.web = true;
  vi.mocked(ipc.claudeProfileDiscover).mockClear();
  vi.mocked(ipc.claudeQuotaRead).mockClear();
  vi.mocked(listenClaudeQuotaChanged).mockClear();
  await act(async () => root.render(<ClaudeProfilesSection key="web" cli={cli} />));
  expect(ipc.claudeProfileDiscover).not.toHaveBeenCalled();
  expect(ipc.claudeQuotaRead).not.toHaveBeenCalled();
  expect(listenClaudeQuotaChanged).not.toHaveBeenCalled();
  expect(container.textContent).toContain('Manage accounts in the desktop app with proxy protection enabled.');
  expect([...container.querySelectorAll('button')].every(button => button.disabled)).toBe(true);
  expect([...container.querySelectorAll('input')].every(input => input.disabled)).toBe(true);
});

it('presents the existing configuration as the default read-only local account with isolated cached quotas', async () => {
  const now = Math.floor(Date.now() / 1000);
  const localSnapshot: ClaudeQuotaSnapshot = {
    status: 'ready',
    windows: {
      fiveHour: { usedPercentage: 35, resetsAt: now + 3600 },
      sevenDay: { usedPercentage: 100, resetsAt: now - 60 },
    },
    account: { email: 'local@example.com', plan: 'Claude Max' },
    collectedAt: now - 30,
    source: 'native_stream',
  };
  const managedSnapshot: ClaudeQuotaSnapshot = {
    status: 'ready',
    windows: {
      fiveHour: { usedPercentage: 20, resetsAt: now + 7200 },
    },
    collectedAt: now - 15,
    source: 'native_stream',
  };
  vi.mocked(ipc.claudeProfileDiscover).mockResolvedValue({
    existing: { directory: 'C:/Users/Alice/.claude', hasSettings: true, hasHistory: true, hasLoginFile: false },
    candidates: [],
  });
  vi.mocked(ipc.claudeQuotaRead).mockImplementation(async (params) => {
    expect(params?.cacheOnly).toBe(true);
    expect(params?.force).toBe(false);
    if (params?.providerId === PSEUDO_LOCAL) return localSnapshot;
    if (params?.providerId === '__claude_profile__a') return managedSnapshot;
    return { status: 'unavailable', windows: {}, errorCode: 'not_loaded' };
  });
  const multiCli = {
    ...cli,
    config: {
      claude: {
        claudeProfiles: [{ id: '__claude_profile__a', name: 'Work Account', directory: 'C:/profiles/work' }],
      },
    },
  } as unknown as CliConfigState;

  await act(async () => root.render(<ClaudeProfilesSection key="accounts-quota" cli={multiCli} />));

  const cards = [...container.querySelectorAll('[data-claude-account]')];
  expect(cards.map(card => card.getAttribute('data-claude-account'))).toEqual(['local', '__claude_profile__a']);

  const localCard = cards[0];
  expect(localCard.textContent).toContain('Local account');
  expect(localCard.textContent).toContain('Default');
  expect(localCard.textContent).toContain('Existing local configuration');
  expect(localCard.textContent).toContain('C:/Users/Alice/.claude');
  expect(localCard.textContent).toContain('Existing conversation history found.');
  expect(localCard.textContent).toContain('65%');
  expect(localCard.textContent).toContain('0%');
  expect(localCard.textContent).toContain('local@example.com');
  expect(localCard.textContent).toContain('Claude Max');
  expect(localCard.textContent).not.toContain('Stale');
  // Local account allows only renaming: no remove/login/import/refresh buttons.
  expect([...localCard.querySelectorAll('button')].map(button => button.textContent)).toEqual(['Rename']);

  const managedCard = cards[1];
  expect(managedCard.textContent).toContain('Work Account');
  expect(managedCard.textContent).toContain('80%');
  expect(managedCard.textContent).toContain('—');
  expect(managedCard.textContent).not.toContain('local@example.com');
  expect(managedCard.textContent).not.toContain('Update info');

  // Verify Chinese labels as well.
  await act(async () => { await i18n.changeLanguage('zh'); root.render(<ClaudeProfilesSection key="accounts-quota" cli={multiCli} />); });
  expect(localCard.textContent).toContain('本机账号');
  expect(localCard.textContent).toContain('默认');
});

it('updates account quotas on claude-quota://changed, preserves on IPC errors, and clears on auth_changed', async () => {
  const now = Math.floor(Date.now() / 1000);
  let notifyChanged: (() => void) | undefined;
  vi.mocked(listenClaudeQuotaChanged).mockImplementation(async (cb) => {
    notifyChanged = cb;
    return () => { notifyChanged = undefined; };
  });
  vi.mocked(ipc.claudeProfileDiscover).mockResolvedValue({
    existing: { directory: 'C:/Users/Alice/.claude', hasSettings: true, hasHistory: false, hasLoginFile: true },
    candidates: [],
  });
  let localReply: ClaudeQuotaSnapshot | Error = { status: 'unavailable', windows: {}, errorCode: 'not_loaded' };
  let managedReply: ClaudeQuotaSnapshot | Error = { status: 'unavailable', windows: {}, errorCode: 'auth_metadata_unavailable' };
  vi.mocked(ipc.claudeQuotaRead).mockImplementation(async (params) => {
    const reply = params?.providerId === PSEUDO_LOCAL ? localReply : managedReply;
    if (reply instanceof Error) throw reply;
    return reply;
  });
  const multiCli = {
    ...cli,
    config: {
      claude: {
        claudeProfiles: [{ id: '__claude_profile__a', name: 'Account A', directory: 'C:/profiles/a' }],
      },
    },
  } as unknown as CliConfigState;

  await act(async () => root.render(<ClaudeProfilesSection key="quota-events" cli={multiCli} />));
  const localCard = () => container.querySelector('[data-claude-account="local"]')!;
  const managedCard = () => container.querySelector('[data-claude-account="__claude_profile__a"]')!;

  expect(localCard().textContent).toContain('No cached quota yet.');
  expect(managedCard().textContent).toContain(i18n.t('chat.quotaAuthUnavailable'));

  localReply = {
    status: 'ready',
    windows: { fiveHour: { usedPercentage: 40, resetsAt: now + 1800 } },
    collectedAt: now - 5,
    source: 'native_stream',
  };
  await act(async () => { notifyChanged?.(); });
  expect(localCard().textContent).toContain('60%');

  // Transient IPC read error preserves the last known local quota.
  localReply = new Error('ipc disconnected');
  await act(async () => { notifyChanged?.(); });
  expect(localCard().textContent).toContain('60%');

  // Auth change clears stale identity data immediately.
  localReply = { status: 'unavailable', windows: {}, errorCode: 'auth_changed' };
  await act(async () => { notifyChanged?.(); });
  expect(localCard().textContent).not.toContain('60%');
  expect(localCard().textContent).toContain(i18n.t('chat.quotaAuthUnavailable'));
});

it('renames local and managed accounts inline, supports clearing local name, and keeps draft input on error', async () => {
  vi.mocked(ipc.claudeProfileDiscover).mockResolvedValue({
    existing: { directory: 'C:/Users/Alice/.claude', hasSettings: true, hasHistory: false, hasLoginFile: false },
    candidates: [],
  });
  vi.mocked(ipc.claudeProfileRename).mockResolvedValue(undefined);
  const multiCli = {
    ...cli,
    config: {
      claude: {
        claudeLocalAccountName: 'Main Personal',
        claudeProfiles: [{ id: '__claude_profile__a', name: 'Work Account', directory: 'C:/profiles/work' }],
      },
    },
  } as unknown as CliConfigState;

  await act(async () => root.render(<ClaudeProfilesSection key="rename" cli={multiCli} />));
  const localCard = () => container.querySelector('[data-claude-account="local"]')!;
  const managedCard = () => container.querySelector('[data-claude-account="__claude_profile__a"]')!;

  expect(localCard().textContent).toContain('Main Personal');
  // Rename local account to blank to restore default label.
  await act(async () => {
    [...localCard().querySelectorAll('button')].find(b => b.textContent === 'Rename')!.click();
  });
  const localInput = localCard().querySelector<HTMLInputElement>('input')!;
  expect(localInput.value).toBe('Main Personal');
  await enter(localInput, '   ');
  await act(async () => {
    [...localCard().querySelectorAll('button')].find(b => b.textContent === 'Save')!.click();
  });
  expect(ipc.claudeProfileRename).toHaveBeenCalledWith(PSEUDO_LOCAL, '');

  // Rename managed account: conflict keeps edit form open with translated error, then retry succeeds.
  await act(async () => {
    [...managedCard().querySelectorAll('button')].find(b => b.textContent === 'Rename')!.click();
  });
  const managedInput = managedCard().querySelector<HTMLInputElement>('input')!;
  expect(managedInput.value).toBe('Work Account');
  await enter(managedInput, '   ');
  expect([...managedCard().querySelectorAll('button')].find(b => b.textContent === 'Save')!.disabled).toBe(true);
  await enter(managedInput, 'Taken Name');
  vi.mocked(ipc.claudeProfileRename).mockRejectedValueOnce('claude_profile_name_in_use_or_limit');
  await act(async () => {
    [...managedCard().querySelectorAll('button')].find(b => b.textContent === 'Save')!.click();
  });
  expect(error).toBe(i18n.t('chat.claudeProfileErrors.name_in_use_or_limit'));
  expect(managedCard().querySelector<HTMLInputElement>('input')!.value).toBe('Taken Name');

  await enter(managedCard().querySelector<HTMLInputElement>('input')!, 'Studio Account');
  await act(async () => {
    [...managedCard().querySelectorAll('button')].find(b => b.textContent === 'Save')!.click();
  });
  expect(ipc.claudeProfileRename).toHaveBeenLastCalledWith('__claude_profile__a', 'Studio Account');
  expect(managedCard().querySelector('input')).toBeNull();
});
