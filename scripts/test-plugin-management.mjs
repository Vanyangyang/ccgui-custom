/** Hidden, zero-engine plugin-management fixture. Importing is inert.
 * Freeze source and restart Vite freshly before the reviewed native check:
 * stale HMR module instances can invalidate runtime-registration evidence.
 * Run only after native-run review; this script never creates chat sessions.
 */
import fs from 'node:fs';
import path from 'node:path';
import { spawn } from 'node:child_process';
import { pathToFileURL } from 'node:url';
import { isDeepStrictEqual } from 'node:util';
import { environment, watchdogLauncherScript, childOutput, FixturePage } from './test-live-update-smoke.mjs';
import { readerProcessHelperScript, readerWatchdogScript, inputExpression, clickExpression } from './test-plugin-window-smoke.mjs';
import { parseArgs, disabledEngineConfiguration, refusingMetadataScript, assertHiddenMain, hiddenMainExpression } from './test-plugin-update-close.mjs';

export { parseArgs };
export const LIFETIME_SECONDS = 300;
export const PLUGIN_ID = 'vesperix-workbench';
export const VERSION = '0.2.1';
const assert = (value, message) => { if (!value) throw new Error(message); };
const delay = ms => new Promise(resolve => setTimeout(resolve, ms));
const readJson = filename => fs.existsSync(filename) ? JSON.parse(fs.readFileSync(filename, 'utf8')) : null;
const writeNew = (filename, value) => fs.writeFileSync(filename, value, { flag: 'wx', mode: 0o600 });
const pathKey = value => path.resolve(value).replaceAll('\\', '/').toLowerCase();
const native = (command, args = {}) => `window.__TAURI_INTERNALS__.invoke(${JSON.stringify(command)},${JSON.stringify(args)})`;
const METHODS = new Set(['get_plugin_status', 'install_plugin', 'reload_plugin', 'list_plugins']);

export function fixtureCallExpression(method, args = {}) {
  assert(METHODS.has(method), 'Only plugin-management fixture methods are allowed');
  return native('host_chat_plugin_fixture_call', { method, arguments: args });
}
export function assertCandidate(status, permissions) {
  assert(status?.installed === null && status.runtime?.loadedVersion === null, 'Fresh profile already has the target plugin loaded/installed');
  assert(status.candidate?.id === PLUGIN_ID && status.candidate.version === VERSION, 'Candidate identity/version mismatch');
  assert(isDeepStrictEqual(status.candidate.permissions, permissions) && isDeepStrictEqual(status.newPermissions, permissions), 'Candidate permissions mismatch');
}
export function assertActive(result, committed = true, version = VERSION) {
  assert(result?.committed === committed && result.activation === (committed ? 'active' : 'not-committed'), 'Unexpected commit/activation result');
  assert(result.installed?.id === PLUGIN_ID && result.installed.version === version && result.installed.enabled === true, 'Installed plugin identity/state mismatch');
  assert(result.runtime?.state === 'active' && result.runtime.loadedVersion === version, 'Actual runtime did not load the expected version');
  assert(committed ? result.error === null : typeof result.error === 'string' && result.error.length > 0, 'Unexpected operation error state');
}
export function assertDisabled(result) {
  assert(result?.committed === true && result.activation === 'disabled' && result.error === null, 'Disabled reload did not commit cleanly');
  assert(result.installed?.id === PLUGIN_ID && result.installed.version === VERSION && result.installed.enabled === false, 'Reload unexpectedly enabled plugin');
  assert(result.runtime?.state === 'installed' && result.runtime.loadedVersion === null, 'Disabled plugin remains loaded');
}
const summary = result => ({ committed: result.committed, activation: result.activation, installed: result.installed && { id: result.installed.id, version: result.installed.version, enabled: result.installed.enabled }, runtime: result.runtime, error: result.error });

export async function runSmoke(options) {
  parseArgs(['--exe', options.exe, '--url', options.url, '--plugin', options.plugin, '--artifacts', options.artifacts]);
  assert(process.platform === 'win32', 'Native fixture requires Windows');
  assert(fs.statSync(options.exe).isFile(), 'Debug executable missing');
  const manifest = readJson(path.join(options.plugin, 'manifest.json'));
  assert(manifest?.id === PLUGIN_ID && manifest.version === VERSION && Array.isArray(manifest.permissions) && fs.statSync(path.join(options.plugin, 'main.js')).isFile(), 'Built vesperix-workbench 0.2.1 required');
  assert(!fs.existsSync(options.artifacts), '--artifacts must be a NEW leaf directory');
  fs.mkdirSync(options.artifacts);
  const root = options.artifacts, profile = path.join(root, 'profile');
  const helper = path.join(root, 'process-helper.ps1'), guard = path.join(root, 'watchdog.ps1');
  const stub = path.join(root, 'bin', 'disabled-engine.ps1'), marker = path.join(root, 'unexpected-engine-launches.txt');
  const report = { status: 'running', scenarios: [], cleanup: { complete: false }, prerequisites: ['Source frozen and Vite freshly restarted before native check.'], notCovered: ['No engine/model tasks, chat sessions, send/analysis or in-flight model continuity.', 'No Unity writes or Editor/player launches; workbench reads its default project only.', 'No visible or detached windows, host update handoff, or production-profile inspection.', 'Baseline uses current workbench code labelled 0.2.0; legacy 0.1 code and filesystem rollback faults are not covered by this native fixture.'] };
  const save = () => fs.writeFileSync(path.join(root, 'report.json'), JSON.stringify(report, null, 2));
  const record = (name, facts) => { report.scenarios.push({ name, facts }); save(); };
  let main, env, ps, child, phase = 'setup';
  const started = Date.now(), abort = new AbortController();
  const signal = () => abort.abort();
  process.on('SIGINT', signal); process.on('SIGTERM', signal);
  const wait = async (label, action, timeout = 30_000) => {
    const deadline = Date.now() + timeout;
    while (Date.now() < deadline) {
      assert(!abort.signal.aborted && Date.now() - started < LIFETIME_SECONDS * 1000, 'Fixture interrupted or lifetime exceeded');
      assert(!fs.existsSync(path.join(root, 'watchdog.fired.json')), 'Independent watchdog fired');
      assert(!fs.existsSync(marker), 'Forbidden engine invocation recorded');
      const value = await action(); if (value) return value;
      await delay(150);
    }
    throw new Error(`Timeout: ${label}`);
  };
  const processCommand = async (operation = 'inspect', item) => {
    const args = ['-NoProfile', '-NonInteractive', '-ExecutionPolicy', 'Bypass', '-File', helper, '-Operation', operation, '-Profile', profile, '-FakeCli', stub];
    if (item) args.push('-TargetPid', String(item.pid), '-ExpectedExe', item.executable, '-ExpectedStarted', String(item.started));
    const result = await childOutput(ps, args, { env, cwd: root });
    assert(result.code === 0, 'Exact process-identity helper refused operation');
    return JSON.parse(result.stdout.trim());
  };
  const inventory = async () => { const items = await processCommand(); assert(Array.isArray(items), 'Invalid process inventory'); return items; };
  const noTasks = async () => { const items = await inventory(); assert(!items.some(item => item.role === 'worker') && !fs.existsSync(marker), 'Unexpected engine task'); return items; };
  const call = async (method, args) => {
    await noTasks(); assertHiddenMain(await main.evaluate(hiddenMainExpression));
    const value = await main.evaluate(fixtureCallExpression(method, args), 45_000);
    await noTasks(); assertHiddenMain(await main.evaluate(hiddenMainExpression));
    return value;
  };
  const open = async () => {
    await wait('workbench sidebar', () => main.evaluate("[...document.querySelectorAll('button')].some(e=>e.textContent.trim()==='游戏工作台')"));
    await main.evaluate(clickExpression('游戏工作台'));
    // A persisted Ideas/Work view intentionally has no overview unit cards.
    // Reader readiness is shared by every restored view; the draft is checked below.
    await wait('real read-only Node reader ready', () => main.evaluate("document.querySelector('.vwb-truth-strip')?.textContent.includes('设计骨架已读取') && ![...document.querySelectorAll('.vwb button')].some(e=>e.textContent==='读取中…')"), 60_000);
  };
  try {
    for (const directory of ['bin', 'appdata', 'localappdata', 'tmp', 'profile/webview-data']) fs.mkdirSync(path.join(root, directory), { recursive: true });
    env = environment(root, profile); ps = path.join(env.SystemRoot, 'System32/WindowsPowerShell/v1.0/powershell.exe');
    fs.copyFileSync(process.execPath, path.join(root, 'bin/node.exe'), fs.constants.COPYFILE_EXCL);
    writeNew(stub, refusingMetadataScript(marker)); writeNew(helper, readerProcessHelperScript()); writeNew(guard, readerWatchdogScript());
    const config = disabledEngineConfiguration(stub);
    writeNew(path.join(profile, 'config.json'), JSON.stringify(config.config));
    writeNew(path.join(profile, 'settings.json'), JSON.stringify({ ...config.bins, autoTitleEnabled: false, defaultClaudeUltracode: false, codexDesktopHandoffEnabled: false, dshAutoStart: false, webRelayOn: false, systemProxyEnabled: false, petEnabled: false, language: 'zh' }));
    save();
    const vite = await fetch(new URL('/src/bootstrap.tsx', options.url), { signal: AbortSignal.timeout(5000) });
    assert(vite.ok, 'Local Vite unavailable; freeze source and restart Vite freshly');
    const launcher = path.join(root, 'launch-watchdog.ps1');
    writeNew(launcher, watchdogLauncherScript(ps, ['-NoProfile', '-NonInteractive', '-ExecutionPolicy', 'Bypass', '-File', guard, '-ControllerPid', String(process.pid), '-ControllerExe', process.execPath, '-Root', root, '-Profile', profile, '-FakeCli', stub, '-Helper', helper, '-LifetimeSeconds', String(LIFETIME_SECONDS)], root));
    const launched = await childOutput(ps, ['-NoProfile', '-NonInteractive', '-ExecutionPolicy', 'Bypass', '-File', launcher], { env, cwd: root });
    assert(launched.code === 0, 'Watchdog launch failed');
    const watchdog = JSON.parse(launched.stdout.trim());
    await wait('watchdog ready', () => { const ready = readJson(path.join(root, 'watchdog.ready.json')); return ready?.pid === watchdog.pid && ready.controller === process.pid; }, 10_000);
    phase = 'hidden-boot';
    const stdout = fs.openSync(path.join(root, 'host.stdout.log'), 'wx'), stderr = fs.openSync(path.join(root, 'host.stderr.log'), 'wx');
    try { child = spawn(options.exe, ['--dev-profile', profile], { env, cwd: root, detached: true, windowsHide: true, stdio: ['ignore', stdout, stderr] }); }
    finally { fs.closeSync(stdout); fs.closeSync(stderr); }
    let spawnError; child.on('error', error => { spawnError = error; });
    const bridge = path.join(profile, 'runtime-fixture-bridge', String(child.pid));
    await wait('host fixture bridge', () => { if (spawnError) throw spawnError; const ready = readJson(path.join(bridge, 'ready.json')); return ready?.pid === child.pid && ready.bridgeVersion === 1; }, 90_000);
    const hosts = (await noTasks()).filter(item => item.role === 'host');
    assert(hosts.length === 1 && hosts[0].pid === child.pid && pathKey(hosts[0].executable) === pathKey(options.exe), 'Expected exactly the owned debug host');
    main = new FixturePage(bridge);
    await wait('React appMounted', () => main.evaluate("document.documentElement.dataset.appMounted==='1'"), 60_000);
    assertHiddenMain(await main.evaluate(hiddenMainExpression));
    const isolated = await main.evaluate(`(async()=>{const settings=await ${native('get_app_settings')};return {profile:await ${native('development_profile_active')},origin:location.origin,binsPinned:${JSON.stringify(Object.keys(config.bins))}.every(key=>settings[key]===${JSON.stringify(stub)})};})()`);
    assert(isolated.profile && isolated.binsPinned && isolated.origin === new URL(options.url).origin, 'Host isolation mismatch');
    await main.evaluate("(async()=>{const {useOnboardingStore}=await import('/src/features/onboarding/store.ts');useOnboardingStore.getState().autoStartIfFirstInstall();document.querySelector('[data-testid=onboarding-close-button]')?.click();return true;})()");
    await wait('onboarding dismissed', () => main.evaluate("(()=>{document.querySelector('[data-testid=onboarding-close-button]')?.click();return !document.querySelector('[role=dialog],dialog[open]');})()"));
    phase = 'inspect-candidate';
    const candidate = await call('get_plugin_status', { id: PLUGIN_ID, sourcePath: options.plugin });
    assertCandidate(candidate, manifest.permissions);
    record(phase, { id: candidate.candidate.id, version: candidate.candidate.version, permissions: candidate.candidate.permissions, installed: null });
    const baseline = path.join(root, 'baseline-plugin');
    fs.cpSync(options.plugin, baseline, { recursive: true, errorOnExist: true, force: false });
    fs.writeFileSync(path.join(baseline, 'manifest.json'), JSON.stringify({ ...manifest, version: '0.2.0' }));
    const initial = await call('install_plugin', { path: baseline, expectedId: PLUGIN_ID, expectedVersion: '0.2.0' });
    assertActive(initial, true, '0.2.0');
    record('install-baseline-through-relay', summary(initial));
    phase = 'install-through-relay';
    await open();
    await main.evaluate(clickExpression('创意空间', '.vwb-tabs'));
    const upgradeDraft = '覆盖安装保留的未发送草稿 🧩';
    await main.evaluate(inputExpression('.vwb-form-grid input', upgradeDraft));
    const installed = await call('install_plugin', { path: options.plugin, expectedId: PLUGIN_ID, expectedVersion: VERSION });
    assertActive(installed);
    await open(); await main.evaluate(clickExpression('创意空间', '.vwb-tabs'));
    assert(await main.evaluate(`document.querySelector('.vwb-form-grid input')?.value===${JSON.stringify(upgradeDraft)}`), 'Unsent draft was not restored after upgrade');
    record(phase, { ...summary(installed), upgradeDraftRestored: true });
    const status = await call('get_plugin_status', { id: PLUGIN_ID });
    assertActive({ ...status, committed: true, activation: 'active', error: null });
    record('status-confirms-actual-runtime', summary(status));
    phase = 'draft-and-reload';
    await open();
    await main.evaluate("(()=>{const e=document.querySelector('.vwb-checkbox-label input');if(e?.checked)e.click();return true;})()");
    await main.evaluate(clickExpression('创意空间', '.vwb-tabs'));
    const draft = '插件重载保留的未发送草稿 👩‍💻';
    await main.evaluate(inputExpression('.vwb-form-grid input', draft));
    assert(await main.evaluate(`document.querySelector('.vwb-form-grid input')?.value===${JSON.stringify(draft)}`), 'Draft input failed');
    const reloaded = await call('reload_plugin', { id: PLUGIN_ID, expectedVersion: VERSION });
    assertActive(reloaded);
    await open(); await main.evaluate(clickExpression('创意空间', '.vwb-tabs'));
    assert(await main.evaluate(`document.querySelector('.vwb-form-grid input')?.value===${JSON.stringify(draft)}`), 'Unsent draft was not restored after reload');
    record(phase, { ...summary(reloaded), unsentDraftRestored: true, realReaderReady: true });
    phase = 'reject-wrong-version';
    const rejected = await call('reload_plugin', { id: PLUGIN_ID, expectedVersion: '99.0.0' });
    assertActive(rejected, false); record(phase, summary(rejected));
    phase = 'disabled-reload-preserves-state';
    await main.evaluate(native('plugin_set_enabled', { id: PLUGIN_ID, enabled: false }));
    const disabled = await call('reload_plugin', { id: PLUGIN_ID, expectedVersion: VERSION });
    report.disabledReload = summary(disabled); save();
    assertDisabled(disabled); record(phase, summary(disabled));
    const listed = await call('list_plugins', {});
    assert(Array.isArray(listed.plugins) && listed.plugins.length === 1 && listed.plugins[0].installed?.id === PLUGIN_ID, 'Fresh profile list must contain exactly the target plugin');
    assertDisabled({ ...listed.plugins[0], committed: true, activation: 'disabled', error: null });
    record('list-exact-target', { count: listed.plugins.length, ...summary(listed.plugins[0]) });
    await noTasks(); assertHiddenMain(await main.evaluate(hiddenMainExpression));
    report.status = 'passed';
  } catch (error) {
    report.status = 'failed'; report.failure = { phase, message: String(error.message || error).slice(0, 1500) };
  } finally {
    const errors = [];
    try {
      if (ps && fs.existsSync(helper)) {
        report.cleanup.ownedBefore = await inventory();
        for (const role of ['supervisor', 'worker', 'host-mcp', 'host', 'fake-cli', 'plugin-reader', 'webview']) {
          for (const item of (await inventory()).filter(item => item.role === role)) {
            try { await processCommand('terminate', item); } catch (error) { errors.push(String(error.message)); }
          }
        }
        if ((await inventory()).every(item => item.role === 'watchdog')) {
          writeNew(path.join(root, 'watchdog.cancel'), 'Verified owned application processes stopped\n'); await delay(600);
          for (const item of (await inventory()).filter(item => item.role === 'watchdog')) {
            try { await processCommand('terminate', item); } catch (error) { errors.push(String(error.message)); }
          }
        } else report.cleanup.lifetimeGuardLeftArmed = true;
        report.cleanup.remaining = await inventory();
        report.cleanup.complete = report.cleanup.remaining.length === 0 && errors.length === 0;
      } else report.cleanup.complete = !child?.pid;
    } catch (error) { errors.push(String(error.message)); }
    main?.close(); report.cleanup.errors = errors; report.cleanup.profileRetainedForEvidence = fs.existsSync(profile);
    report.noUnexpectedEngineInvocation = !fs.existsSync(marker);
    if (!report.cleanup.complete || errors.length || !report.noUnexpectedEngineInvocation) report.status = 'failed';
    save(); process.removeListener('SIGINT', signal); process.removeListener('SIGTERM', signal);
  }
  return report;
}

if (process.argv[1] && import.meta.url === pathToFileURL(path.resolve(process.argv[1])).href) {
  try {
    const options = parseArgs(process.argv.slice(2));
    if (options.help) console.log('Freeze source and restart Vite freshly first. Usage: node scripts/test-plugin-management.mjs --exe ABS/debug/ccgui-next.exe --url http://localhost:1420 --plugin ABS/dist --artifacts ABS/new-leaf');
    else { const report = await runSmoke(options); console.log(JSON.stringify({ status: report.status, scenarios: report.scenarios.map(item => item.name), cleanupComplete: report.cleanup.complete })); if (report.status !== 'passed') process.exitCode = 1; }
  } catch (error) { console.error(String(error.message || error)); process.exitCode = 1; }
}
