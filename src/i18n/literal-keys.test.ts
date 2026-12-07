// @vitest-environment node
import { readdirSync, readFileSync } from "node:fs";
import path from "node:path";
import ts from "typescript";
import { describe, expect, it } from "vitest";
import { en } from "./en";
import { zh } from "./zh";

// Every literal `t("namespace.key")` in production code must resolve in both
// languages; otherwise the UI shows the raw key (e.g. a sidebar badge reading
// `chat.selfDevWorkspaceBadge`). Dynamic keys are out of scope.
const SOURCE = /\.(ts|tsx)$/;
const TEST = /\.(test|spec)\.(ts|tsx)$/;
const LITERAL = /\bt\("([a-zA-Z][\w]*\.[\w.]+)"/g;
const CJK = /[\u4e00-\u9fff]/;
const PLACEHOLDER = /\{\{\s*([a-zA-Z0-9_.-]+)\s*\}\}/g;
const USER_FACING_ATTRS = new Set([
  "title",
  "aria-label",
  "placeholder",
  "alt",
  "label",
  "busyLabel",
  "tooltip",
]);

function literalKeys(): Map<string, string> {
  const found = new Map<string, string>();
  const root = path.resolve("src");
  for (const entry of readdirSync(root, { recursive: true, encoding: "utf8" })) {
    if (!SOURCE.test(entry) || TEST.test(entry)) continue;
    const text = readFileSync(path.join(root, entry), "utf8");
    for (const match of text.matchAll(LITERAL)) if (!found.has(match[1])) found.set(match[1], entry);
  }
  return found;
}

/** Strings, plural `_other` forms and `returnObjects` arrays all count. */
function resolves(messages: Record<string, unknown>, key: string): boolean {
  if (messages[key] !== undefined) return true; // flat "ns.key" entries
  const parts = key.split(".");
  const leaf = parts.pop()!;
  let node: unknown = messages;
  for (const part of parts) node = node && typeof node === "object" ? (node as Record<string, unknown>)[part] : undefined;
  if (!node || typeof node !== "object") return false;
  const values = node as Record<string, unknown>;
  return values[leaf] !== undefined || values[`${leaf}_other`] !== undefined;
}

function flattenLeaves(value: unknown, prefix = "", out = new Map<string, string>()): Map<string, string> {
  if (typeof value === "string") {
    out.set(prefix, value);
    return out;
  }
  if (Array.isArray(value)) {
    value.forEach((item, index) => flattenLeaves(item, `${prefix}[${index}]`, out));
    return out;
  }
  if (value && typeof value === "object") {
    for (const [key, child] of Object.entries(value as Record<string, unknown>)) {
      flattenLeaves(child, prefix ? `${prefix}.${key}` : key, out);
    }
  }
  return out;
}

function placeholders(text: string): string[] {
  return [...new Set([...text.matchAll(PLACEHOLDER)].map((m) => m[1]))].sort();
}

function placeholdersCompatible(key: string, a: string[], b: string[]): boolean {
  if (a.length === b.length && a.every((item, idx) => item === b[idx])) return true;
  // Singular / zero English plural forms may spell out "1" / "no" instead of interpolating {{count}}.
  if (/(?:_one|_zero)$/.test(key)) {
    const stripCount = (list: string[]) => list.filter((item) => item !== "count");
    const sa = stripCount(a);
    const sb = stripCount(b);
    return sa.length === sb.length && sa.every((item, idx) => item === sb[idx]);
  }
  return false;
}

function collectStringLiterals(node: ts.Node, out: ts.StringLiteralLike[]): void {
  if (ts.isStringLiteral(node) || ts.isNoSubstitutionTemplateLiteral(node)) {
    out.push(node);
    return;
  }
  if (ts.isTemplateExpression(node)) {
    // Flag static Chinese fragments inside template literals used directly in UI props.
    if (CJK.test(node.head.text)) out.push(ts.factory.createStringLiteral(node.head.text));
    for (const span of node.templateSpans) {
      if (CJK.test(span.literal.text)) out.push(ts.factory.createStringLiteral(span.literal.text));
      collectStringLiterals(span.expression, out);
    }
    return;
  }
  if (ts.isCallExpression(node)) {
    // Skip arguments to t("...") or helper calls — only direct JSX attribute fallbacks/expressions count.
    return;
  }
  ts.forEachChild(node, (child) => collectStringLiterals(child, out));
}

describe("literal i18n keys", () => {
  it("resolve in zh and en", () => {
    const keys = literalKeys();
    expect(keys.size).toBeGreaterThan(1000);
    const missing = [...keys]
      .filter(([key]) => !resolves(zh, key) || !resolves(en as Record<string, unknown>, key))
      .map(([key, file]) => `${key} (${file})`);
    expect(missing).toEqual([]);
  });

  it("zh and en catalogs are symmetric, non-empty, and keep {{var}} placeholders aligned", () => {
    const zhLeaves = flattenLeaves(zh);
    const enLeaves = flattenLeaves(en);
    expect(zhLeaves.size).toBeGreaterThan(2000);

    const missingInEn = [...zhLeaves.keys()].filter((k) => !enLeaves.has(k));
    const missingInZh = [...enLeaves.keys()].filter((k) => !zhLeaves.has(k));
    expect(missingInEn, "keys present in zh.ts but missing in en.ts").toEqual([]);
    expect(missingInZh, "keys present in en.ts but missing in zh.ts").toEqual([]);

    const empty: string[] = [];
    const mismatchedPlaceholders: string[] = [];
    for (const [key, zhValue] of zhLeaves) {
      const enValue = enLeaves.get(key)!;
      if (zhValue.trim().length === 0) empty.push(`zh:${key}`);
      if (enValue.trim().length === 0) empty.push(`en:${key}`);
      const zhVars = placeholders(zhValue);
      const enVars = placeholders(enValue);
      if (!placeholdersCompatible(key, zhVars, enVars)) {
        mismatchedPlaceholders.push(`${key}: zh=[${zhVars.join(",")}] en=[${enVars.join(",")}]`);
      }
    }
    expect(empty, "empty translation values").toEqual([]);
    expect(mismatchedPlaceholders, "mismatched {{var}} placeholders between zh.ts and en.ts").toEqual([]);
  });

  it("native-startup.json zh and en catalogs are symmetric, non-empty, and aligned", () => {
    const raw = JSON.parse(readFileSync(path.resolve("src/i18n/native-startup.json"), "utf8")) as {
      zh: Record<string, string>;
      en: Record<string, string>;
    };
    const zhKeys = Object.keys(raw.zh).sort();
    const enKeys = Object.keys(raw.en).sort();
    expect(zhKeys.length).toBeGreaterThan(0);
    expect(enKeys).toEqual(zhKeys);
    for (const key of zhKeys) {
      expect(raw.zh[key].trim().length, `empty native-startup zh.${key}`).toBeGreaterThan(0);
      expect(raw.en[key].trim().length, `empty native-startup en.${key}`).toBeGreaterThan(0);
      expect(placeholders(raw.en[key]), `native-startup placeholder mismatch on ${key}`).toEqual(
        placeholders(raw.zh[key]),
      );
    }
  });

  it("production TSX avoids hardcoded Chinese copy in JSX text and user-facing attributes", () => {
    const root = path.resolve("src");
    const violations: string[] = [];
    for (const entry of readdirSync(root, { recursive: true, encoding: "utf8" })) {
      if (!entry.endsWith(".tsx") || TEST.test(entry)) continue;
      const fullPath = path.join(root, entry);
      const source = readFileSync(fullPath, "utf8");
      if (!CJK.test(source)) continue;
      const sf = ts.createSourceFile(fullPath, source, ts.ScriptTarget.Latest, true, ts.ScriptKind.TSX);
      const rel = entry.replace(/\\/g, "/");
      const lineOf = (pos: number) => sf.getLineAndCharacterOfPosition(pos).line + 1;

      const visit = (node: ts.Node) => {
        if (ts.isJsxText(node)) {
          const text = node.getText(sf).trim();
          if (text && CJK.test(text)) {
            violations.push(`${rel}:${lineOf(node.getStart(sf))} JsxText ${JSON.stringify(text.slice(0, 40))}`);
          }
        } else if (ts.isJsxAttribute(node) && node.initializer) {
          const attrName = node.name.getText(sf);
          if (USER_FACING_ATTRS.has(attrName)) {
            const literals: ts.StringLiteralLike[] = [];
            collectStringLiterals(node.initializer, literals);
            for (const lit of literals) {
              if (CJK.test(lit.text)) {
                const pos = lit.pos >= 0 ? lit.getStart(sf) : node.getStart(sf);
                violations.push(
                  `${rel}:${lineOf(pos)} ${attrName}=${JSON.stringify(lit.text.slice(0, 40))}`,
                );
              }
            }
          }
        }
        ts.forEachChild(node, visit);
      };
      visit(sf);
    }
    expect(
      violations,
      "硬编码中文 UI 文案必须迁入 src/i18n/zh.ts 与 src/i18n/en.ts 并通过 t(...) 读取",
    ).toEqual([]);
  });
});
