import assert from "node:assert/strict";
import { existsSync, readdirSync, readFileSync } from "node:fs";
import path from "node:path";
import test from "node:test";
import { fileURLToPath } from "node:url";
import { changelogEntryFor } from "../src/version/changelog.ts";

const root = path.resolve(path.dirname(fileURLToPath(import.meta.url)), "..");
const read = (rel: string) => readFileSync(path.join(root, rel), "utf8");

test("package.json, tauri.conf.json, and src-tauri/Cargo.toml share the same base version", () => {
  const pkg = JSON.parse(read("package.json")) as { version: string };
  const tauri = JSON.parse(read("src-tauri/tauri.conf.json")) as { version: string };
  const cargoToml = read("src-tauri/Cargo.toml");
  const packageSection = cargoToml.split(/^\[package\]\r?\n/m)[1]?.split(/^\[/m)[0] ?? "";
  const cargoVersion = packageSection.match(/^version\s*=\s*"([^"]+)"/m)?.[1];

  assert.ok(cargoVersion, "could not read [package].version from src-tauri/Cargo.toml");
  assert.equal(tauri.version, pkg.version, "src-tauri/tauri.conf.json version must match package.json");
  assert.equal(cargoVersion, pkg.version, "src-tauri/Cargo.toml version must match package.json");
});

test("every versioned release-note markdown file has a matching entry in src/version/changelog.ts", () => {
  const missing: string[] = [];

  const releasesDir = path.join(root, "docs/releases");
  if (existsSync(releasesDir)) {
    for (const name of readdirSync(releasesDir)) {
      if (!name.endsWith(".md")) continue;
      const stem = name.slice(0, -3);
      // Only check versioned release files (e.g. 1.1.1+protected.35.md), not undated/snapshot notes like main-2026-10-26.md.
      if (!/^\d+\.\d+\.\d+/.test(stem)) continue;
      if (!changelogEntryFor(stem)) missing.push(`docs/releases/${name} -> ${stem}`);
    }
  }

  for (const name of readdirSync(root)) {
    const match = /^RELEASE_NOTES_(v?\d+\.\d+\.\d+[^.]*)\.md$/i.exec(name);
    if (!match) continue;
    if (!changelogEntryFor(match[1])) missing.push(`${name} -> ${match[1]}`);
  }

  assert.deepEqual(
    missing,
    [],
    "版本发布记录文件必须同步登记在 src/version/changelog.ts 的 CHANGELOG_DATA 中",
  );
});
