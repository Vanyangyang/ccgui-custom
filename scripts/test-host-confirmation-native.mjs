/** Synthetic, isolated native confirmation smoke; never submits model work. */
import fs from 'node:fs';
import path from 'node:path';
import { spawn } from 'node:child_process';
import { pathToFileURL } from 'node:url';
import { environment, fixtureEngineConfiguration, processHelperScript, watchdogScript,
  watchdogLauncherScript, childOutput, FixturePage } from './test-live-update-smoke.mjs';
import { refusingCliScript, clickExpression } from './test-plugin-window-smoke.mjs';

const assert = (value, message) => { if (!value) throw Error(message); };
const delay = ms => new Promise(resolve => setTimeout(resolve, ms));
const write = (file, value) => fs.writeFileSync(file, value, { flag: 'wx', mode: 0o600 });
const read = file => fs.existsSync(file) ? JSON.parse(fs.readFileSync(file, 'utf8')) : null;
const native = (command, args = {}) => `window.__TAURI_INTERNALS__.invoke(${JSON.stringify(command)},${JSON.stringify(args)})`;
// Persist the fixture receipt before the terminal action destroys its document.
const schedule = expression => `(()=>{setTimeout(()=>{${expression}},200);return true;})()`;
export function parseArgs(argv) {
  const options = {};
  for (let i = 0; i < argv.length; i++) {
    if (argv[i] === '--help') { options.help = true; continue; }
    assert(['--exe', '--url', '--artifacts'].includes(argv[i]), `Unknown option ${argv[i]}`);
    const key = argv[i].slice(2);
    assert(!options[key] && argv[i + 1] && !argv[i + 1].startsWith('--'), `Missing/repeated ${key}`);
    options[key] = argv[++i];
  }
  if (!options.help) {
    for (const key of ['exe', 'artifacts']) assert(options[key] && path.isAbsolute(options[key]), `${key} must be absolute`);
    assert(/[/\\]debug[/\\]ccgui-next\.exe$/i.test(options.exe), 'Requires debug test-harness executable');
    const url = new URL(options.url);
    assert(url.protocol === 'http:' && ['localhost', '127.0.0.1', '[::1]'].includes(url.hostname)
      && !url.username && !url.password && url.pathname === '/' && !url.search && !url.hash, 'Requires explicit local frontend origin');
  }
  return options;
}

export async function runSmoke(options) {
  parseArgs(['--exe', options.exe, '--url', options.url, '--artifacts', options.artifacts]);
  assert(process.platform === 'win32', 'Requires Windows');
  assert(fs.statSync(options.exe).isFile(), 'Missing executable');
  assert(!fs.existsSync(options.artifacts), 'Artifacts directory must be NEW');
  fs.mkdirSync(options.artifacts);
  const root = options.artifacts, profile = path.join(root, 'profile');
  const helper = path.join(root, 'process-helper.ps1'), guard = path.join(root, 'watchdog.ps1');
  const fake = path.join(root, 'bin', 'refuse-model.ps1'), marker = path.join(root, 'unexpected-model-launches.txt');
  const reportPath = path.join(root, 'report.json');
  const report = { status: 'running', startedAt: new Date().toISOString(), scenarios: [], cleanup: { complete: false },
    notCovered: ['Synthetic host confirmation only; no Handoff ledger or model work.', 'No plugin workbench parent; main-window ownership and teardown exercised.'] };
  const pages = new Set();
  let env, ps, child, main, bridge;
  const save = () => fs.writeFileSync(reportPath, JSON.stringify(report, null, 2));
  const wait = async (name, action, timeout = 30_000) => {
    const end = Date.now() + timeout;
    while (Date.now() < end) {
      assert(!fs.existsSync(path.join(root, 'watchdog.fired.json')), 'Lifetime watchdog fired');
      const value = await action(); if (value) return value;
      await delay(150);
    }
    throw Error(`Timeout: ${name}`);
  };
  const processes = async (operation = 'inspect', item) => {
    const args = ['-NoProfile', '-NonInteractive', '-ExecutionPolicy', 'Bypass', '-File', helper, '-Operation', operation, '-Profile', profile, '-FakeCli', fake];
    if (item) args.push('-TargetPid', String(item.pid), '-ExpectedExe', item.executable, '-ExpectedStarted', String(item.started));
    const result = await childOutput(ps, args, { env, cwd: root });
    assert(result.code === 0, 'Exact process identity helper failed');
    return JSON.parse(result.stdout.trim());
  };
  const record = (name, facts = {}) => { report.scenarios.push({ name, status: 'passed', facts }); save(); };
  const labels = async () => (await main.evaluate(native('plugin:window|get_all_windows'))).filter(label => label.startsWith('host-confirmation-'));
  const content = { title: 'Synthetic confirmation 中文🙂', message: 'Fixture only — no task submission.', fields: [{ label: 'Target', value: 'synthetic-main' }],
    sections: [{ title: 'Summary', body: '# Synthetic summary\n\n中文🙂 **complete**\n\n' + 'Long review text. '.repeat(1000), markdown: true }],
    confirmLabel: 'Accept synthetic fixture', dismissLabel: 'Cancel synthetic fixture', dark: true, language: 'en' };
  const open = async () => {
    await main.evaluate(`(()=>{window.__confirmationResult={pending:true};void ${native('host_confirmation_open', { content })}.then(value=>{window.__confirmationResult={value};},error=>{window.__confirmationResult={error:String(error)};});return true;})()`);
    const label = await wait('one native dialog', async () => { const found = await labels(); assert(found.length <= 1, 'Duplicate dialog'); return found[0]; });
    const directory = path.join(bridge, 'windows', label);
    await wait('child bridge', () => fs.existsSync(path.join(directory, 'ready.json')));
    const page = new FixturePage(directory); pages.add(page);
    await wait('rendered review and controls', () => page.evaluate(`document.body.innerText.includes(${JSON.stringify(content.confirmLabel)}) && !!document.querySelector('[role="dialog"]')`));
    return { page, label };
  };
  const result = expected => wait('request settled', async () => {
    const value = await main.evaluate('window.__confirmationResult');
    assert(!value?.error, `Confirmation failed: ${value?.error}`);
    if (value?.pending) return false;
    assert(value?.value === expected, `Unexpected response ${JSON.stringify(value)}`); return true;
  });
  try {
    for (const directory of ['bin', 'appdata', 'localappdata', 'tmp', 'profile/webview-data', 'profile/engine-home/.claude', 'profile/engine-home/.codex', 'profile/engine-home/.cursor']) fs.mkdirSync(path.join(root, directory), { recursive: true });
    env = environment(root, profile);
    ps = path.join(env.SystemRoot, 'System32/WindowsPowerShell/v1.0/powershell.exe');
    write(fake, refusingCliScript(marker)); write(helper, processHelperScript()); write(guard, watchdogScript());
    const config = fixtureEngineConfiguration(fake);
    write(path.join(profile, 'settings.json'), JSON.stringify({ ...config.bins, autoTitleEnabled: false, defaultClaudeUltracode: false, codexDesktopHandoffEnabled: false, dshAutoStart: false, webRelayOn: false, systemProxyEnabled: false, petEnabled: false, language: 'en' }));
    write(path.join(profile, 'config.json'), JSON.stringify(config.config)); save();
    const frontend = await fetch(new URL('/', options.url), { signal: AbortSignal.timeout(5000) });
    assert(frontend.ok, 'Explicit local frontend unavailable');
    const args = ['-NoProfile', '-NonInteractive', '-ExecutionPolicy', 'Bypass', '-File', guard, '-ControllerPid', String(process.pid), '-ControllerExe', process.execPath, '-Root', root, '-Profile', profile, '-FakeCli', fake, '-Helper', helper, '-LifetimeSeconds', '300'];
    const launcher = path.join(root, 'launch-watchdog.ps1'); write(launcher, watchdogLauncherScript(ps, args, root));
    const launched = await childOutput(ps, ['-NoProfile', '-NonInteractive', '-ExecutionPolicy', 'Bypass', '-File', launcher], { env, cwd: root });
    assert(launched.code === 0, 'Watchdog failed');
    const watchdog = JSON.parse(launched.stdout.trim());
    await wait('watchdog ready', () => read(path.join(root, 'watchdog.ready.json'))?.pid === watchdog.pid, 10_000);
    const stdout = fs.openSync(path.join(root, 'host.stdout.log'), 'wx'), stderr = fs.openSync(path.join(root, 'host.stderr.log'), 'wx');
    try { child = spawn(options.exe, ['--dev-profile', profile], { env, cwd: root, detached: true, windowsHide: true, stdio: ['ignore', stdout, stderr] }); }
    finally { fs.closeSync(stdout); fs.closeSync(stderr); }
    let spawnError; child.on('error', error => { spawnError = error; });
    bridge = path.join(profile, 'runtime-fixture-bridge', String(child.pid));
    await wait('main bridge', () => { if (spawnError) throw spawnError; return read(path.join(bridge, 'ready.json'))?.pid === child.pid; }, 90_000);
    main = new FixturePage(bridge); pages.add(main);
    // The native bridge can become ready before initial navigation commits;
    // an eval sent to that old document has no receipt. Retry only that timeout.
    await wait('main mounted', async () => {
      try { return await main.evaluate("document.documentElement.dataset.appMounted==='1'", 5_000); }
      catch (error) { if (String(error).includes('Fixture frontend evaluation timed out')) return false; throw error; }
    }, 60_000);
    const isolation = await main.evaluate(`(async()=>({profile:await ${native('development_profile_active')},settings:await ${native('get_app_settings')},origin:location.origin}))()`);
    assert(isolation.profile && isolation.settings.claudeBin === fake && isolation.origin === new URL(options.url).origin, 'Profile/origin/engine isolation failed');
    await main.evaluate(`(()=>{localStorage.setItem('ccgui:last-crash',JSON.stringify({source:'unhandledrejection',message:'Incomplete checkpoint event bookkeeping',time:'2020-01-01T00:00:00Z'}));return true;})()`);
    let dialog = await open();
    const denied = await main.evaluate(`(async()=>{const results=[];for(const command of ['host_confirmation_read','host_confirmation_ready','host_confirmation_respond']){try{await window.__TAURI_INTERNALS__.invoke(command,{accepted:true});results.push(false);}catch(error){results.push(String(error).includes('caller_denied'));}}return results;})()`);
    assert(denied.length === 3 && denied.every(Boolean), 'Main forged confirmation identity was accepted');
    const childState = await dialog.page.evaluate(`({text:document.body.innerText,mounted:document.documentElement.dataset.appMounted,confirmationRoot:!!document.querySelector('[data-host-confirmation-root]'),modules:performance.getEntriesByType('resource').map(e=>e.name).filter(name=>['/src/App.','/src/main-app.','/src/features/plugins/runtime/'].some(part=>name.includes(part)))})`);
    assert(childState.mounted === '1' && childState.confirmationRoot && childState.modules.length === 0, 'Confirmation mount signal or isolated document missing');
    assert(childState.text.includes('中文🙂') && childState.text.includes('synthetic-main'), 'Review content missing');
    await dialog.page.evaluate(clickExpression('Summary'));
    await wait('expanded summary scrolls above visible actions', () => dialog.page.evaluate("(()=>{const main=document.querySelector('main'),footer=document.querySelector('footer');const rect=footer?.getBoundingClientRect();return main?.scrollHeight>main?.clientHeight&&rect?.bottom<=innerHeight&&rect?.top>=0&&document.body.innerText.includes('Long review text.');})()"));
    // Real wall-clock dwell crosses both the HTML watchdog (8s) and native boot
    // deadline (15s). A ready document must keep waiting for the human.
    await delay(16_000);
    const afterReading = await dialog.page.evaluate(`({mounted:document.documentElement.dataset.appMounted,dialog:!!document.querySelector('[data-host-confirmation-root] [role="dialog"]'),failed:!!document.querySelector('.boot-failure'),oldError:document.body.innerText.includes('Incomplete checkpoint event bookkeeping')})`);
    assert(afterReading.mounted === '1' && afterReading.dialog && !afterReading.failed && !afterReading.oldError, 'Healthy confirmation replaced after reading: ' + JSON.stringify(afterReading));
    assert((await main.evaluate('window.__confirmationResult')).pending === true, 'Reading must not settle or submit the request');
    record('reading-beyond-watchdog-with-historical-crash', { dwellMs: 16_000, ...afterReading });
    await dialog.page.evaluate(schedule(clickExpression(content.confirmLabel))); await result(true);
    await wait('accepted window destroyed', async () => (await labels()).length === 0);
    record('trusted-native-accept-and-forged-main-denial', { label: dialog.label, childModules: childState.modules });
    dialog = await open();
    await dialog.page.evaluate(schedule(clickExpression(content.dismissLabel))); await result(false);
    await wait('dismissed window destroyed', async () => (await labels()).length === 0);
    record('dismiss-resolves-false');
    dialog = await open();
    await dialog.page.evaluate(schedule("document.activeElement.dispatchEvent(new KeyboardEvent('keydown',{key:'Escape',bubbles:true}));"));
    await result(false); await wait('escape window destroyed', async () => (await labels()).length === 0);
    record('escape-resolves-false');
    for (let cycle = 0; cycle < 12; cycle++) {
      dialog = await open();
      await dialog.page.evaluate(schedule(clickExpression(content.dismissLabel)));
      await result(false);
      await wait('no remaining confirmation after cycle', async () => (await labels()).length === 0);
      dialog.page.close(); pages.delete(dialog.page);
    }
    record('repeated-open-close-releases-window-and-pending-slot', { cycles: 12, remainingConfirmations: await labels() });
    dialog = await open();
    await main.evaluate(`(()=>{setTimeout(()=>{void ${native('plugin:window|destroy', { label: 'main' })}.catch(()=>{});},200);return true;})()`);
    await wait('parent and child processes exited', async () => (await processes()).every(item => item.role === 'watchdog'), 45_000);
    assert(!fs.existsSync(marker), 'Unexpected model invocation');
    record('parent-destruction-cleans-dialog', { label: dialog.label });
    report.status = 'passed';
  } catch (error) { report.status = 'failed'; report.failure = String(error.stack || error); }
  finally {
    const errors = [];
    try {
      if (ps && fs.existsSync(helper)) {
        for (const role of ['supervisor', 'worker', 'host-mcp', 'host', 'fake-cli', 'webview']) {
          for (const item of (await processes()).filter(item => item.role === role)) {
            try { await processes('terminate', item); } catch (error) { errors.push(String(error)); }
          }
        }
        if ((await processes()).every(item => item.role === 'watchdog')) {
          write(path.join(root, 'watchdog.cancel'), 'Owned processes stopped\n'); await delay(600);
          for (const item of (await processes()).filter(item => item.role === 'watchdog')) await processes('terminate', item);
        }
        report.cleanup.remaining = await processes();
        report.cleanup.complete = report.cleanup.remaining.length === 0 && errors.length === 0;
      } else report.cleanup.complete = !child?.pid;
    } catch (error) { errors.push(String(error)); }
    for (const page of pages) page.close();
    report.cleanup.errors = errors;
    if (!report.cleanup.complete || errors.length) report.status = 'failed';
    report.finishedAt = new Date().toISOString(); save();
  }
  return { reportPath, report, exitCode: report.status === 'passed' ? 0 : 1 };
}

if (process.argv[1] && pathToFileURL(path.resolve(process.argv[1])).href === import.meta.url) {
  try {
    const options = parseArgs(process.argv.slice(2));
    if (options.help) console.log('node scripts/test-host-confirmation-native.mjs --exe <absolute debug test-harness exe> --url http://localhost:1420 --artifacts <NEW absolute directory>');
    else { const result = await runSmoke(options); console.log(JSON.stringify({ status: result.report.status, report: result.reportPath })); process.exitCode = result.exitCode; }
  } catch (error) { console.error(String(error.stack || error)); process.exitCode = 1; }
}
