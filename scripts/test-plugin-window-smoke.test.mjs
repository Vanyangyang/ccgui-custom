import test from 'node:test';
import assert from 'node:assert/strict';
import path from 'node:path';
import vm from 'node:vm';
import { parseArgs, inputExpression, clickExpression, refusingCliScript, readerProcessHelperScript, readerWatchdogScript, fixtureGameFiles, assertExactTarget, assertSameRequest, assertRestoredWorkbenchState, handoffPackageOptions, scheduleUpdateExpression, chooseMonitorDestination, TARGET_FIELDS, LIFETIME_SECONDS } from './test-plugin-window-smoke.mjs';
import { fixtureEngineConfiguration } from './test-live-update-smoke.mjs';

const valid = () => ['--exe', path.resolve('src-tauri/target/debug/ccgui-next.exe'), '--url', 'http://localhost:1420', '--plugin', path.resolve('../vesperix-workbench/dist/plugin'), '--artifacts', path.resolve('.artifacts/new-window-fixture')];
test('cross-monitor destination uses actual monitor bounds, including negative origins', () => {
  const monitors = [{ position: { x: 0, y: 0 }, size: { width: 2560, height: 1440 } }, { position: { x: 2560, y: -183 }, size: { width: 2560, height: 1440 } }];
  const destination = chooseMonitorDestination({ x: 200, y: 100 }, { width: 1000, height: 760 }, monitors);
  assert.equal(destination.crossMonitor, true); assert.equal(destination.target, monitors[1]);
  assert.deepEqual(destination.position, { x: 2620, y: -123 });
  assert.equal(chooseMonitorDestination({ x: 200, y: 100 }, { width: 1000, height: 760 }, monitors.slice(0, 1)).crossMonitor, false);
});
test('requires explicit isolated fixture arguments and debug executable', () => {
  assert.equal(parseArgs(valid()).url, 'http://localhost:1420');
  assert.equal(parseArgs(valid()).guiOnly, undefined);
  assert.equal(parseArgs([...valid(), '--gui-only']).guiOnly, true);
  assert.throws(() => parseArgs([...valid(), '--gui-only', '--gui-only']));
  assert.equal(parseArgs([...valid(), '--update-handoff']).updateHandoff, true);
  assert.throws(() => parseArgs([...valid(), '--update-handoff', '--update-handoff']));
  assert.throws(() => parseArgs([...valid(), '--gui-only', '--update-handoff']), /requires the analysis/);
  assert.deepEqual(parseArgs(['--help']), { help: true });
  for (const args of [[], valid().slice(0, -2), [...valid(), '--url', 'http://localhost:1420'], [...valid(), '--unknown', 'x']]) assert.throws(() => parseArgs(args));
  for (const url of ['https://localhost:1420', 'http://example.com', 'http://user:pass@localhost:1420', 'http://localhost:1420/path', 'http://localhost:1420/?x=1']) {
    const args = valid(); args[3] = url; assert.throws(() => parseArgs(args));
  }
  const release = valid(); release[1] = path.resolve('target/release/ccgui-next.exe'); assert.throws(() => parseArgs(release));
  const relative = valid(); relative[5] = '../plugin'; assert.throws(() => parseArgs(relative));
});
test('generated DOM input preserves literal unicode, lines and executable-looking text', () => {
  class Input { set value(value) { this.current = value; } }
  class Textarea extends Input {}
  const e = new Input(); e.tagName = 'INPUT'; e.events = []; e.dispatchEvent = event => e.events.push(event.type);
  const value = "中文👩‍💻\n'` ${notExecuted} </script>";
  const context = { HTMLInputElement: Input, HTMLTextAreaElement: Textarea, document: { querySelector: () => e }, Event: class { constructor(type) { this.type = type; } } };
  assert.equal(vm.runInNewContext(inputExpression('input', value), context), true);
  assert.equal(e.current, value); assert.deepEqual(e.events, ['input', 'change']);
});
test('click expression refuses duplicate or disabled actions instead of guessing', () => {
  let count = 0;
  const button = { textContent: ' 返回主窗口 ', getClientRects: () => [1], click: () => count++ };
  const context = { document: { querySelectorAll: () => [button] } };
  assert.equal(vm.runInNewContext(clickExpression('返回主窗口'), context), true); assert.equal(count, 1);
  context.document.querySelectorAll = () => [button, button]; assert.throws(() => vm.runInNewContext(clickExpression('返回主窗口'), context));
  context.document.querySelectorAll = () => [{ ...button, disabled: true }]; assert.throws(() => vm.runInNewContext(clickExpression('返回主窗口'), context));
});
test('all twelve engines including Cursor are pinned and non-Claude disabled', () => {
  const fake = path.resolve('fixture/fake-claude.ps1'); const cfg = fixtureEngineConfiguration(fake);
  assert.equal(Object.keys(cfg.bins).length, 12); assert.equal(cfg.bins.cursorBin, fake);
  assert.ok(Object.values(cfg.bins).every(value => value === fake));
  for (const [engine, config] of Object.entries(cfg.config)) assert.equal(config.current, engine === 'claude' ? '__local_settings_json__' : '__disabled__');
  const source = refusingCliScript("C:/fixture's/unexpected.txt");
  assert.ok(source.includes("C:/fixture''s/unexpected.txt")); assert.ok(source.includes('exit 91')); assert.ok(source.includes("'--version'"));
  assert.ok(source.includes("-notcontains '--input-format'"), 'Metadata probes are not mislabeled as model turns');
  assert.equal(LIFETIME_SECONDS, 600);
});
test('reader cleanup retains exact identity checks and watchdog includes reader role', () => {
  const helper = readerProcessHelperScript();
  assert.ok(helper.includes("'bin','node.exe'"));
  assert.ok(helper.includes("OR Name='node.exe'"));
  assert.ok(helper.includes('$owned.started -ne $ExpectedStarted'));
  assert.ok(helper.includes('$handle.MainModule.FileName,$ExpectedExe'));
  assert.ok(readerWatchdogScript().includes("'fake-cli','plugin-reader','webview'"));
});
test('generated game is bounded self-contained data, with no source-project references', () => {
  const files = fixtureGameFiles();
  for (const name of Object.keys(files)) assert.ok(!path.isAbsolute(name) && !name.split('/').includes('..'));
  assert.ok(files['ProjectSettings/ProjectVersion.txt'].includes('6000.0.1f1'));
  const skeleton = JSON.parse(files['Assets/Documents/GameDesign/Skeleton.json']);
  assert.equal(skeleton.schema_version, 1); assert.equal(skeleton.nodes.length, 2);
  for (const node of skeleton.nodes) for (const source of node.sources) assert.ok(Object.hasOwn(files, source));
  assert.ok(skeleton.nodes.some(n => n.id === skeleton.entry_ids[0]));
  assert.ok(skeleton.entry_ids.every(id => /^unit\.u\d+$/.test(id)), 'Workbench overview recognizes canonical unit IDs');
  assert.ok(!JSON.stringify(files).includes('G:/u2dProject'));
});
test('seven-field target and request identity checks reject retargeting or restarted runs', () => {
  const workspace = path.resolve('fixture/workspace');
  const sessionId = '15899530-8316-4250-8950-ce6e478cdacf';
  const target = { client: 'ccgui', clientInstanceId: 'fixture-document', windowId: 'fixture-window', engine: 'claude', nativeSessionId: sessionId, guiSessionId: sessionId, workspacePath: workspace };
  assert.doesNotThrow(() => assertExactTarget(target, workspace, sessionId));
  for (const field of TARGET_FIELDS) assert.throws(() => assertExactTarget({ ...target, [field]: '' }, workspace, sessionId));
  assert.throws(() => assertExactTarget({ ...target, workspacePath: path.resolve('other/workspace') }, workspace, sessionId));
  const before = { requestId: 'request-one', runId: 'run-one', target };
  assert.doesNotThrow(() => assertSameRequest(before, { ...before, status: 'completed' }));
  for (const field of TARGET_FIELDS) assert.throws(() => assertSameRequest(before, { ...before, target: { ...target, [field]: `${target[field]}-other` } }));
  assert.throws(() => assertSameRequest(before, { ...before, runId: 'restarted-run' }));
  assert.throws(() => assertSameRequest(before, { ...before, requestId: 'duplicated-request' }));
});
test('handoff packages share verified schema and resources but distinct owned outputs and identities', () => {
  const root = path.resolve('fixture'); const exe = path.resolve('target/debug/ccgui-next.exe');
  const probe = { protocol: 1, schemaHash: 'a'.repeat(64) };
  const result = handoffPackageOptions(exe, root, probe, '1.2.3', 'unique');
  assert.equal(result.baseline.exe, exe); assert.equal(result.candidate.exe, exe);
  assert.equal(result.baseline.schemaHash, probe.schemaHash); assert.equal(result.candidate.schemaHash, probe.schemaHash);
  assert.equal(result.baseline.resources, result.candidate.resources);
  assert.equal(result.candidate.version, '1.2.3'); assert.equal(result.candidate.mode, 'working-tree');
  assert.equal(path.dirname(result.baseline.output), root); assert.equal(path.dirname(result.candidate.output), root);
  assert.notEqual(result.baseline.output, result.candidate.output); assert.notEqual(result.baseline.releaseId, result.candidate.releaseId);
  for (const bad of [null, { protocol: 2, schemaHash: probe.schemaHash }, { protocol: 1, schemaHash: 'bad' }]) assert.throws(() => handoffPackageOptions(exe, root, bad, '1.2.3', 'unique'));
});
test('restoration comparison preserves drafts and full identity while allowing stream progress and fresh busy state', () => {
  const target = Object.fromEntries(TARGET_FIELDS.map(field => [field, `value-${field}`]));
  const expected = { projectPath: '/fixture', view: 'focus', query: 'rule.fixture', selectedNodeId: 'unit.u1', autoRefresh: false,
    ui: { pathOpen: true, pathDraft: 'Z:/未提交', forms: { focus: { title: '中文👩‍💻', hypothesis: '' } }, stages: {}, limits: {}, busy: { chatAction: 'analyze' } },
    target: { ...target, status: 'idle' }, requests: [{ requestId: 'request', runId: 'run', target, status: 'executing', text: 'first' }] };
  const restored = structuredClone(expected); restored.target = target; restored.ui.busy = {}; restored.requests[0].text = 'first plus more';
  assert.doesNotThrow(() => assertRestoredWorkbenchState(expected, restored));
  for (const mutate of [s => { s.query = ''; }, s => { s.ui.forms.focus.title += 'lost'; }, s => { s.ui.pathDraft = ''; }, s => { s.target.windowId = 'other'; }, s => { s.requests[0].runId = 'new'; }, s => { s.requests.push(s.requests[0]); }]) {
    const invalid = structuredClone(restored); mutate(invalid); assert.throws(() => assertRestoredWorkbenchState(expected, invalid));
  }
});
test('update command acknowledges before scheduling production stagePackage, preserving literal paths', async () => {
  const directory = "C:/fixture/中文 '`${notCode}/candidate"; const hash = 'b'.repeat(64);
  const expression = scheduleUpdateExpression(directory, hash).replace("import('/src/features/update/live-update.ts')", 'loadUpdater()');
  let callback; const calls = [];
  const result = await vm.runInNewContext(expression, {
    loadUpdater: async () => ({ useLiveUpdateStore: { getState: () => ({ stagePackage: async (...args) => { calls.push(args); } }) } }),
    setTimeout: (fn, ms) => { callback = fn; assert.equal(ms, 200); }, console,
  });
  assert.equal(result.scheduled, true); assert.equal(calls.length, 0);
  callback(); await Promise.resolve(); assert.deepEqual(calls[0], [directory, hash]);
  assert.ok(!expression.includes('preparePluginViews')); assert.ok(!expression.includes('resume'));
});
