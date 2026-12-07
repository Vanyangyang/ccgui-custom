// @vitest-environment node
import { readFileSync } from "node:fs";
import path from "node:path";
import { describe, expect, it } from "vitest";
import { CHANGELOG_DATA, changelogEntryFor, sameVersion } from "./changelog";

// Strictly reads frontend-scoped manifests (see scripts/check-stages.mjs) so
// Vitest stage caching stays sound; cross-stack Cargo.toml and docs/releases
// alignment lives in tests/release-version-sync.test.ts.
const root = path.resolve(".");
const readJson = <T,>(rel: string): T => JSON.parse(readFileSync(path.join(root, rel), "utf8")) as T;

describe("version and changelog contract", () => {
  it("keeps package.json and tauri.conf.json versions aligned", () => {
    const pkg = readJson<{ version: string }>("package.json");
    const tauri = readJson<{ version: string }>("src-tauri/tauri.conf.json");
    expect(pkg.version).toMatch(/^\d+\.\d+\.\d+/);
    expect(tauri.version).toBe(pkg.version);
  });

  it("matches CHANGELOG_DATA[0] to the current protected distribution version", () => {
    const pkg = readJson<{ version: string }>("package.json");
    const manifest = readJson<{ patchRevision: number }>(".custom/manifest.json");
    const expectedVersion = `${pkg.version}+protected.${manifest.patchRevision}`;

    expect(CHANGELOG_DATA.length).toBeGreaterThan(0);
    expect(
      sameVersion(CHANGELOG_DATA[0].version, expectedVersion),
      `CHANGELOG_DATA[0].version (${CHANGELOG_DATA[0].version}) 应与当前发布版本 ${expectedVersion} 一致`,
    ).toBe(true);
    expect(changelogEntryFor(expectedVersion)).toBe(CHANGELOG_DATA[0]);
    expect(changelogEntryFor(`v${expectedVersion}`)).toBe(CHANGELOG_DATA[0]);
  });

  it("requires unique versions, valid YYYY-MM-DD dates, and non-empty bilingual content", () => {
    const seen = new Set<string>();
    const duplicates: string[] = [];
    const badDates: string[] = [];
    const emptyContent: string[] = [];

    for (const entry of CHANGELOG_DATA) {
      const normalized = entry.version.trim().replace(/^v/i, "").toLowerCase();
      if (seen.has(normalized)) duplicates.push(entry.version);
      seen.add(normalized);

      if (!/^\d{4}-\d{2}-\d{2}$/.test(entry.date) || Number.isNaN(Date.parse(`${entry.date}T00:00:00Z`))) {
        badDates.push(`${entry.version}:${entry.date}`);
      }
      if (!entry.content.zh.trim()) emptyContent.push(`${entry.version}:zh`);
      if (!entry.content.en.trim()) emptyContent.push(`${entry.version}:en`);
    }

    expect(duplicates, "duplicate versions in CHANGELOG_DATA").toEqual([]);
    expect(badDates, "invalid ISO dates in CHANGELOG_DATA").toEqual([]);
    expect(emptyContent, "empty zh/en content in CHANGELOG_DATA").toEqual([]);
  });
});
