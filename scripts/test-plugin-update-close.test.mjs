import test from 'node:test';
import assert from 'node:assert/strict';
import path from 'node:path';
import fs from 'node:fs';
import { fileURLToPath } from 'node:url';
import { parseArgs, disabledEngineConfiguration, refusingMetadataScript, scheduleUpdateExpression, assertHiddenMain, hiddenMainExpression, LIFETIME_SECONDS } from './test-plugin-update-close.mjs';

const args = () => ['--exe', path.resolve('debug/ccgui-next.exe'), '--url', 'http://localhost:1420', '--plugin', path.resolve('dist/plugin'), '--artifacts', path.resolve('new-artifacts')];

test('strict native fixture arguments reject alternative modes and nonlocal origins', () => {
  assert.equal(parseArgs(args()).url, 'http://localhost:1420');
  const forward = args(); forward[1] = forward[1].replaceAll('\\', '/');
  assert.equal(parseArgs(forward).exe, forward[1]);
  for (const flag of ['--gui-only', '--update-handoff', '--analysis', '--managed-child']) assert.throws(() => parseArgs([...args(), flag]));
  for (const url of ['https://localhost:1420', 'http://localhost:1421', 'http://example.com:1420', 'http://localhost:1420/?x=1', 'http://user@localhost:1420']) {
    const bad = args(); bad[3] = url; assert.throws(() => parseArgs(bad));
  }
  assert.throws(() => parseArgs([...args(), '--exe', path.resolve('debug/ccgui-next.exe')]));
  const relative = args(); relative[7] = 'relative'; assert.throws(() => parseArgs(relative));
  const release = args(); release[1] = path.resolve('release/ccgui-next.exe'); assert.throws(() => parseArgs(release));
});

test('all twelve engine paths are owned and every provider is disabled', () => {
  const stub = path.resolve('owned/bin/disabled-engine.ps1');
  const config = disabledEngineConfiguration(stub);
  assert.equal(Object.keys(config.bins).length, 12);
  assert.equal(Object.keys(config.config).length, 12);
  assert.ok(Object.values(config.bins).every(value => value === stub));
  assert.ok(Object.values(config.config).every(value => value.current === '__disabled__' && Object.keys(value.providers).length === 0));
  assert.equal(config.bins.qoderCnBin, stub);
});

test('generic refusing executable permits only exact metadata invocations', () => {
  const script = refusingMetadataScript("C:/owned/a'b.txt");
  assert.match(script, /\$args.Count -eq 1 -and \$args\[0\] -eq '--version'/);
  assert.match(script, /\$args.Count -eq 1 -and \$args\[0\] -eq '--help'/);
  assert.match(script, /AppendAllText\('C:\/owned\/a''b.txt'/);
  assert.match(script, /exit 91/);
  assert.match(script, /'provider list --json'/);
  assert.match(script, /-contains \(\$args -join ' '\)\) \{ exit 1 \}/);
  assert.doesNotMatch(script, /ReadLine|ReadToEnd|stdin|auth.*token/i);
  assert.doesNotMatch(script, /Claude|CCGUI_SMOKE|stream-json|emit|Start-Process/i);
});

test('native main visibility and sole-window contract fail closed', () => {
  assertHiddenMain({ visible: false, windows: ['main'] });
  for (const value of [{ visible: true, windows: ['main'] }, { visible: false, windows: ['main', 'child'] }, { windows: ['main'] }, null]) assert.throws(() => assertHiddenMain(value));
  assert.match(hiddenMainExpression, /plugin:window\|is_visible/);
  assert.match(hiddenMainExpression, /plugin:window\|get_all_windows/);
});

test('update only schedules normal store stagePackage', () => {
  const expression = scheduleUpdateExpression('C:/owned/candidate', 'a'.repeat(64));
  assert.match(expression, /setTimeout/);
  assert.match(expression, /getState\(\).stagePackage\(/);
  assert.doesNotMatch(expression, /prepare|activate|checkpoint|health/);
  assert.equal(LIFETIME_SECONDS, 600);
});

test('source never creates chats, detached windows, model streams or submits forms', () => {
  const source = fs.readFileSync(fileURLToPath(new URL('./test-plugin-update-close.mjs', import.meta.url)), 'utf8');
  assert.doesNotMatch(source, /fakeClaudeScript|startNewChat|setActiveEngine|\.send\(|plugin_window_init|new WebviewWindow|\.show\(|\.setFocus\(|requestSubmit\(|\.submit\(/);
  assert.match(source, /detached: true, windowsHide: true/);
  assert.match(source, /await mount\(next.directory\)/);
  assert.match(source, /phase === 'Committed'/);
  assert.match(source, /report.cleanup.remaining.length === 0/);
  assert.match(source, /autoTitleEnabled: false/);
  assert.match(source, /dshAutoStart: false, webRelayOn: false, systemProxyEnabled: false, petEnabled: false/);
});
