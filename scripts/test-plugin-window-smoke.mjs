/** Real test-harness WebView fixture. Import and unit tests never launch processes.
 * Build debug --features test-harness and run Vite separately. This script only
 * installs into its fresh profile, edits UNSUBMITTED work/idea drafts, and reads
 * the Unity project through the installed plugin's real Node reader. Chat then
 * binds a generated game under the fixture root; only that isolated game is a
 * CLI workspace. Never submit work/idea forms or write to the Unity source.
 */
import fs from 'node:fs';
import path from 'node:path';
import { spawn } from 'node:child_process';
import { randomUUID } from 'node:crypto';
import { fileURLToPath, pathToFileURL } from 'node:url';
import { isDeepStrictEqual } from 'node:util';
import { packageLocal } from './live-update-package.mjs';
import {
  environment, fixtureEngineConfiguration, processHelperScript, watchdogScript,
  watchdogLauncherScript, childOutput, FixturePage, fakeClaudeScript,
} from './test-live-update-smoke.mjs';

const delay = ms => new Promise(resolve => setTimeout(resolve, ms));
const assert = (value, message) => { if (!value) throw new Error(message); };
const writeNew = (filename, value) => fs.writeFileSync(filename, value, { flag: 'wx', mode: 0o600 });
const readJson = filename => fs.existsSync(filename) ? JSON.parse(fs.readFileSync(filename, 'utf8')) : null;
const PROJECT = path.resolve(path.dirname(fileURLToPath(import.meta.url)), '..');
export const LIFETIME_SECONDS = 600;

export function handoffPackageOptions(executable, root, probe, version, suffix) {
  assert(probe?.protocol === 1 && /^[a-f0-9]{64}$/.test(probe.schemaHash), 'Incompatible worker package probe');
  const common = { exe: executable, resources: path.join(PROJECT, 'src-tauri/resources'), version, schemaHash: probe.schemaHash, mode: 'working-tree' };
  return {
    baseline: { ...common, output: path.join(root, 'baseline'), releaseId: `plugin-window-baseline-${suffix}` },
    candidate: { ...common, output: path.join(root, 'candidate'), releaseId: `plugin-window-candidate-${suffix}` },
  };
}
export function assertRestoredWorkbenchState(expected, restored) {
  for (const key of ['projectPath', 'view', 'query', 'selectedNodeId', 'autoRefresh']) assert(isDeepStrictEqual(expected[key], restored[key]), `Handoff changed workbench ${key}`);
  for (const key of ['pathOpen', 'pathDraft', 'forms', 'stages', 'limits']) assert(isDeepStrictEqual(expected.ui?.[key], restored.ui?.[key]), `Handoff changed workbench ui.${key}`);
  assert(expected.target && restored.target && TARGET_FIELDS.every(key => expected.target[key] === restored.target[key]), 'Handoff changed full pinned chat identity');
  assert(expected.requests?.length === 1 && restored.requests?.length === 1, 'Handoff duplicated or lost the analysis request');
  assertSameRequest(expected.requests[0], restored.requests[0]);
}
export function scheduleUpdateExpression(directory, hash) {
  return `(async()=>{const {useLiveUpdateStore}=await import('/src/features/update/live-update.ts');setTimeout(()=>{void useLiveUpdateStore.getState().stagePackage(${JSON.stringify(directory)},${JSON.stringify(hash)}).catch(error=>{console.error('Native plugin fixture update failed',String(error));});},200);return {scheduled:true};})()`;
}

export function chooseMonitorDestination(position, size, monitors) {
  const x = position.x + size.width / 2, y = position.y + size.height / 2;
  const source = monitors.find(m => x >= m.position.x && x < m.position.x + m.size.width && y >= m.position.y && y < m.position.y + m.size.height);
  const target = monitors.find(m => m !== source) || source;
  return { source, target, crossMonitor: Boolean(source && target && source !== target),
    position: target ? { x: target.position.x + 60, y: target.position.y + 60 } : { x: position.x + 35, y: position.y + 25 } };
}
export const TARGET_FIELDS = ['client', 'clientInstanceId', 'windowId', 'engine', 'nativeSessionId', 'guiSessionId', 'workspacePath'];
const pathKey = value => path.resolve(value).replaceAll('\\', '/').toLowerCase();
export function assertExactTarget(target, workspace, sessionId) {
  assert(target && TARGET_FIELDS.every(key => typeof target[key] === 'string' && target[key].trim()), 'Incomplete seven-field chat target');
  assert(target.client === 'ccgui' && target.engine === 'claude' && target.nativeSessionId === sessionId && target.guiSessionId === sessionId && pathKey(target.workspacePath) === pathKey(workspace), 'Target is not the loaded fixture chat');
}
export function assertSameRequest(before, after) {
  assert(before?.requestId && before?.runId && after?.requestId === before.requestId && after?.runId === before.runId && TARGET_FIELDS.every(key => before.target?.[key] === after.target?.[key]), 'Request, run or exact target changed across window transfer');
}

// Minimal real reader input, matching the workbench fixture schema. Every file
// is generated under this fixture, with no copy or mutation of the Unity source.
export function fixtureGameFiles() {
  return {
    'Assets/Documents/GameDesign/Skeleton.json': JSON.stringify({ schema_version: 1, title: '原生验收游戏', description: '隔离聊天验收；不代表游戏已经实现。', entry_ids: ['unit.u1'], loop: [{ id: 'loop.fixture', title: '验证', summary: '只读分析流程', node_ids: ['unit.u1'] }], nodes: [
      { id: 'unit.u1', kind: 'system', title: '验收系统', state: 'rules_preserved', sources: ['Assets/Documents/GameDesign/Overview.md'] },
      { id: 'rule.fixture', parent_id: 'unit.u1', kind: 'rule', title: '隔离规则', summary: '中文🙂 · 验证精确目标', state: 'needs_reconciliation', sources: ['Assets/Documents/GameDesign/Overview.md'] },
    ], relations: [{ from: 'unit.u1', to: 'rule.fixture', label: '规则' }] }),
    'Assets/Documents/GameDesign/ProjectBlueprint.md': '# 原生验收蓝图\n仅供隔离的宿主聊天测试。\n',
    'Assets/Documents/GameDesign/Overview.md': '# 验收设计\n分析只能进入已绑定的原聊天，独立窗口不得创建新模型任务。\n',
    'ProjectSettings/ProjectVersion.txt': 'm_EditorVersion: 6000.0.1f1\n',
  };
}

// The workbench also owns short-lived Node readers. Their executable is a copy
// under this unique fixture root, so exact executable identity safely includes
// even the first bootstrap invocation (which has no profile argument).
export function readerProcessHelperScript() {
  const source = processHelperScript();
  const branch = "  if ($null -eq $role) { return $null }";
  const filter = "Name='ccgui-next.exe' OR Name='powershell.exe' OR Name='msedgewebview2.exe'";
  assert(source.includes(branch) && source.includes(filter), 'Process helper contract changed');
  return source.replace(branch, "  if ($item.Name -ieq 'node.exe' -and [string]::Equals($item.ExecutablePath,[IO.Path]::Combine([IO.Path]::GetDirectoryName($PSCommandPath),'bin','node.exe'),[StringComparison]::OrdinalIgnoreCase)) { $role='plugin-reader' }\n" + branch)
    .replace(filter, filter + " OR Name='node.exe'");
}
export function readerWatchdogScript() {
  const source = watchdogScript();
  assert(source.includes("'fake-cli','webview'"), 'Watchdog role contract changed');
  return source.replace("'fake-cli','webview'", "'fake-cli','plugin-reader','webview'");
}

export function parseArgs(argv) {
  const options = {};
  for (let i = 0; i < argv.length; i++) {
    const arg = argv[i];
    if (arg === '--help') { options.help = true; continue; }
    if (arg === '--gui-only') { assert(!options.guiOnly, 'Repeated --gui-only'); options.guiOnly = true; continue; }
    if (arg === '--update-handoff') { assert(!options.updateHandoff, 'Repeated --update-handoff'); options.updateHandoff = true; continue; }
    assert(['--exe', '--url', '--plugin', '--artifacts'].includes(arg), `Unknown argument: ${arg}`);
    const key = arg.slice(2);
    assert(!options[key] && argv[i + 1] && !argv[i + 1].startsWith('--'), `Missing/repeated argument: ${arg}`);
    options[key] = argv[++i];
  }
  if (!options.help) {
    assert(!(options.guiOnly && options.updateHandoff), '--update-handoff requires the analysis scenario; cannot combine with --gui-only');
    for (const key of ['exe', 'plugin', 'artifacts']) assert(options[key] && path.isAbsolute(options[key]), `--${key} must be absolute`);
    assert(options.url, '--url is required');
    const url = new URL(options.url);
    assert(url.protocol === 'http:' && ['localhost', '127.0.0.1', '[::1]'].includes(url.hostname) && !url.username && !url.password && url.pathname === '/' && !url.search && !url.hash, '--url must be an explicit local Vite origin');
    assert(path.basename(options.exe).toLowerCase() === 'ccgui-next.exe' && /[\\/]debug[\\/]/i.test(options.exe), '--exe must be a debug ccgui-next.exe');
  }
  return options;
}

// --gui-only needs no CLI. All 12 engine paths point here in that mode; any
// unexpected model invocation fails loudly and is recorded in the report.
export function refusingCliScript(marker) {
  return '\uFEFF' + `[Console]::OutputEncoding = New-Object Text.UTF8Encoding($false)\nif ($args -contains '--version') { Write-Output '2.1.100 (Claude Code fixture)'; exit 0 }\nif ($args -contains '--help') { Write-Output 'Fixture only'; exit 0 }\nif ($args -notcontains '--input-format' -or $args -notcontains '--output-format') { exit 1 }\n[IO.File]::AppendAllText('${marker.replaceAll("'", "''")}', [string]$PID + [Environment]::NewLine)\n[Console]::Error.WriteLine('GUI fixture refuses model execution')\nexit 91\n`;
}

export function inputExpression(selector, value) {
  return `(()=>{const e=document.querySelector(${JSON.stringify(selector)});if(!e)throw Error('Missing input');const proto=e.tagName==='TEXTAREA'?HTMLTextAreaElement.prototype:HTMLInputElement.prototype;Object.getOwnPropertyDescriptor(proto,'value').set.call(e,${JSON.stringify(value)});e.dispatchEvent(new Event('input',{bubbles:true}));e.dispatchEvent(new Event('change',{bubbles:true}));return true;})()`;
}
export function clickExpression(text, scope = '') {
  return `(()=>{const root=${scope ? `document.querySelector(${JSON.stringify(scope)})` : 'document'};const buttons=[...(root?.querySelectorAll('button')||[])].filter(e=>e.textContent.trim()===${JSON.stringify(text)}&&!e.disabled&&e.getClientRects().length);if(buttons.length!==1)throw Error('Expected one visible button: '+${JSON.stringify(text)}+'; found '+buttons.length);buttons[0].click();return true;})()`;
}
const native = (command, args = {}) => `window.__TAURI_INTERNALS__.invoke(${JSON.stringify(command)},${JSON.stringify(args)})`;

export async function runSmoke(options) {
  parseArgs(['--exe', options.exe, '--url', options.url, '--plugin', options.plugin, '--artifacts', options.artifacts, ...(options.guiOnly ? ['--gui-only'] : []), ...(options.updateHandoff ? ['--update-handoff'] : [])]);
  assert(process.platform === 'win32', 'Native fixture requires Windows');
  assert(fs.statSync(options.exe).isFile(), 'Debug executable is missing');
  assert(fs.statSync(path.join(options.plugin, 'main.js')).isFile(), 'Built plugin main.js is missing');
  const manifest = readJson(path.join(options.plugin, 'manifest.json'));
  assert(manifest?.id === 'vesperix-workbench', 'This fixture only accepts vesperix-workbench');
  assert(!fs.existsSync(options.artifacts), '--artifacts must be a NEW directory');
  fs.mkdirSync(options.artifacts, { recursive: false });
  const root = options.artifacts;
  const profile = path.join(root, 'profile');
  const helper = path.join(root, 'process-helper.ps1');
  const guard = path.join(root, 'watchdog.ps1');
  const fake = path.join(root, 'bin', 'fake-claude.ps1');
  const workspace = path.join(root, 'workspace');
  const keepRunning = path.join(workspace, 'keep-running');
  const marker = path.join(root, 'unexpected-model-launches.txt');
  const reportPath = path.join(root, 'report.json');
  const report = { status: 'running', acceptanceScope: options.guiOnly ? 'native-gui-only; chat explicitly skipped' : options.updateHandoff ? 'native-gui-exact-chat-and-update-handoff' : 'native-gui-and-exact-chat', startedAt: new Date().toISOString(), profile, executable: options.exe,
    pluginSource: options.plugin, scenarios: [], cleanup: { complete: false },
    notCovered: [...(options.guiOnly ? ['Exact chat binding and receipt scenarios explicitly skipped with --gui-only.'] : []), 'Unique controller is checked by child module isolation and state continuity, not heap instance counting.', 'Model output is a deterministic fake Claude CLI; no real model or Unity runtime is executed.'] };
  let env, ps, child, main, phase = 'setup';
  let baseline, candidate;
  let launchExe = options.exe;
  const pages = new Set();
  const started = Date.now();
  const abort = new AbortController();
  const signal = () => abort.abort();
  process.on('SIGINT', signal); process.on('SIGTERM', signal);
  const save = () => fs.writeFileSync(reportPath, JSON.stringify(report, null, 2));
  const wait = async (label, action, timeout = 30_000) => {
    const until = Date.now() + timeout;
    while (Date.now() < until) {
      assert(!abort.signal.aborted, 'Fixture interrupted');
      assert(Date.now() - started < LIFETIME_SECONDS * 1000, 'Ten-minute lifetime exceeded');
      assert(!fs.existsSync(path.join(root, 'watchdog.fired.json')), 'Independent lifetime guard fired');
      const value = await action(); if (value) return value;
      await delay(150);
    }
    throw new Error(`Timeout: ${label}`);
  };
  const record = (name, facts) => { report.scenarios.push({ name, status: 'passed', facts }); save(); console.log(JSON.stringify({ scenario: name, status: 'passed' })); };
  const processCommand = async (operation = 'inspect', item) => {
    const args = ['-NoProfile', '-NonInteractive', '-ExecutionPolicy', 'Bypass', '-File', helper, '-Operation', operation, '-Profile', profile, '-FakeCli', fake];
    if (item) args.push('-TargetPid', String(item.pid), '-ExpectedExe', item.executable, '-ExpectedStarted', String(item.started));
    const result = await childOutput(ps, args, { env, cwd: root });
    assert(result.code === 0, 'Exact process identity helper failed; refusing unverified cleanup');
    return JSON.parse(result.stdout.trim());
  };
  const inventory = async () => { const items = await processCommand(); assert(Array.isArray(items), 'Invalid inventory'); return items; };
  const buttons = (page, text, scope) => page.evaluate(clickExpression(text, scope));
  const input = (page, selector, value) => page.evaluate(inputExpression(selector, value));
  const launches = () => fs.existsSync(path.join(workspace, 'launches.jsonl')) ? fs.readFileSync(path.join(workspace, 'launches.jsonl'), 'utf8').trim().split(/\r?\n/).filter(Boolean).map(line => JSON.parse(line.replace(/^\uFEFF/, ''))) : [];
  const chatState = () => main.evaluate(`(async()=>{const {useChatStore,sessionKey}=await import('/src/features/chat/store.ts');const s=useChatStore.getState(),a=s.active;if(!a||a.workspacePath!==${JSON.stringify(workspace)})return {ready:false};const session=s.bySession[sessionKey(a.engine,a.sessionId,a.workspacePath)];return {ready:!!session&&!session.loading,sessionId:a.sessionId,runId:session?.nativeTaskRunId||null,streaming:!!session?.streaming,error:session?.error||null,text:(session?.messages||[]).filter(m=>m.role==='assistant').map(m=>m.text||'').join(''),openTabs:s.openTabs.map(t=>({engine:t.engine,sessionId:t.sessionId,workspacePath:t.workspacePath}))};})()`);
  const windowLabels = async () => (await main.evaluate(native('plugin:window|get_all_windows'))).filter(label => label.startsWith('plugin-window-'));
  const docked = async () => wait('returned to main', () => main.evaluate("document.querySelector('[data-plugin-detached-state]')?.dataset.pluginDetachedState==='docked' && !!document.querySelector('.vwb')"));
  let bridge;
  const detach = async () => {
    await buttons(main, '弹出窗口');
    const label = await wait('one native detached window', async () => { const labels = await windowLabels(); assert(labels.length <= 1, 'Duplicate native windows'); return labels[0]; });
    const directory = path.join(bridge, 'windows', label);
    await wait('child fixture bridge', () => fs.existsSync(path.join(directory, 'ready.json')));
    const page = new FixturePage(directory); pages.add(page);
    await wait('child renderer and completed reader', () => page.evaluate("!!document.querySelector('[data-plugin-window-root] .vwb .vwb-footer') && document.querySelector('.vwb-truth-strip')?.textContent.includes('设计骨架已读取') && ![...document.querySelectorAll('.vwb-header-actions button')].some(e=>e.textContent==='读取中…')"));
    return { page, label };
  };
  const state = page => page.evaluate(`(async()=>{const data=await ${native('plugin_window_init')};const s=data.snapshot.state;return {windowId:data.windowId,registrationId:data.registrationId,view:s.view,query:s.query,selectedNodeId:s.selectedNodeId,ui:s.ui,projectPath:s.projectPath,nodeCount:s.project?.nodes?.length,target:s.target,requests:s.requests};})()`);
  const fullState = page => page.evaluate(`(async()=>{const data=await ${native('plugin_window_init')};return data.snapshot.state;})()`);
  try {
    for (const directory of ['bin', 'appdata', 'localappdata', 'tmp', 'profile/webview-data', 'profile/engine-home/.claude', 'profile/engine-home/.codex', 'profile/engine-home/.cursor']) fs.mkdirSync(path.join(root, directory), { recursive: true });
    env = environment(root, profile);
    ps = path.join(env.SystemRoot, 'System32/WindowsPowerShell/v1.0/powershell.exe');
    // Node is the sole real executable added to the isolated PATH, for the
    // plugin's read-only backend. No user PATH, model CLI or credentials leak.
    fs.copyFileSync(process.execPath, path.join(root, 'bin', 'node.exe'), fs.constants.COPYFILE_EXCL);
    if (!options.guiOnly) {
      for (const [relative, content] of Object.entries(fixtureGameFiles())) {
        const filename = path.join(workspace, relative); fs.mkdirSync(path.dirname(filename), { recursive: true }); writeNew(filename, content);
      }
      fs.mkdirSync(path.join(workspace, '.claude'), { recursive: true });
      writeNew(path.join(workspace, '.claude/settings.local.json'), JSON.stringify({ env: { CLAUDE_CONFIG_DIR: env.CLAUDE_CONFIG_DIR } }));
    }
    writeNew(fake, options.guiOnly ? refusingCliScript(marker) : fakeClaudeScript(workspace, randomUUID()));
    writeNew(helper, readerProcessHelperScript()); writeNew(guard, readerWatchdogScript());
    const config = fixtureEngineConfiguration(fake);
    writeNew(path.join(profile, 'settings.json'), JSON.stringify({ ...config.bins, autoTitleEnabled: false, defaultClaudeUltracode: false, codexDesktopHandoffEnabled: false, dshAutoStart: false, webRelayOn: false, systemProxyEnabled: false, petEnabled: false, language: 'zh' }));
    writeNew(path.join(profile, 'config.json'), JSON.stringify(config.config));
    save();
    const vite = await fetch(new URL('/src/features/plugins/windows/bootstrap.tsx', options.url), { signal: AbortSignal.timeout(5000) });
    assert(vite.ok && (await vite.text()).includes('startPluginWindowApp'), 'Explicit Vite origin does not serve this project');
    if (options.updateHandoff) {
      phase = 'package-update-fixture';
      const probeResult = await childOutput(options.exe, ['--task-worker-probe', '--dev-profile', profile], { env, cwd: root });
      assert(probeResult.code === 0, 'Worker package probe failed');
      const probe = JSON.parse(probeResult.stdout.trim());
      const inputs = handoffPackageOptions(options.exe, root, probe, readJson(path.join(PROJECT, 'src-tauri/tauri.conf.json')).version, randomUUID());
      baseline = packageLocal(inputs.baseline); candidate = packageLocal(inputs.candidate);
      launchExe = path.join(baseline.output, 'ccgui-next.exe');
      report.handoff = { baselineHash: baseline.manifestSha256, candidateHash: candidate.manifestSha256, schemaHash: probe.schemaHash, manualDevelopmentProfilePluginActivation: false };
      save();
    }
    const args = ['-NoProfile', '-NonInteractive', '-ExecutionPolicy', 'Bypass', '-File', guard, '-ControllerPid', String(process.pid), '-ControllerExe', process.execPath, '-Root', root, '-Profile', profile, '-FakeCli', fake, '-Helper', helper, '-LifetimeSeconds', String(LIFETIME_SECONDS)];
    const launcher = path.join(root, 'launch-watchdog.ps1');
    writeNew(launcher, watchdogLauncherScript(ps, args, root));
    const launched = await childOutput(ps, ['-NoProfile', '-NonInteractive', '-ExecutionPolicy', 'Bypass', '-File', launcher], { env, cwd: root });
    assert(launched.code === 0, 'Watchdog launch failed');
    const watchdog = JSON.parse(launched.stdout.trim());
    await wait('watchdog ready', () => { const ready = readJson(path.join(root, 'watchdog.ready.json')); return ready?.pid === watchdog.pid && ready.controller === process.pid; }, 10_000);
    phase = 'boot';
    const stdout = fs.openSync(path.join(root, 'host.stdout.log'), 'wx'); const stderr = fs.openSync(path.join(root, 'host.stderr.log'), 'wx');
    try { child = spawn(launchExe, ['--dev-profile', profile], { env, cwd: root, detached: true, windowsHide: true, stdio: ['ignore', stdout, stderr] }); }
    finally { fs.closeSync(stdout); fs.closeSync(stderr); }
    let spawnError; child.on('error', error => { spawnError = error; });
    bridge = path.join(profile, 'runtime-fixture-bridge', String(child.pid));
    await wait('main fixture bridge', () => { if (spawnError) throw spawnError; const ready = readJson(path.join(bridge, 'ready.json')); return ready?.pid === child.pid && ready.bridgeVersion === 1; }, 90_000);
    report.ownedPid = (await inventory()).find(item => item.pid === child.pid && item.role === 'host');
    assert(report.ownedPid, 'Could not verify launched profile owner');
    assert(pathKey(report.ownedPid.executable) === pathKey(launchExe), 'Launched host executable identity mismatch');
    main = new FixturePage(bridge); pages.add(main);
    await wait('React main mounted', () => main.evaluate("document.documentElement.dataset.appMounted==='1'"), 60_000);
    const ownership = await main.evaluate(`(async()=>({profile:await ${native('development_profile_active')},settings:await ${native('get_app_settings')},origin:location.origin}))()`);
    report.launchIsolation = { developmentProfile: ownership.profile, fixtureEngineMatches: ownership.settings.claudeBin === fake, origin: ownership.origin, expectedOrigin: new URL(options.url).origin };
    save();
    assert(ownership.profile && ownership.settings.claudeBin === fake && ownership.origin === new URL(options.url).origin, 'Wrong profile, engine or Vite origin');
    const guide = await main.evaluate("(async()=>{const {useOnboardingStore}=await import('/src/features/onboarding/store.ts');useOnboardingStore.getState().autoStartIfFirstInstall();return useOnboardingStore.getState().open;})()");
    if (guide) await wait('feature guide dismissal', () => main.evaluate("(async()=>{document.querySelector('[data-testid=onboarding-close-button]')?.click();const {useOnboardingStore}=await import('/src/features/onboarding/store.ts');return !useOnboardingStore.getState().open&&!document.querySelector('[data-testid=onboarding-tour-overlay]');})()"));
    phase = 'install-reader';
    await main.evaluate(`(async()=>{const info=await ${native('plugin_install_from_path', { path: options.plugin })};const {loadPlugin}=await import('/src/features/plugins/runtime/loader.ts');await loadPlugin({info});return info.id;})()`);
    await wait('plugin sidebar', () => main.evaluate("[...document.querySelectorAll('button')].some(e=>e.textContent.trim()==='游戏工作台')"));
    await buttons(main, '游戏工作台');
    await wait('real Node project read', () => main.evaluate("!!document.querySelector('.vwb-unit-card') && document.querySelector('.vwb-truth-strip')?.textContent.includes('设计骨架已读取')"), 60_000);
    record('real-plugin-reader', await main.evaluate("({projectPath:document.querySelector('.vwb-project-path').textContent,footer:document.querySelector('.vwb-footer').textContent})"));
    await main.evaluate("(()=>{const e=document.querySelector('.vwb-checkbox-label input');if(e?.checked)e.click();return true;})()");
    phase = 'edit-unsent-drafts';
    await main.evaluate("(()=>{document.querySelector('.vwb-unit-card').click();return true;})()");
    await wait('focus form', () => main.evaluate("!!document.querySelector('.vwb-focus-layout .vwb-form-grid input')"));
    await input(main, '.vwb-form-grid input', '原生对象草稿 👩‍💻');
    await buttons(main, '创意空间', '.vwb-tabs'); await input(main, '.vwb-form-grid input', '原生创意草稿'); await input(main, '.vwb-form-grid textarea', '多行中文🙂\n未提交的想法');
    await buttons(main, '工作记录', '.vwb-tabs'); await input(main, '.vwb-form-grid input', '原生全局工作草稿');
    await buttons(main, '绑定目录', '.vwb'); await input(main, '.vwb-path-form input', 'Z:/unsent-directory-草稿');
    await input(main, '.vwb input[type=search]', 'unit.');
    let opened = await detach();
    const original = await state(opened.page);
    assert(original.nodeCount > 0 && original.query === 'unit.' && original.selectedNodeId && original.ui.pathDraft === 'Z:/unsent-directory-草稿', 'View/object/search/path state lost');
    for (const text of ['原生对象草稿 👩‍💻', '原生创意草稿', '多行中文🙂', '原生全局工作草稿']) assert(JSON.stringify(original.ui).includes(text), `Missing form draft: ${text}`);
    record('unsent-drafts-detached', original);
    for (let attempt = 0; attempt < 2; attempt++) {
      await wait('detached focus button ready', () => main.evaluate("document.querySelector('[data-plugin-detached-state]')?.dataset.pluginDetachedState==='detached' && [...document.querySelectorAll('button')].some(e=>e.textContent.trim()==='显示独立窗口'&&!e.disabled)"));
      await buttons(main, '显示独立窗口');
    }
    await wait('repeated focus completed', () => main.evaluate("document.querySelector('[data-plugin-detached-state]')?.dataset.pluginDetachedState==='detached'"));
    assert(JSON.stringify(await windowLabels()) === JSON.stringify([opened.label]), 'Repeated open created another window');
    record('repeat-open-single-window', { label: opened.label });
    phase = 'child-isolation-geometry';
    const isolated = await opened.page.evaluate(`(async()=>{let rejection;try{await ${native('host_chat_ready', { ready: true })}}catch(e){rejection=String(e)}return {rejection,rendererMounted:document.documentElement.dataset.appMounted||null,modules:performance.getEntriesByType('resource').map(e=>new URL(e.name).pathname).filter(p=>['/src/bootstrap','/src/features/chat/store','/src/features/plugins/runtime/loader'].some(prefix=>p.startsWith(prefix)))};})()`);
    // AppCrashBoundary marks any healthy React root, including dedicated windows.
    // Main-only module loading and native admission are the isolation evidence.
    assert(isolated.rejection && /main/i.test(isolated.rejection) && isolated.modules.length === 0 && isolated.rendererMounted === '1', 'Child renderer failed, started main runtime, or accepted host_chat_ready');
    record('child-authority-isolation', isolated);
    const before = await opened.page.evaluate(`(async()=>({size:await ${native('plugin:window|inner_size', { label: opened.label })},position:await ${native('plugin:window|outer_position', { label: opened.label })}}))()`);
    const monitors = await main.evaluate(native('plugin:window|available_monitors'));
    const destination = chooseMonitorDestination(before.position, before.size, monitors);
    await opened.page.evaluate(`(async()=>{await ${native('plugin:window|set_size', { label: opened.label, value: { Logical: { width: 520, height: 720 } } })};await ${native('plugin:window|set_position', { label: opened.label, value: { Physical: destination.position } })};return true;})()`);
    const after = await wait('native resize/move', async () => { const v = await opened.page.evaluate(`(async()=>({size:await ${native('plugin:window|inner_size', { label: opened.label })},position:await ${native('plugin:window|outer_position', { label: opened.label })},viewport:innerWidth,scroll:document.documentElement.scrollWidth,client:document.documentElement.clientWidth,workbenchScroll:document.querySelector('.vwb').scrollWidth,workbenchClient:document.querySelector('.vwb').clientWidth}))()`); return (v.size.width !== before.size.width || v.size.height !== before.size.height) && (v.position.x !== before.position.x || v.position.y !== before.position.y) && v; });
    assert(after.scroll <= after.client + 1 && after.workbenchScroll <= after.workbenchClient + 1, 'Narrow child has horizontal overflow');
    if (destination.crossMonitor) {
      const target = destination.target;
      assert(after.position.x >= target.position.x && after.position.x < target.position.x + target.size.width
        && after.position.y >= target.position.y && after.position.y < target.position.y + target.size.height, 'Detached window did not move onto the second monitor');
    }
    record('native-resize-move-narrow-layout', { before, after, monitors, crossMonitor: destination.crossMonitor, targetMonitor: destination.target });
    phase = 'return-close-continuity';
    for (let round = 1; round <= 2; round++) {
      await buttons(opened.page, '返回主窗口'); await docked();
      opened = await detach();
      const returned = await state(opened.page);
      assert(returned.query === original.query && returned.selectedNodeId === original.selectedNodeId && JSON.stringify(returned.ui.forms) === JSON.stringify(original.ui.forms), 'Return changed selection/search/form drafts');
      const lastValue = `立即关闭草稿 ${round} 中文🙂`;
      // Dispatch input and CloseRequested in the same WebView turn; no await
      // between them. The child must flush its pending action queue itself.
      await opened.page.evaluate(`(()=>{${inputExpression('.vwb-path-form input', lastValue)};void ${native('plugin:window|close', { label: opened.label })};return true;})()`);
      await docked();
      await wait('immediate edit flushed', () => main.evaluate(`document.querySelector('.vwb-path-form input')?.value===${JSON.stringify(lastValue)}`));
      opened = await detach();
      const closed = await state(opened.page);
      assert(closed.ui.pathDraft === lastValue && closed.query === original.query && closed.selectedNodeId === original.selectedNodeId && JSON.stringify(closed.ui.forms) === JSON.stringify(original.ui.forms), 'Close changed state or lost final keystroke');
      record(`return-and-native-close-round-${round}`, { label: opened.label, selectedNodeId: closed.selectedNodeId, query: closed.query, lastValue, forms: closed.ui.forms });
    }
    if (!options.guiOnly) {
      phase = 'chat-bind-isolated-game';
      assert(launches().length === 0, 'A model task was unexpectedly launched during GUI-only setup');
      await buttons(opened.page, '返回主窗口'); await docked();
      // The existing path editor is still open from the draft scenarios. This
      // is a normal user binding action, and the destination is newly generated.
      await input(main, '.vwb-path-form input', workspace);
      await buttons(main, '读取此工程', '.vwb-path-form');
      await wait('isolated game loaded by actual Node backend', () => main.evaluate(`document.querySelector('.vwb-project-path')?.textContent.replaceAll('\\\\','/').toLowerCase()===${JSON.stringify(pathKey(workspace))} && document.querySelector('.vwb-truth-strip')?.textContent.includes('设计骨架已读取')`), 60_000);
      // Search was intentionally retained by the transfer scenarios; clear it
      // through the normal input before selecting a card in the new project.
      await input(main, '.vwb input[type=search]', '');
      await wait('isolated game overview cards', () => main.evaluate("!!document.querySelector('.vwb-unit-card')"));
      writeNew(keepRunning, 'seed turn running\n');
      await main.evaluate(`(async()=>{const {useChatStore}=await import('/src/features/chat/store.ts');await useChatStore.getState().init();await useChatStore.getState().addWorkspace(${JSON.stringify(workspace)});if(useChatStore.getState().actionError)throw Error('Fixture workspace registration failed');useChatStore.getState().setActiveEngine('claude');useChatStore.getState().startNewChat(${JSON.stringify(workspace)});useChatStore.getState().setPermission('manual');useChatStore.getState().setClaudeHaikuAssist(false);await useChatStore.getState().send('Seed the isolated native workbench fixture.',[],{computerUse:false});return true;})()`, 60_000);
      const seed = await wait('real loaded seed chat', async () => { const s = await chatState(); assert(!s.error, `Seed chat failed: ${s.error}`); return s.ready && s.sessionId && s.runId && s.streaming && s.text.includes('CCGUI_SMOKE#') && launches().length === 1 && s; }, 60_000);
      fs.unlinkSync(keepRunning);
      await wait('seed result completed', async () => { const s = await chatState(); assert(!s.error, `Seed completion failed: ${s.error}`); return s.ready && s.sessionId === seed.sessionId && !s.streaming; }, 45_000);
      assert(launches().length === 1, 'Seed created more than one fake CLI launch');
      // A chat action may bring the normal conversation surface to the front.
      // Reopen through the registered sidebar, leaving the loaded chat intact.
      await buttons(main, '游戏工作台');
      await wait('isolated workbench visible', () => main.evaluate("!!document.querySelector('.vwb-unit-card')"));
      await buttons(main, '绑定当前会话', '.vwb');
      await wait('normal SDK current chat binding', () => main.evaluate("[...document.querySelectorAll('.vwb button')].some(e=>e.textContent==='解除绑定')"));
      await main.evaluate("(()=>{document.querySelector('.vwb-unit-card').click();return true;})()");
      opened = await detach();
      const bound = await state(opened.page);
      assertExactTarget(bound.target, workspace, seed.sessionId);
      assert(bound.requests.length === 0, 'Fresh isolated game already has analysis requests');
      record('exact-chat-ui-binding', { workspace, seed: { sessionId: seed.sessionId, runId: seed.runId }, target: bound.target, fakeLaunches: launches().length });
      phase = 'same-analysis-across-windows';
      writeNew(keepRunning, 'analysis turn running\n');
      // Only this UI click submits analysis. All subsequent calls observe the
      // real SDK/native request; no controller, target or receipt is injected.
      await buttons(opened.page, '让 AI 只读分析', '.vwb');
      const accepted = await wait('same-chat analysis executing', async () => {
        const snapshot = await state(opened.page); assert(snapshot.requests.length <= 1, 'One click created duplicate requests');
        const request = snapshot.requests[0];
        if (request && ['failed', 'unknown', 'awaiting_cost_approval', 'awaiting_permission'].includes(request.status)) throw new Error(`Analysis did not execute: ${request.status}: ${request.error || ''}`);
        const s = await chatState(); assert(!s.error, `Analysis chat failed: ${s.error}`);
        assert(launches().length <= 2, 'Analysis launched duplicate CLI processes');
        return request?.status === 'executing' && request.runId && request.text?.includes('CCGUI_SMOKE#') && s.streaming && s.runId === request.runId && launches().length === 2 && request;
      }, 60_000);
      assertExactTarget(accepted.target, workspace, seed.sessionId);
      assert(TARGET_FIELDS.every(key => accepted.target[key] === bound.target[key]), 'Analysis retargeted the bound chat');
      const runningLaunches = launches();
      await buttons(opened.page, '返回主窗口'); await docked();
      const duringDock = await chatState();
      assert(duringDock.streaming && duringDock.sessionId === seed.sessionId && duringDock.runId === accepted.runId, 'Returning interrupted or replaced the analysis run');
      opened = await detach();
      const afterTransfer = await wait('same request receipt after re-detach', async () => { const r = (await state(opened.page)).requests.find(item => item.requestId === accepted.requestId); return r?.status === 'executing' && r; });
      assertSameRequest(accepted, afterTransfer);
      assert(JSON.stringify(launches()) === JSON.stringify(runningLaunches), 'Moving the view restarted the model');
      record('same-analysis-stream-after-transfer', { requestId: accepted.requestId, runId: accepted.runId, target: accepted.target, status: afterTransfer.status, fakeLaunches: launches().length });
      if (options.updateHandoff) {
        phase = 'update-handoff-prepare-evidence';
        const draft = '自更新期间未提交草稿 👩‍💻';
        const pathDraft = 'Z:/handoff-unsent-目录';
        await input(opened.page, '.vwb-form-grid input', draft);
        await buttons(opened.page, '绑定目录', '.vwb');
        await input(opened.page, '.vwb-path-form input', pathDraft);
        await input(opened.page, '.vwb input[type=search]', 'rule.fixture');
        const expected = await wait('owner confirms handoff inputs', async () => {
          const s = await fullState(opened.page);
          return s.query === 'rule.fixture' && s.ui.pathDraft === pathDraft && Object.values(s.ui.forms).some(form => form.title === draft) && !s.ui.busy.chatAction && s;
        });
        assertSameRequest(accepted, expected.requests[0]);
        // Select the real plugin side panel as well. Production preparation
        // must close both this selection and the detached center surface.
        const beforeSurfaces = await main.evaluate("(async()=>{const {setLayoutPanelRuntime,captureLayoutPanelRuntime}=await import('/src/features/chat/use-layout-panels.ts');const {usePluginTabsStore}=await import('/src/features/plugins/runtime/center-tabs.ts');setLayoutPanelRuntime('plugin:vesperix-workbench:context');return {tabs:usePluginTabsStore.getState().tabs,panel:captureLayoutPanelRuntime().panelTab};})()");
        assert(beforeSurfaces.tabs.includes('plugin:vesperix-workbench:main') && beforeSurfaces.panel === 'plugin:vesperix-workbench:context', 'Handoff lacks both selected plugin surfaces');
        const workerDirectory = path.join(profile, 'runtime/task-workers');
        const workerManifests = fs.readdirSync(workerDirectory, { withFileTypes: true }).filter(entry => entry.isDirectory()).map(entry => readJson(path.join(workerDirectory, entry.name, 'manifest.json'))).filter(Boolean);
        const workerManifest = workerManifests.find(item => item.runId === accepted.runId && pathKey(item.profile) === pathKey(profile));
        const beforeProcesses = await inventory();
        const worker = beforeProcesses.find(item => item.role === 'worker' && item.pid === workerManifest?.pid && item.started === workerManifest.processStartTime);
        const cli = beforeProcesses.find(item => item.role === 'fake-cli' && item.pid === runningLaunches.at(-1).pid);
        assert(worker && cli, 'Could not verify original analysis worker and fake CLI identities');
        const oldHost = report.ownedPid;
        report.handoff.expectedState = expected;
        report.handoff.before = { host: oldHost, worker, cli, surfaces: beforeSurfaces, floatingLabel: opened.label, launches: runningLaunches };
        save();
        await wait('production updater supported', () => main.evaluate("(async()=>{const {useLiveUpdateStore}=await import('/src/features/update/live-update.ts');return useLiveUpdateStore.getState().support==='supported';})()"));
        const priorStatus = await main.evaluate(native('live_update_status'));
        // A fresh profile has not committed any update yet. Running a packaged
        // executable alone must not invent an active release in the update store.
        assert(priorStatus.state?.active === null && priorStatus.state?.transaction === null, 'Fresh fixture unexpectedly contains an earlier update');
        report.handoff.initialUpdateState = priorStatus.state;
        phase = 'update-handoff-stage';
        const scheduled = await main.evaluate(scheduleUpdateExpression(candidate.output, candidate.manifestSha256));
        assert(scheduled?.scheduled, 'Stage command did not acknowledge scheduling');
        const candidateExe = path.join(profile, 'runtime-updates/releases', candidate.manifestSha256, 'ccgui-next.exe');
        const nextHost = await wait('candidate native host and fixture bridge', async () => {
          const update = readJson(path.join(profile, 'runtime-updates/state.json'));
          report.handoff.lastTransaction = update?.transaction ?? null;
          assert(!['Failed', 'RolledBack'].includes(update?.transaction?.phase), `Native update failed: ${update?.transaction?.failureReason || update?.transaction?.phase}`);
          const hosts = (await inventory()).filter(item => item.role === 'host' && item.pid !== oldHost.pid && pathKey(item.executable) === pathKey(candidateExe));
          assert(hosts.length <= 1, 'Multiple candidate hosts started');
          if (!hosts.length) return null;
          const directory = path.join(profile, 'runtime-fixture-bridge', String(hosts[0].pid));
          const ready = readJson(path.join(directory, 'ready.json'));
          return ready?.pid === hosts[0].pid && ready.bridgeVersion === 1 && { host: hosts[0], directory };
        }, 180_000);
        for (const page of pages) page.close();
        bridge = nextHost.directory;
        main = new FixturePage(bridge); pages.add(main);
        report.ownedPid = nextHost.host;
        phase = 'update-handoff-plugin-prewarm';
        // This is the one dev-profile exception: bootstrap intentionally skips
        // plugin activation. React mounts only after checkpoint initialization;
        // wait for that boundary before importing a module that registers owners,
        // then activate while the normal health loop awaits those participants.
        // Never invoke checkpoint resume, health or prepare-close from here.
        await wait('candidate initialized checkpoint before plugin registration', () => main.evaluate("document.documentElement.dataset.appMounted==='1'"), 60_000);
        await main.evaluate(`(async()=>{performance.setResourceTimingBufferSize(10000);if(!await ${native('development_profile_active')})throw Error('Successor is not isolated');const settings=await ${native('get_app_settings')};if(settings.claudeBin!==${JSON.stringify(fake)})throw Error('Successor engine isolation mismatch');const installed=await ${native('plugin_list')};const info=installed.find(item=>item.id==='vesperix-workbench');if(!info?.enabled)throw Error('Installed workbench unavailable for checkpoint registration');const {loadPlugin}=await import('/src/features/plugins/runtime/loader.ts');await loadPlugin({info});return info.id;})()`, 60_000);
        report.handoff.manualDevelopmentProfilePluginActivation = true;
        save();
        await wait('candidate React main mounted', () => main.evaluate("document.documentElement.dataset.appMounted==='1'"), 60_000);
        assert(await main.evaluate(`location.origin===${JSON.stringify(new URL(options.url).origin)}`), 'Candidate uses another frontend origin');
        const committed = await wait('public native update status committed', async () => {
          const status = await main.evaluate(native('live_update_status'));
          assert(!['Failed', 'RolledBack'].includes(status.state?.transaction?.phase), `Candidate health failed: ${status.state?.transaction?.failureReason}`);
          return status.state?.transaction?.phase === 'Committed' && status.state.transaction.candidate.manifestSha256 === candidate.manifestSha256 && status.state.active?.manifestSha256 === candidate.manifestSha256 && status;
        }, 60_000);
        const closedSurfaces = await main.evaluate("(async()=>{const {usePluginTabsStore}=await import('/src/features/plugins/runtime/center-tabs.ts');const {captureLayoutPanelRuntime}=await import('/src/features/chat/use-layout-panels.ts');return {tabs:usePluginTabsStore.getState().tabs,panel:captureLayoutPanelRuntime().panelTab,workbenchVisible:[...document.querySelectorAll('.vwb')].some(e=>e.getClientRects().length>0)};})()");
        assert(!closedSurfaces.tabs.some(key => key.startsWith('plugin:vesperix-workbench:')) && !closedSurfaces.panel.startsWith('plugin:') && !closedSurfaces.workbenchVisible && (await windowLabels()).length === 0, 'Production updater did not close plugin surfaces');
        const afterProcesses = await inventory();
        assert(!afterProcesses.some(item => item.pid === oldHost.pid && item.started === oldHost.started), 'Original host did not retire');
        for (const originalProcess of [worker, cli]) assert(afterProcesses.some(item => item.pid === originalProcess.pid && item.started === originalProcess.started && item.role === originalProcess.role && pathKey(item.executable) === pathKey(originalProcess.executable)), `Handoff replaced the ${originalProcess.role} process`);
        assert(JSON.stringify(launches()) === JSON.stringify(runningLaunches), 'Handoff relaunched the model');
        record('update-auto-closes-workbench-and-commits', { transactionId: committed.state.transaction.id, activeHash: committed.state.active.manifestSha256, beforeSurfaces, closedSurfaces, previousHostPid: oldHost.pid, successorHostPid: nextHost.host.pid, sameWorker: worker, sameFakeCli: cli, manualDevelopmentProfilePluginActivation: true });
        phase = 'update-handoff-restored-workbench';
        await wait('restored plugin sidebar registration', () => main.evaluate("[...document.querySelectorAll('button')].some(e=>e.textContent.trim()==='游戏工作台')"));
        await buttons(main, '游戏工作台');
        await wait('restored workbench reader ready', () => main.evaluate("document.querySelector('.vwb-truth-strip')?.textContent.includes('设计骨架已读取')"));
        opened = await detach();
        const restored = await wait('restored original analysis continues', async () => {
          const s = await fullState(opened.page);
          assert(s.requests.length <= 1, 'New plugin initialization resubmitted analysis');
          return s.requests[0]?.runId === accepted.runId && s.requests[0]?.status === 'executing' && s;
        }, 45_000);
        assertRestoredWorkbenchState(expected, restored);
        const restoredChat = await chatState();
        assert(restoredChat.ready && restoredChat.streaming && restoredChat.sessionId === seed.sessionId && restoredChat.runId === accepted.runId, 'Successor did not retain the loaded streaming chat');
        assert(JSON.stringify(launches()) === JSON.stringify(runningLaunches), 'Reopening the restored plugin restarted the analysis');
        report.handoff.restoredState = restored;
        record('update-restores-unsent-state-and-exact-analysis', { view: restored.view, query: restored.query, selectedNodeId: restored.selectedNodeId, ui: restored.ui, target: restored.target, requestId: restored.requests[0].requestId, runId: restored.requests[0].runId, fakeLaunches: launches().length });
        // Resume the existing refusal scenario through normal navigation only
        // after the restored search/view/drafts have been checked unchanged.
        await buttons(opened.page, '对象细节', '.vwb-tabs');
      }
      fs.unlinkSync(keepRunning);
      const completed = await wait('same request terminal receipt', async () => {
        const snapshot = await state(opened.page); assert(snapshot.requests.length === 1, 'Unexpected second analysis request');
        const r = snapshot.requests[0]; assertSameRequest(accepted, r);
        if (['failed', 'unknown'].includes(r.status)) throw new Error(`Analysis terminal failure: ${r.error || r.status}`);
        const s = await chatState(); return r.status === 'completed' && !r.unsaved && !s.streaming && r;
      }, 60_000);
      assert(launches().length === 2, 'Expected exactly seed + analysis launches');
      record('same-analysis-terminal-receipt', { requestId: completed.requestId, runId: completed.runId, target: completed.target, status: completed.status, text: completed.text, fakeLaunches: launches().length });
      phase = 'unavailable-target-refusal';
      await buttons(opened.page, '返回主窗口'); await docked();
      // closeTab uses the real application's close path. Starting an empty
      // replacement makes accidental retargeting observable without a new CLI.
      await main.evaluate(`(async()=>{const {useChatStore}=await import('/src/features/chat/store.ts');const s=useChatStore.getState();s.closeTab('claude',${JSON.stringify(seed.sessionId)},${JSON.stringify(workspace)});useChatStore.getState().startNewChat(${JSON.stringify(workspace)});return !useChatStore.getState().openTabs.some(t=>t.engine==='claude'&&t.sessionId===${JSON.stringify(seed.sessionId)}&&t.workspacePath===${JSON.stringify(workspace)});})()`).then(closed => assert(closed, 'Original loaded chat was not closed'));
      await buttons(main, '游戏工作台');
      await wait('preserved workbench target', () => main.evaluate("[...document.querySelectorAll('.vwb button')].some(e=>e.textContent==='解除绑定')"));
      await buttons(main, '让 AI 只读分析', '.vwb');
      const refusal = await wait('explicit original target refusal', () => main.evaluate("(()=>{const text=document.querySelector('.vwb-banner--error')?.textContent||'';return text.includes('绑定会话已不可访问')&&text.includes('请求没有改投其他会话')&&text;})()"));
      opened = await detach();
      const refused = await state(opened.page);
      assertExactTarget(refused.target, workspace, seed.sessionId);
      assert(refused.requests.length === 1, 'Rejected analysis created another durable request');
      assertSameRequest(completed, refused.requests[0]);
      await delay(1200);
      assert(launches().length === 2, 'Unavailable target started or redirected a model task');
      record('unavailable-exact-target-refused', { error: refusal, retainedTarget: refused.target, unchangedRequestId: completed.requestId, fakeLaunches: launches().length });
    }
    phase = 'reload-disable-cleanup';
    const oldLabel = opened.label;
    await main.evaluate(`(async()=>{const {reloadPlugin}=await import('/src/features/plugins/runtime/loader.ts');const all=await ${native('plugin_list')};await reloadPlugin({info:all.find(p=>p.id==='vesperix-workbench')});return true;})()`);
    await wait('reload closes old window', async () => !(await windowLabels()).includes(oldLabel));
    await docked(); opened = await detach();
    assert(opened.label !== oldLabel, 'Reload reused old native generation');
    record('reload-disposes-old-window', { oldLabel, newLabel: opened.label });
    await main.evaluate(`(async()=>{await ${native('plugin_set_enabled', { id: 'vesperix-workbench', enabled: false })};const {unloadPlugin}=await import('/src/features/plugins/runtime/loader.ts');unloadPlugin('vesperix-workbench');return true;})()`);
    await wait('disable closes all child windows', async () => (await windowLabels()).length === 0);
    await delay(1800);
    assert((await windowLabels()).length === 0, 'Disabled window revived');
    assert(!fs.existsSync(marker), 'Unexpected model process was attempted');
    assert(launches().length === (options.guiOnly ? 0 : 2), 'Unexpected final model launch count');
    record('disable-does-not-revive', { windows: [], fakeLaunches: launches().length, unexpectedModelLaunches: 0 });
    phase = 'main-exit-cleans-floating-window';
    await main.evaluate(`(async()=>{const info=await ${native('plugin_set_enabled', { id: 'vesperix-workbench', enabled: true })};const {loadPlugin}=await import('/src/features/plugins/runtime/loader.ts');await loadPlugin({info});return true;})()`);
    await wait('plugin re-enabled for exit check', () => main.evaluate("[...document.querySelectorAll('button')].some(e=>e.textContent.trim()==='游戏工作台')"));
    await buttons(main, '游戏工作台');
    await wait('re-enabled reader ready', () => main.evaluate("document.querySelector('.vwb-truth-strip')?.textContent.includes('设计骨架已读取')"));
    opened = await detach();
    // The real main Destroyed path must also retire its still-open child. Let
    // this fixture command receipt persist before destruction ends the process.
    await main.evaluate(`(()=>{setTimeout(()=>{void ${native('plugin:window|destroy', { label: 'main' })}.catch(()=>{});},200);return true;})()`);
    await wait('main and child native processes exited', async () => (await inventory()).every(item => item.role === 'watchdog'), 45_000);
    record('main-exit-cleans-floating-window', { detachedLabel: opened.label, remainingAppProcesses: [] });
    report.status = 'passed';
  } catch (error) {
    report.status = 'failed'; report.failure = { phase, message: String(error.stack || error).slice(0, 3000) };
    if (main) try { report.domAtFailure = await main.evaluate("document.body.innerText.slice(0,12000)", 2000); } catch { /* Original failure remains authoritative. */ }
  } finally {
    const errors = [];
    try {
      if (fs.existsSync(keepRunning)) fs.unlinkSync(keepRunning);
      if (ps && fs.existsSync(helper)) {
        report.cleanup.ownedBefore = await inventory();
        for (const role of ['supervisor', 'worker', 'host-mcp', 'host', 'fake-cli', 'plugin-reader', 'webview']) for (const item of (await inventory()).filter(item => item.role === role)) {
          try { await processCommand('terminate', item); } catch (error) { errors.push(String(error.message)); }
        }
        const remainingWork = (await inventory()).filter(item => item.role !== 'watchdog');
        if (remainingWork.length === 0) {
          writeNew(path.join(root, 'watchdog.cancel'), 'Owned processes stopped\n'); await delay(600);
          for (const item of (await inventory()).filter(item => item.role === 'watchdog')) await processCommand('terminate', item);
        } else report.cleanup.lifetimeGuardLeftArmed = true;
        report.cleanup.remainingOwnedPids = await inventory();
        report.cleanup.complete = report.cleanup.remainingOwnedPids.length === 0 && errors.length === 0;
      } else report.cleanup.complete = !child?.pid;
    } catch (error) { errors.push(String(error.message)); }
    for (const page of pages) page.close();
    report.cleanup.errors = errors;
    report.cleanup.profileRetainedForEvidence = fs.existsSync(profile);
    if (!report.cleanup.complete || errors.length) report.status = 'failed';
    report.finishedAt = new Date().toISOString(); save();
    process.removeListener('SIGINT', signal); process.removeListener('SIGTERM', signal);
  }
  return { report, reportPath, exitCode: report.status === 'passed' ? 0 : 1 };
}

if (process.argv[1] && pathToFileURL(path.resolve(process.argv[1])).href === import.meta.url) {
  try {
    const options = parseArgs(process.argv.slice(2));
    if (options.help) console.log('node scripts/test-plugin-window-smoke.mjs --exe <absolute debug ccgui-next.exe> --url http://localhost:1420 --plugin <absolute dist/plugin> --artifacts <NEW absolute directory> [--gui-only | --update-handoff]');
    else { const result = await runSmoke(options); console.log(JSON.stringify({ status: result.report.status, report: result.reportPath, notCovered: result.report.notCovered })); process.exitCode = result.exitCode; }
  } catch (error) { console.error(String(error.stack || error)); process.exitCode = 1; }
}
