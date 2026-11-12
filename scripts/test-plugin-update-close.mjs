/** Hidden native update fixture: no chat, analysis, model or Unity runtime tasks.
 * Importing this module is inert. Run only after explicit native-run review.
 */
import fs from 'node:fs';
import path from 'node:path';
import { spawn } from 'node:child_process';
import { randomUUID } from 'node:crypto';
import { fileURLToPath, pathToFileURL } from 'node:url';
import { isDeepStrictEqual } from 'node:util';
import { packageLocal } from './live-update-package.mjs';
import { environment, fixtureEngineConfiguration, watchdogLauncherScript, childOutput, FixturePage } from './test-live-update-smoke.mjs';
import { readerProcessHelperScript, readerWatchdogScript, inputExpression, clickExpression, handoffPackageOptions } from './test-plugin-window-smoke.mjs';

const PROJECT = path.resolve(path.dirname(fileURLToPath(import.meta.url)), '..');
export const LIFETIME_SECONDS = 600;
const assert = (value, message) => { if (!value) throw new Error(message); };
const delay = ms => new Promise(resolve => setTimeout(resolve, ms));
const readJson = filename => fs.existsSync(filename) ? JSON.parse(fs.readFileSync(filename, 'utf8')) : null;
const writeNew = (filename, value) => fs.writeFileSync(filename, value, { flag: 'wx', mode: 0o600 });
const pathKey = value => path.resolve(value).replaceAll('\\', '/').toLowerCase();
const native = (command, args = {}) => `window.__TAURI_INTERNALS__.invoke(${JSON.stringify(command)},${JSON.stringify(args)})`;

export function parseArgs(argv) {
  const result = {};
  for (let i = 0; i < argv.length; i++) {
    const arg = argv[i];
    if (arg === '--help') { result.help = true; continue; }
    assert(['--exe', '--url', '--plugin', '--artifacts'].includes(arg), `Unknown argument: ${arg}`);
    const key = arg.slice(2);
    assert(!result[key] && argv[i + 1] && !argv[i + 1].startsWith('--'), `Missing/repeated argument: ${arg}`);
    result[key] = argv[++i];
  }
  if (!result.help) {
    for (const key of ['exe', 'plugin', 'artifacts']) assert(result[key] && path.isAbsolute(result[key]), `--${key} must be absolute`);
    assert(path.basename(result.exe).toLowerCase() === 'ccgui-next.exe' && /[\\/]debug[\\/]/i.test(result.exe), '--exe must be debug ccgui-next.exe');
    const url = new URL(result.url);
    assert(url.protocol === 'http:' && url.hostname === 'localhost' && url.port === '1420' && url.pathname === '/' && !url.username && !url.password && !url.search && !url.hash, '--url must be http://localhost:1420');
  }
  return result;
}

export function disabledEngineConfiguration(stub) {
  const result = fixtureEngineConfiguration(stub);
  for (const config of Object.values(result.config)) config.current = '__disabled__';
  return result;
}

export function refusingMetadataScript(marker) {
  // These are the observed startup catalog probes in engine/models/*.rs and
  // the catalog ACP picker. The stub declines them without reading stdin,
  // initializing a protocol, loading credentials or running an engine.
  return '\uFEFF' + `[Console]::OutputEncoding = New-Object Text.UTF8Encoding($false)\nif ($args.Count -eq 1 -and $args[0] -eq '--version') { Write-Output '0.0.0 fixture-disabled'; exit 0 }\nif ($args.Count -eq 1 -and $args[0] -eq '--help') { Write-Output 'Disabled fixture executable'; exit 0 }\nif (@('models --json','debug models','--output-format json models','models','provider list --json','--acp','--list-models --no-extensions','--list-models') -contains ($args -join ' ')) { exit 1 }\n$observed=@($args | ForEach-Object { $v=[string]$_; if ($v -match '^--?[a-zA-Z][a-zA-Z-]*(?:=|$)') { $v.Split('=')[0] } elseif ($v -match '^(models|debug|config|auth|status|version|exec|app-server)$') { $v } else { '[value]' } })\n[IO.File]::AppendAllText('${marker.replaceAll("'", "''")}', (@{pid=$PID;arguments=$observed} | ConvertTo-Json -Depth 3 -Compress) + [Environment]::NewLine)\n[Console]::Error.WriteLine('Engine execution forbidden in this fixture')\nexit 91\n`;
}

export function scheduleUpdateExpression(directory, hash) {
  return `(async()=>{const {useLiveUpdateStore}=await import('/src/features/update/live-update.ts');setTimeout(()=>{void useLiveUpdateStore.getState().stagePackage(${JSON.stringify(directory)},${JSON.stringify(hash)}).catch(error=>console.error('Update fixture staging failed',String(error)));},200);return true;})()`;
}

export const hiddenMainExpression = `(async()=>({visible:await ${native('plugin:window|is_visible', { label: 'main' })},windows:await ${native('plugin:window|get_all_windows')}}))()`;
export function assertHiddenMain(value) {
  assert(value?.visible === false && isDeepStrictEqual(value.windows, ['main']), 'Fixture requires exactly one hidden native main window');
}

const surfaceExpression = `(async()=>{const {usePluginTabsStore}=await import('/src/features/plugins/runtime/center-tabs.ts');const {captureLayoutPanelRuntime}=await import('/src/features/chat/use-layout-panels.ts');return {tabs:usePluginTabsStore.getState().tabs,panel:captureLayoutPanelRuntime().panelTab,visible:!!document.querySelector('.vwb')};})()`;
const formExpression = `([...document.querySelectorAll('.vwb-form-grid input,.vwb-form-grid textarea,.vwb-form-grid select')].map(e=>({tag:e.tagName,type:e.type,value:e.value,checked:e.checked??null})))`;
const shellExpression = `({path:document.querySelector('.vwb-project-path')?.textContent,query:document.querySelector('.vwb input[type=search]')?.value,pathDraft:document.querySelector('.vwb-path-form input')?.value,pathOpen:!!document.querySelector('.vwb-path-form'),autoRefresh:document.querySelector('.vwb-checkbox-label input')?.checked})`;

export async function runSmoke(options) {
  parseArgs(['--exe', options.exe, '--url', options.url, '--plugin', options.plugin, '--artifacts', options.artifacts]);
  assert(process.platform === 'win32', 'Native fixture requires Windows');
  assert(fs.statSync(options.exe).isFile(), 'Executable missing');
  assert(fs.statSync(path.join(options.plugin, 'main.js')).isFile() && readJson(path.join(options.plugin, 'manifest.json'))?.id === 'vesperix-workbench', 'Built workbench required');
  assert(!fs.existsSync(options.artifacts), '--artifacts must be a NEW leaf directory');
  fs.mkdirSync(options.artifacts);
  const root = options.artifacts, profile = path.join(root, 'profile');
  const helper = path.join(root, 'process-helper.ps1'), guard = path.join(root, 'watchdog.ps1');
  const stub = path.join(root, 'bin', 'disabled-engine.ps1'), marker = path.join(root, 'unexpected-engine-launches.txt');
  const reportPath = path.join(root, 'report.json');
  const report = { status: 'running', profile, scenarios: [], cleanup: { complete: false }, notCovered: ['No engine/model tasks, chat binding, requestId or in-flight continuity.', 'No Unity Editor/player launches or writes; only real plugin data reads.', 'No detached-window behavior; main remains hidden throughout.'] };
  let main, env, ps, child, phase = 'setup';
  const pages = [], started = Date.now(), abort = new AbortController();
  const signal = () => abort.abort();
  process.on('SIGINT', signal); process.on('SIGTERM', signal);
  const save = () => fs.writeFileSync(reportPath, JSON.stringify(report, null, 2));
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
    assert(result.code === 0, `Identity helper refused operation: ${result.stderr.slice(0, 500)}`);
    return JSON.parse(result.stdout.trim());
  };
  const inventory = async () => { const items = await processCommand(); assert(Array.isArray(items), 'Invalid process inventory'); return items; };
  const noTasks = async () => { const items = await inventory(); assert(!items.some(item => item.role === 'worker') && !fs.existsSync(marker), 'Unexpected engine task'); return items; };
  const click = text => main.evaluate(clickExpression(text, '.vwb-tabs'));
  const input = (selector, value) => main.evaluate(inputExpression(selector, value));
  const record = (name, facts) => { report.scenarios.push({ name, facts }); save(); };
  const mount = async directory => {
    main = new FixturePage(directory); pages.push(main);
    await wait('React checkpoint initialization', () => main.evaluate("document.documentElement.dataset.appMounted==='1'"), 60_000);
    assertHiddenMain(await main.evaluate(hiddenMainExpression));
    const isolation = await main.evaluate(`(async()=>({profile:await ${native('development_profile_active')},settings:await ${native('get_app_settings')},origin:location.origin}))()`);
    assert(isolation.profile && isolation.origin === new URL(options.url).origin && Object.keys(disabledEngineConfiguration(stub).bins).every(key => isolation.settings[key] === stub), 'Host isolation mismatch');
  };
  const open = async () => {
    await wait('workbench sidebar', () => main.evaluate("[...document.querySelectorAll('button')].some(e=>e.textContent.trim()==='游戏工作台')"));
    await main.evaluate(clickExpression('游戏工作台'));
    await wait('real reader ready', () => main.evaluate("document.querySelector('.vwb-truth-strip')?.textContent.includes('设计骨架已读取') && ![...document.querySelectorAll('.vwb button')].some(e=>e.textContent==='读取中…')"), 60_000);
  };
  const forms = async () => {
    const result = {};
    for (const view of ['对象细节', '创意空间', '工作记录']) {
      await click(view);
      await wait(`${view} form`, () => main.evaluate("!!document.querySelector('.vwb-form-grid input')"));
      result[view] = await main.evaluate(formExpression);
      if (view === '对象细节') result.selected = await main.evaluate("document.querySelector('.vwb-focus-content .vwb-section-desc')?.textContent");
    }
    assert(result.selected, 'Selected object identity missing');
    return result;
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
    assert(vite.ok, 'Local Vite unavailable');
    const probeResult = await childOutput(options.exe, ['--task-worker-probe', '--dev-profile', profile], { env, cwd: root });
    assert(probeResult.code === 0, 'Package metadata probe failed');
    const inputs = handoffPackageOptions(options.exe, root, JSON.parse(probeResult.stdout.trim()), readJson(path.join(PROJECT, 'src-tauri/tauri.conf.json')).version, randomUUID());
    const baseline = packageLocal(inputs.baseline), candidate = packageLocal(inputs.candidate);
    report.packages = { baseline: baseline.manifestSha256, candidate: candidate.manifestSha256 };
    const launcher = path.join(root, 'launch-watchdog.ps1');
    writeNew(launcher, watchdogLauncherScript(ps, ['-NoProfile', '-NonInteractive', '-ExecutionPolicy', 'Bypass', '-File', guard, '-ControllerPid', String(process.pid), '-ControllerExe', process.execPath, '-Root', root, '-Profile', profile, '-FakeCli', stub, '-Helper', helper, '-LifetimeSeconds', String(LIFETIME_SECONDS)], root));
    const launched = await childOutput(ps, ['-NoProfile', '-NonInteractive', '-ExecutionPolicy', 'Bypass', '-File', launcher], { env, cwd: root });
    assert(launched.code === 0, 'Watchdog launch failed');
    const watchdog = JSON.parse(launched.stdout.trim());
    await wait('watchdog ready', () => { const ready = readJson(path.join(root, 'watchdog.ready.json')); return ready?.pid === watchdog.pid && ready.controller === process.pid; }, 10_000);
    phase = 'baseline-boot';
    const executable = path.join(baseline.output, 'ccgui-next.exe');
    const stdout = fs.openSync(path.join(root, 'host.stdout.log'), 'wx'), stderr = fs.openSync(path.join(root, 'host.stderr.log'), 'wx');
    try { child = spawn(executable, ['--dev-profile', profile], { env, cwd: root, detached: true, windowsHide: true, stdio: ['ignore', stdout, stderr] }); }
    finally { fs.closeSync(stdout); fs.closeSync(stderr); }
    let spawnError; child.on('error', error => { spawnError = error; });
    const bridge = path.join(profile, 'runtime-fixture-bridge', String(child.pid));
    await wait('baseline bridge', () => { if (spawnError) throw spawnError; const ready = readJson(path.join(bridge, 'ready.json')); return ready?.pid === child.pid && ready.bridgeVersion === 1; }, 90_000);
    const oldHost = (await inventory()).find(item => item.role === 'host' && item.pid === child.pid && pathKey(item.executable) === pathKey(executable));
    assert(oldHost, 'Baseline owner identity missing');
    await mount(bridge);
    await main.evaluate("(async()=>{const {useOnboardingStore}=await import('/src/features/onboarding/store.ts');useOnboardingStore.getState().autoStartIfFirstInstall();document.querySelector('[data-testid=onboarding-close-button]')?.click();return true;})()");
    await wait('feature guide dismissed', () => main.evaluate("(()=>{document.querySelector('[data-testid=onboarding-close-button]')?.click();return !document.querySelector('[role=dialog],dialog[open]');})()"));
    phase = 'install-and-drafts';
    await main.evaluate(`(async()=>{const info=await ${native('plugin_install_from_path', { path: options.plugin })};const {loadPlugin}=await import('/src/features/plugins/runtime/loader.ts');await loadPlugin({info});return info.id;})()`);
    await open();
    await main.evaluate("(()=>{const e=document.querySelector('.vwb-checkbox-label input');if(e?.checked)e.click();document.querySelector('.vwb-unit-card').click();return true;})()");
    await wait('object form', () => main.evaluate("!!document.querySelector('.vwb-focus-layout .vwb-form-grid input')"));
    await input('.vwb-form-grid input', '对象未提交草稿 👩‍💻');
    await click('创意空间'); await input('.vwb-form-grid input', '创意未提交草稿'); await input('.vwb-form-grid textarea', '多行中文🙂\n未提交想法');
    await click('工作记录'); await input('.vwb-form-grid input', '工作未提交草稿');
    await main.evaluate(clickExpression('绑定目录', '.vwb')); await input('.vwb-path-form input', 'Z:/unsent-directory-草稿');
    const expectedForms = await forms();
    for (const value of ['对象未提交草稿 👩‍💻', '创意未提交草稿', '多行中文🙂\n未提交想法', '工作未提交草稿']) {
      assert(Object.values(expectedForms).some(form => Array.isArray(form) && form.some(field => field.value === value)), `Draft did not reach its form: ${value}`);
    }
    await input('.vwb input[type=search]', 'unit.');
    const expectedShell = await main.evaluate(shellExpression);
    assert(expectedShell.autoRefresh === false && expectedShell.pathOpen && expectedShell.pathDraft === 'Z:/unsent-directory-草稿' && expectedShell.query === 'unit.' && expectedShell.path, 'Draft setup incomplete');
    await main.evaluate("(async()=>{const {setLayoutPanelRuntime}=await import('/src/features/chat/use-layout-panels.ts');setLayoutPanelRuntime('plugin:vesperix-workbench:context');return true;})()");
    const before = await main.evaluate(surfaceExpression);
    assert(before.tabs.includes('plugin:vesperix-workbench:main') && before.panel === 'plugin:vesperix-workbench:context', 'Expected selected plugin surfaces');
    await noTasks(); assertHiddenMain(await main.evaluate(hiddenMainExpression));
    record('unsent-state-before-update', { forms: expectedForms, shell: expectedShell, surfaces: before });
    await wait('updater supported', () => main.evaluate("(async()=>{const {useLiveUpdateStore}=await import('/src/features/update/live-update.ts');return useLiveUpdateStore.getState().support==='supported';})()"));
    const prior = await main.evaluate(native('live_update_status'));
    assert(prior.state?.active === null && prior.state?.transaction === null, 'Fresh profile must have no committed version');
    phase = 'native-update';
    await main.evaluate(scheduleUpdateExpression(candidate.output, candidate.manifestSha256));
    const candidateExe = path.join(profile, 'runtime-updates/releases', candidate.manifestSha256, 'ccgui-next.exe');
    const next = await wait('candidate host bridge', async () => {
      const state = readJson(path.join(profile, 'runtime-updates/state.json'));
      report.lastNativeState = state;
      assert(!['Failed', 'RolledBack'].includes(state?.transaction?.phase), `Update failed: ${state?.transaction?.failureReason}`);
      const hosts = (await noTasks()).filter(item => item.role === 'host' && item.pid !== oldHost.pid && pathKey(item.executable) === pathKey(candidateExe));
      assert(hosts.length <= 1, 'Duplicate candidate hosts');
      if (!hosts.length) return null;
      const directory = path.join(profile, 'runtime-fixture-bridge', String(hosts[0].pid)), ready = readJson(path.join(directory, 'ready.json'));
      return ready?.pid === hosts[0].pid && ready.bridgeVersion === 1 && { host: hosts[0], directory };
    }, 180_000);
    main.close(); await mount(next.directory);
    phase = 'candidate-plugin-registration';
    await main.evaluate(`(async()=>{const installed=await ${native('plugin_list')};const info=installed.find(item=>item.id==='vesperix-workbench');if(!info?.enabled)throw Error('Installed plugin unavailable');const {loadPlugin}=await import('/src/features/plugins/runtime/loader.ts');await loadPlugin({info});return true;})()`);
    report.manualDevelopmentProfilePluginActivation = true;
    const committed = await wait('public native Committed', async () => {
      const status = await main.evaluate(native('live_update_status')); report.lastNativeState = status;
      assert(!['Failed', 'RolledBack'].includes(status.state?.transaction?.phase), `Update failed: ${status.state?.transaction?.failureReason}`);
      return status.state?.transaction?.phase === 'Committed' && status.state.active?.manifestSha256 === candidate.manifestSha256 && status.state.transaction.candidate.manifestSha256 === candidate.manifestSha256 && status;
    }, 90_000);
    const closed = await main.evaluate(surfaceExpression);
    assert(!closed.tabs.some(key => key.startsWith('plugin:vesperix-workbench:')) && !closed.panel?.startsWith('plugin:') && !closed.visible, 'Update did not close plugin surfaces');
    assertHiddenMain(await main.evaluate(hiddenMainExpression));
    await wait('old host retired', async () => !(await noTasks()).some(item => item.pid === oldHost.pid && item.started === oldHost.started));
    record('native-update-committed-surfaces-closed', { committed, closed, oldHost, successor: next.host });
    phase = 'manual-reopen-drafts';
    await open();
    const restoredShell = await main.evaluate(shellExpression);
    assert(isDeepStrictEqual(expectedShell, restoredShell), 'Restored path/search/refresh state differs');
    await input('.vwb input[type=search]', '');
    await wait('view retained under the restored search', () => main.evaluate("document.querySelector('.vwb-tab[aria-current=page]')?.textContent==='工作记录'"));
    const restoredForms = await forms();
    assert(isDeepStrictEqual(expectedForms, restoredForms), 'Restored form fields or selected object differ');
    await noTasks(); assertHiddenMain(await main.evaluate(hiddenMainExpression));
    record('manual-sidebar-reopen-restores-unsent-fields', { shell: restoredShell, forms: restoredForms });
    phase = 'main-exit';
    await main.evaluate(`(()=>{setTimeout(()=>{void ${native('plugin:window|destroy', { label: 'main' })};},200);return true;})()`);
    await wait('app processes exited', async () => (await inventory()).every(item => item.role === 'watchdog'), 45_000);
    report.status = 'passed';
  } catch (error) {
    report.status = 'failed'; report.failure = { phase, message: String(error.stack || error).slice(0, 5000) };
    report.nativeStateAtFailure = readJson(path.join(profile, 'runtime-updates/state.json'));
    if (main && !main.closed) try { report.nativeStatusAtFailure = await main.evaluate(native('live_update_status'), 2000); } catch { /* Preserve initial error. */ }
    if (main && !main.closed) try { report.uiAtFailure = await main.evaluate("({inert:document.documentElement.inert,workbench:document.querySelector('.vwb')?.innerText.slice(0,2000),errors:[...document.querySelectorAll('[role=alert]')].map(e=>e.textContent.slice(0,500))})", 2000); } catch { /* Preserve initial error. */ }
    if (main && !main.closed) try { report.coordinatorAtFailure = await main.evaluate("(async()=>{const {useLiveUpdateStore}=await import('/src/features/update/live-update.ts');const {getRuntimeCheckpointReadiness}=await import('/src/lib/runtime-checkpoint.ts');const s=useLiveUpdateStore.getState();return {support:s.support,stage:s.stage,checking:s.checking,error:s.error,errorCode:s.errorCode,blockers:s.blockers,readiness:getRuntimeCheckpointReadiness()};})()", 2000); } catch { /* Preserve initial error. */ }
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
          writeNew(path.join(root, 'watchdog.cancel'), 'Verified application processes stopped\n'); await delay(600);
          for (const item of (await inventory()).filter(item => item.role === 'watchdog')) {
            try { await processCommand('terminate', item); } catch (error) { errors.push(String(error.message)); }
          }
        } else report.cleanup.lifetimeGuardLeftArmed = true;
        report.cleanup.remaining = await inventory();
        report.cleanup.complete = report.cleanup.remaining.length === 0 && errors.length === 0;
      } else report.cleanup.complete = !child?.pid;
    } catch (error) { errors.push(String(error.message)); }
    for (const page of pages) page.close();
    report.cleanup.errors = errors; report.cleanup.profileRetainedForEvidence = fs.existsSync(profile);
    if (!report.cleanup.complete || errors.length) report.status = 'failed';
    save(); process.removeListener('SIGINT', signal); process.removeListener('SIGTERM', signal);
  }
  assert(report.cleanup.complete && report.cleanup.errors.length === 0, `Cleanup failed; inspect ${reportPath}`);
  return { report, reportPath, exitCode: report.status === 'passed' ? 0 : 1 };
}

if (process.argv[1] && pathToFileURL(path.resolve(process.argv[1])).href === import.meta.url) {
  try {
    const options = parseArgs(process.argv.slice(2));
    if (options.help) console.log('node scripts/test-plugin-update-close.mjs --exe <absolute debug/ccgui-next.exe> --url http://localhost:1420 --plugin <absolute dist/plugin> --artifacts <NEW absolute leaf>');
    else { const result = await runSmoke(options); console.log(JSON.stringify({ status: result.report.status, report: result.reportPath, notCovered: result.report.notCovered })); process.exitCode = result.exitCode; }
  } catch (error) { console.error(String(error.stack || error)); process.exitCode = 1; }
}
