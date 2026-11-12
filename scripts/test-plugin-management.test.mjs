import test from 'node:test';
import assert from 'node:assert/strict';
import path from 'node:path';
import fs from 'node:fs';
import { parseArgs, fixtureCallExpression, assertCandidate, assertActive, assertDisabled, PLUGIN_ID, VERSION, LIFETIME_SECONDS } from './test-plugin-management.mjs';
import { disabledEngineConfiguration, refusingMetadataScript, assertHiddenMain } from './test-plugin-update-close.mjs';

const argv = () => ['--exe', path.resolve('debug/ccgui-next.exe'), '--url', 'http://localhost:1420', '--plugin', path.resolve('dist'), '--artifacts', path.resolve('new-fixture')];
const active = () => ({ committed: true, activation: 'active', installed: { id: PLUGIN_ID, version: VERSION, enabled: true }, runtime: { state: 'active', loadedVersion: VERSION, error: null }, error: null });

test('CLI admits only explicit local debug paths and fresh-output argument shape', () => {
  assert.equal(parseArgs(argv()).url, 'http://localhost:1420');
  for (const flag of ['--analysis', '--gui-only', '--managed-child', '--update-handoff']) assert.throws(() => parseArgs([...argv(), flag]));
  for (const url of ['http://localhost:1421', 'https://localhost:1420', 'http://remote:1420', 'http://localhost:1420/?x=1']) {
    const bad = argv(); bad[3] = url; assert.throws(() => parseArgs(bad));
  }
  const relative = argv(); relative[7] = 'relative'; assert.throws(() => parseArgs(relative));
  const release = argv(); release[1] = path.resolve('release/ccgui-next.exe'); assert.throws(() => parseArgs(release));
  assert.throws(() => parseArgs([...argv(), '--plugin', path.resolve('other')]));
});

test('relay expression safely carries only the four management methods', () => {
  for (const method of ['get_plugin_status', 'install_plugin', 'reload_plugin', 'list_plugins']) {
    const expression = fixtureCallExpression(method, { path: 'C:/owned/a"b', expectedVersion: VERSION });
    assert.match(expression, /^window\.__TAURI_INTERNALS__\.invoke\("host_chat_plugin_fixture_call",/);
    const args = JSON.parse(expression.slice(expression.indexOf(',') + 1, -1));
    assert.equal(args.method, method); assert.equal(args.arguments.path, 'C:/owned/a"b');
  }
  for (const method of ['send', 'analyze', 'create_session', 'plugin_install_from_path']) assert.throws(() => fixtureCallExpression(method));
});

test('inspection requires exact identity, absent installation and permission delta', () => {
  const candidate = { installed: null, runtime: { loadedVersion: null }, candidate: { id: PLUGIN_ID, version: VERSION, permissions: ['storage'] }, newPermissions: ['storage'] };
  assertCandidate(candidate, ['storage']);
  for (const changed of [{ installed: {} }, { runtime: { loadedVersion: VERSION } }, { newPermissions: [] }, { candidate: { ...candidate.candidate, version: '0.2.0' } }]) assert.throws(() => assertCandidate({ ...candidate, ...changed }, ['storage']));
});

test('commit acceptance requires actual runtime version, enabled state and no error', () => {
  assertActive(active());
  for (const changed of [{ committed: false }, { activation: 'failed' }, { error: 'failure' }, { runtime: { state: 'active', loadedVersion: '0.2.0' } }, { installed: { ...active().installed, enabled: false } }]) assert.throws(() => assertActive({ ...active(), ...changed }));
  const rejected = { ...active(), committed: false, activation: 'not-committed', error: 'version mismatch' };
  assertActive(rejected, false);
  assert.throws(() => assertActive({ ...rejected, error: null }, false));
  assert.throws(() => assertActive({ ...rejected, runtime: { state: 'installed', loadedVersion: null } }, false));
});

test('disabled reload must remain unloaded and disabled', () => {
  const disabled = { ...active(), activation: 'disabled', installed: { ...active().installed, enabled: false }, runtime: { state: 'installed', loadedVersion: null } };
  assertDisabled(disabled);
  for (const changed of [{ runtime: active().runtime }, { installed: active().installed }, { committed: false }, { error: 'failure' }]) assert.throws(() => assertDisabled({ ...disabled, ...changed }));
});

test('isolation reuses refusing metadata stub and requires one hidden main', () => {
  const stub = path.resolve('owned/bin/disabled-engine.ps1');
  const configuration = disabledEngineConfiguration(stub);
  assert.equal(Object.keys(configuration.bins).length, 12);
  assert.ok(Object.values(configuration.bins).every(value => value === stub));
  assert.ok(Object.values(configuration.config).every(value => value.current === '__disabled__' && Object.keys(value.providers).length === 0));
  assert.match(refusingMetadataScript('C:/owned/marker'), /exit 91/);
  assertHiddenMain({ visible: false, windows: ['main'] });
  assert.throws(() => assertHiddenMain({ visible: true, windows: ['main'] }));
  assert.throws(() => assertHiddenMain({ visible: false, windows: ['main', 'child'] }));
});

test('native runner stays inert on import and uses bounded identity-checked cleanup', () => {
  const source = fs.readFileSync(new URL('./test-plugin-management.mjs', import.meta.url), 'utf8');
  assert.equal(LIFETIME_SECONDS, 300);
  assert.match(source, /import\.meta\.url === pathToFileURL/);
  assert.match(source, /detached: true, windowsHide: true/);
  assert.match(source, /readerWatchdogScript\(\)/);
  assert.match(source, /'-ExpectedExe', item\.executable, '-ExpectedStarted', String\(item\.started\)/);
  assert.match(source, /report\.cleanup\.remaining\.length === 0/);
  assert.match(source, /Freeze source and restart Vite freshly/);
  assert.match(source, /autoTitleEnabled: false/);
  assert.match(source, /role === 'worker'/);
  assert.doesNotMatch(source, /fakeClaudeScript|startNewChat|setActiveEngine|\.send\(|new WebviewWindow|\.show\(|\.setFocus\(|requestSubmit\(|\.submit\(|task-worker-probe|packageLocal|plugin_window_init/);
  assert.doesNotMatch(source, /import\('\/src\/features\/plugins\/runtime\/loader\.ts'\)/);
});
