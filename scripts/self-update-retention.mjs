// Retention for the self-update build cache and the packages the desktop host asks
// it to produce. Every auto-build adds a frozen batch, a resource copy, a package and
// a log, and each new fingerprint adds a frontend or native artifact; nothing else
// ever removes them. Call only while holding build.lock: no other builder can then
// be reading an entry that is removed here.
import fs from 'node:fs';
import path from 'node:path';
import { randomUUID } from 'node:crypto';

const DAY = 24 * 60 * 60 * 1000;
export const RETENTION = Object.freeze({ maxAgeMs: 7 * DAY, keepArtifacts: 3, keepPackages: 5, keepLogs: 20 });

const UUID = '[0-9a-f]{8}-[0-9a-f]{4}-[0-9a-f]{4}-[0-9a-f]{4}-[0-9a-f]{12}';
// `force` publishes beside an existing entry as `<kind>-<key>-<uuid>`.
const ARTIFACT = new RegExp(`^(frontend|native)-[0-9a-f]{64}(?:-${UUID})?$`, 'i');
// Per-build scratch. With the lock held, any that exist belong to a finished or
// crashed build (`.snapshot-*` came from an earlier builder version).
const SCRATCH = new RegExp(`^\\.(?:batch-${UUID}\\.json|resources-${UUID}|building-(?:frontend|native)-${UUID}|snapshot-${UUID}|pruning-${UUID})$`, 'i');
const PRUNING = new RegExp(`^\\.pruning-${UUID}$`, 'i');
// The host writes batch-<id>.json and asks for pkg-<id>; staging copies the package
// into the release store, so neither is read after its build.
const BATCH = new RegExp(`^batch-(${UUID})\\.json$`, 'i');
const PACKAGE = new RegExp(`^pkg-(${UUID})(?:\\.build-report\\.json)?$`, 'i');
const LOG = new RegExp(`^${UUID}\\.log$`, 'i');

function listing(directory) {
  let names;
  try { names = fs.readdirSync(directory); } catch (error) { if (error.code === 'ENOENT') return []; throw error; }
  return names.map(name => {
    const filename = path.join(directory, name);
    return { name, filename, mtime: fs.lstatSync(filename).mtimeMs };
  });
}

/**
 * Removes per-build scratch, and every artifact, package, batch or log that is both
 * older than `maxAgeMs` and outside the newest `keep*` of its kind. Cache hits
 * refresh an artifact's mtime, so age means time since last use.
 * Returns what was removed and what could not be (left for the next build).
 */
export function pruneSelfUpdateArtifacts(root, { now = Date.now(), limits = RETENTION } = {}) {
  const removed = [];
  const failed = [];
  const remove = ({ name, filename }) => {
    try {
      if (fs.lstatSync(filename).isDirectory() && !PRUNING.test(name)) {
        // Rename first: an interrupted delete must never leave a partial directory
        // under a name a later build would trust as a verified cache entry.
        const trash = path.join(path.dirname(filename), `.pruning-${randomUUID()}`);
        fs.renameSync(filename, trash);
        filename = trash;
      }
      // rm unlinks links instead of following them.
      fs.rmSync(filename, { recursive: true, force: true });
      removed.push(name);
    } catch (error) {
      failed.push(`${name}: ${error.code ?? error.message}`);
    }
  };
  const expire = (groups, keep) => groups
    .sort((a, b) => b.mtime - a.mtime)
    .slice(keep)
    .filter(group => now - group.mtime > limits.maxAgeMs)
    .forEach(group => group.items.forEach(remove));
  const single = item => ({ mtime: item.mtime, items: [item] });

  const cache = path.join(root, '.artifacts/self-update-cache');
  const entries = listing(cache);
  entries.filter(item => SCRATCH.test(item.name)).forEach(remove);
  for (const kind of ['frontend', 'native']) {
    expire(entries.filter(item => ARTIFACT.exec(item.name)?.[1].toLowerCase() === kind).map(single), limits.keepArtifacts);
  }
  expire(listing(path.join(cache, 'logs')).filter(item => LOG.test(item.name)).map(single), limits.keepLogs);

  // A batch file, its package and the package's build report expire together.
  const packages = path.join(root, '.artifacts/self-update-packages');
  const packageEntries = listing(packages);
  packageEntries.filter(item => PRUNING.test(item.name)).forEach(remove);
  const batches = new Map();
  for (const [item, id] of [
    ...entries.map(item => [item, BATCH.exec(item.name)?.[1]]),
    ...packageEntries.map(item => [item, PACKAGE.exec(item.name)?.[1]]),
  ]) {
    if (!id) continue;
    const group = batches.get(id.toLowerCase()) ?? { mtime: 0, items: [] };
    group.mtime = Math.max(group.mtime, item.mtime);
    group.items.push(item);
    batches.set(id.toLowerCase(), group);
  }
  expire([...batches.values()], limits.keepPackages);
  return { removed, failed };
}
