import assert from "node:assert/strict";
import { createHash } from "node:crypto";
import { existsSync, readdirSync, readFileSync, statSync } from "node:fs";
import path from "node:path";
import test from "node:test";
import { fileURLToPath } from "node:url";

const root = path.resolve(path.dirname(fileURLToPath(import.meta.url)), "..");

const AGENTS_REL = "AGENTS.md";
const MASTER_SPEC_REL = "docs/ui-ux-spec.zh-CN.md";
const SPECS_REL_DIR = "docs/specs";
const ARCHIVE_REL_DIR = "docs/archive/ui-ux-spec-2026-12";

const AGENTS_MAX_BYTES = 5_120; // 5 KB
const MASTER_SPEC_MAX_BYTES = 15_360; // 15 KB
const DOMAIN_SPEC_MAX_BYTES = 8_192; // 8 KB
const DOMAIN_SPEC_MIN_H2 = 2;
const DOMAIN_SPEC_MAX_LINE_BYTES = 600;

const EXPECTED_SPEC_FILES = [
  "app-shell-and-themes.md",
  "assistant-and-desktop.md",
  "chat-and-streaming.md",
  "collaboration-and-tasks.md",
  "engines-and-quotas.md",
  "plugins-and-windows.md",
  "updates-and-lifecycle.md",
  "workspace-git-and-tools.md",
] as const;

const GUARD_SEARCH_ROOTS = ["src", "src-tauri", "tests", "scripts", "packages"] as const;
const WALK_SKIP_DIRS = new Set(["node_modules", "target", "dist", ".git", ".vite"]);

const STALE_REF_RULES: ReadonlyArray<{ label: string; regex: RegExp }> = [
  { label: "§7", regex: /§\s*7(?![0-9])/g },
  { label: "刷新入口清单", regex: /刷新入口清单/g },
  { label: "§8", regex: /§\s*8(?![0-9])/g },
  { label: "#8-待收敛", regex: /#8-待收敛/g },
];

const FORBIDDEN_SPEC_PATTERNS: ReadonlyArray<{ label: string; regex: RegExp }> = [
  { label: "外仓源码路径 vesperix-workbench/src", regex: /vesperix-workbench[\\/]src/gi },
  { label: "插件/工作台/SDK 迭代版本号标签", regex: /(?:插件|工作台|SDK)\s*`?v?\d+\.\d+\.\d+`?/gi },
];

const FILE_LIKE_TOKEN_RE =
  /^(?:\.\/)?([A-Za-z0-9_@.-]+(?:\/[A-Za-z0-9_@.-]+)*\.(?:test\.tsx|test\.ts|test\.mjs|spec\.tsx|spec\.ts|spec\.mjs|tsx|ts|jsx|js|mjs|cjs|rs|css|scss|html|htm))(?:::\S+|:\d+(?:-\d+)?|#\S+)?$/i;

const UNBACKTICKED_FILE_PATH_RE =
  /(?<![A-Za-z0-9_@./-])(?:\.\/)?([A-Za-z0-9_@.-]+(?:\/[A-Za-z0-9_@.-]+)*\.(?:test\.tsx|test\.ts|test\.mjs|spec\.tsx|spec\.ts|spec\.mjs|tsx|ts|jsx|js|mjs|cjs|rs|css|scss|html|htm))(?:::\S+|:\d+(?:-\d+)?|#\S+)?(?![A-Za-z0-9_@.-])/gi;

const ALLOWED_GUARD_FILE_RE =
  /(?:\.test\.(?:ts|tsx|mjs)$|\.rs$|^scripts\/test-[^/]+\.mjs$|^tests\/browser\/[^/]+\.mjs$)/;

const OBVIOUSLY_DISALLOWED_GUARD_EXT_RE =
  /\.(?:css|scss|html|htm|cjs|jsx|js|spec\.tsx|spec\.ts|spec\.mjs)$|(?<!\.test)\.(?:ts|tsx)$/i;

const RUST_TEST_ATTR_RE = /^(?!\s*\/\/).*#\[\s*(?:tokio::)?test(?:\s*\([^)]*\))?\s*\]/m;
const JS_TEST_CALL_RE = /^(?!\s*\/\/).*\b(?:it|test)(?:\.(?:each|skip|only|todo|concurrent))?\s*\(/m;

const SKIPPED_LINK_SCHEME_RE = /^(?:https?:\/\/|ccgui:\/\/|mailto:|tel:|data:|javascript:)/i;

interface NonFencedLine {
  lineNumber: number;
  text: string;
}

interface MarkdownLink {
  lineNumber: number;
  rawTarget: string;
}

interface GuardCandidate {
  lineNumber: number;
  rawSpan: string;
  fileRef: string;
}

interface GuardExtraction {
  candidates: GuardCandidate[];
  unbacktickedPaths: Array<{ lineNumber: number; rawPath: string }>;
  missingGuardBullets: Array<{ lineNumber: number; preview: string }>;
  emptyOrInvalidClauses: Array<{ lineNumber: number; preview: string }>;
}

interface ArchiveManifest {
  version?: unknown;
  frozenAt?: unknown;
  files?: Record<string, { sha256?: unknown; bytes?: unknown }>;
}

const toPosix = (p: string) => p.replace(/\\/g, "/");
const toRel = (absPath: string) => toPosix(path.relative(root, absPath));
const readBuf = (rel: string) => readFileSync(path.join(root, rel));
const readUtf8 = (rel: string) => readFileSync(path.join(root, rel), "utf8");

function safeDecodeUri(value: string): string {
  try {
    return decodeURIComponent(value);
  } catch {
    return value;
  }
}

function listMarkdownFiles(dirAbs: string, baseAbs = dirAbs): string[] {
  if (!existsSync(dirAbs)) return [];
  const out: string[] = [];
  for (const entry of readdirSync(dirAbs, { withFileTypes: true })) {
    const full = path.join(dirAbs, entry.name);
    if (entry.isDirectory()) {
      out.push(...listMarkdownFiles(full, baseAbs));
    } else if (entry.isFile() && entry.name.endsWith(".md")) {
      out.push(toPosix(path.relative(baseAbs, full)));
    }
  }
  return out.sort();
}

function iterNonFencedLines(lines: string[]): NonFencedLine[] {
  const out: NonFencedLine[] = [];
  let fenceChar: "`" | "~" | null = null;
  let fenceLen = 0;

  for (let i = 0; i < lines.length; i += 1) {
    const line = lines[i];
    if (fenceChar === null) {
      const open = /^[ \t>]*(`{3,}|~{3,})(.*)$/.exec(line);
      if (open) {
        const ch = open[1][0] as "`" | "~";
        if (ch === "~" || !open[2].includes("`")) {
          fenceChar = ch;
          fenceLen = open[1].length;
          continue;
        }
      }
      out.push({ lineNumber: i + 1, text: line });
    } else {
      const close = /^[ \t>]*(`{3,}|~{3,})[ \t]*$/.exec(line);
      if (close && close[1][0] === fenceChar && close[1].length >= fenceLen) {
        fenceChar = null;
        fenceLen = 0;
      }
    }
  }

  return out;
}

function findTrailingWhitespace(rel: string, lines: string[]): string[] {
  const violations: string[] = [];
  for (let i = 0; i < lines.length; i += 1) {
    const match = /[ \t]+$/.exec(lines[i]);
    if (match) {
      violations.push(`${rel}:${i + 1} 行尾存在 ${match[0].length} 个多余空白字符`);
    }
  }
  return violations;
}

function findPatternViolations(
  rel: string,
  lines: string[],
  rules: ReadonlyArray<{ label: string; regex: RegExp }>,
): string[] {
  const violations: string[] = [];
  for (let i = 0; i < lines.length; i += 1) {
    const line = lines[i];
    for (const rule of rules) {
      rule.regex.lastIndex = 0;
      for (const match of line.matchAll(rule.regex)) {
        violations.push(`${rel}:${i + 1} 命中禁用项 [${rule.label}]: ${JSON.stringify(match[0])}`);
      }
    }
  }
  return violations;
}

/**
 * Replaces every balanced inline code span (`...`, ``...``, etc.) with spaces
 * of identical length so links inside backticks are ignored while links whose
 * label contains inline code (e.g. `[`foo`](bar.md)`) remain intact.
 */
function maskInlineCode(line: string): string {
  let out = "";
  let i = 0;
  while (i < line.length) {
    if (line[i] === "\\" && i + 1 < line.length) {
      out += line[i] + line[i + 1];
      i += 2;
      continue;
    }
    if (line[i] === "`") {
      let tickEnd = i;
      while (tickEnd < line.length && line[tickEnd] === "`") tickEnd += 1;
      const tickLen = tickEnd - i;

      let j = tickEnd;
      let closeStart = -1;
      while (j < line.length) {
        if (line[j] === "`") {
          let runEnd = j;
          while (runEnd < line.length && line[runEnd] === "`") runEnd += 1;
          if (runEnd - j === tickLen) {
            closeStart = j;
            break;
          }
          j = runEnd;
        } else {
          j += 1;
        }
      }

      if (closeStart !== -1) {
        const spanEnd = closeStart + tickLen;
        out += " ".repeat(spanEnd - i);
        i = spanEnd;
        continue;
      }

      out += line.slice(i, tickEnd);
      i = tickEnd;
      continue;
    }
    out += line[i];
    i += 1;
  }
  return out;
}

function extractInlineCodeSpans(text: string): string[] {
  const spans: string[] = [];
  let i = 0;
  while (i < text.length) {
    if (text[i] === "\\" && i + 1 < text.length) {
      i += 2;
      continue;
    }
    if (text[i] === "`") {
      let tickEnd = i;
      while (tickEnd < text.length && text[tickEnd] === "`") tickEnd += 1;
      const tickLen = tickEnd - i;

      let j = tickEnd;
      let closeStart = -1;
      while (j < text.length) {
        if (text[j] === "`") {
          let runEnd = j;
          while (runEnd < text.length && text[runEnd] === "`") runEnd += 1;
          if (runEnd - j === tickLen) {
            closeStart = j;
            break;
          }
          j = runEnd;
        } else {
          j += 1;
        }
      }

      if (closeStart !== -1) {
        let content = text.slice(tickEnd, closeStart);
        if (content.length >= 2 && content.startsWith(" ") && content.endsWith(" ") && /[^ ]/.test(content)) {
          content = content.slice(1, -1);
        }
        spans.push(content);
        i = closeStart + tickLen;
        continue;
      }
      i = tickEnd;
      continue;
    }
    i += 1;
  }
  return spans;
}

function parseLinkDestination(line: string, openParenIdx: number): { target: string; closeParenIdx: number } | null {
  let p = openParenIdx + 1;
  while (p < line.length && (line[p] === " " || line[p] === "\t")) p += 1;
  if (p >= line.length) return null;

  let target = "";
  if (line[p] === "<") {
    p += 1;
    const start = p;
    while (p < line.length && line[p] !== ">") {
      if (line[p] === "\\" && p + 1 < line.length) p += 2;
      else p += 1;
    }
    if (p >= line.length || line[p] !== ">") return null;
    target = line.slice(start, p);
    p += 1;
  } else {
    const start = p;
    let parenDepth = 0;
    while (p < line.length) {
      const ch = line[p];
      if (ch === "\\" && p + 1 < line.length) {
        p += 2;
        continue;
      }
      if (ch === "(") {
        parenDepth += 1;
      } else if (ch === ")") {
        if (parenDepth === 0) break;
        parenDepth -= 1;
      } else if ((ch === " " || ch === "\t") && parenDepth === 0) {
        break;
      }
      p += 1;
    }
    target = line.slice(start, p);
  }

  while (p < line.length && (line[p] === " " || line[p] === "\t")) p += 1;

  // Optional title: "..." or '...' or (...)
  if (p < line.length && (line[p] === '"' || line[p] === "'")) {
    const quote = line[p];
    p += 1;
    while (p < line.length && line[p] !== quote) {
      if (line[p] === "\\" && p + 1 < line.length) p += 2;
      else p += 1;
    }
    if (p >= line.length) return null;
    p += 1;
    while (p < line.length && (line[p] === " " || line[p] === "\t")) p += 1;
  } else if (p < line.length && line[p] === "(") {
    let depth = 1;
    p += 1;
    while (p < line.length && depth > 0) {
      if (line[p] === "\\" && p + 1 < line.length) {
        p += 2;
        continue;
      }
      if (line[p] === "(") depth += 1;
      else if (line[p] === ")") depth -= 1;
      p += 1;
    }
    if (depth !== 0) return null;
    while (p < line.length && (line[p] === " " || line[p] === "\t")) p += 1;
  }

  if (p >= line.length || line[p] !== ")") return null;
  return { target: target.replace(/\\([!"#$%&'()*+,\-./:;<=>?@[\\\]^_`{|}~])/g, "$1").trim(), closeParenIdx: p };
}

function extractMarkdownLinks(content: string): MarkdownLink[] {
  const links: MarkdownLink[] = [];
  for (const { lineNumber, text } of iterNonFencedLines(content.split(/\r?\n/))) {
    const masked = maskInlineCode(text);
    let i = 0;
    while (i < masked.length) {
      if (masked[i] === "\\" && i + 1 < masked.length) {
        i += 2;
        continue;
      }
      if (masked[i] === "[") {
        let depth = 1;
        let j = i + 1;
        while (j < masked.length && depth > 0) {
          if (masked[j] === "\\" && j + 1 < masked.length) {
            j += 2;
            continue;
          }
          if (masked[j] === "[") depth += 1;
          else if (masked[j] === "]") depth -= 1;
          j += 1;
        }
        const closeBracket = depth === 0 ? j - 1 : -1;
        if (closeBracket !== -1 && masked[closeBracket + 1] === "(") {
          const parsed = parseLinkDestination(masked, closeBracket + 1);
          if (parsed) {
            if (parsed.target.length > 0) {
              links.push({ lineNumber, rawTarget: parsed.target });
            }
            i = parsed.closeParenIdx + 1;
            continue;
          }
        }
      }
      i += 1;
    }
  }
  return links;
}

function stripNonCodeHeadingSyntax(segment: string): string {
  let out = segment;
  out = out.replace(/!\[([^\]]*)\]\([^)]*\)/g, "$1");
  out = out.replace(/\[([^\]]+)\]\([^)]*\)/g, "$1");
  out = out.replace(/<\/?[A-Za-z][^>]*>/g, "");
  out = out
    .replace(/&amp;/g, "&")
    .replace(/&lt;/g, "<")
    .replace(/&gt;/g, ">")
    .replace(/&quot;/g, '"')
    .replace(/&#39;/g, "'");
  out = out.replace(/\\([!"#$%&'()*+,\-./:;<=>?@[\\\]^_`{|}~])/g, "$1");
  out = out.replace(/\*\*([^*]+?)\*\*/g, "$1");
  out = out.replace(/\*([^*]+?)\*/g, "$1");
  out = out.replace(/~~([^~]+?)~~/g, "$1");
  out = out.replace(/(?<![\p{L}\p{N}])__([^_]+?)__(?![\p{L}\p{N}])/gu, "$1");
  out = out.replace(/(?<![\p{L}\p{N}])_([^_]+?)_(?![\p{L}\p{N}])/gu, "$1");
  return out;
}

function headingInlineToPlainText(raw: string): string {
  let result = "";
  let i = 0;
  let plainStart = 0;

  while (i < raw.length) {
    if (raw[i] === "\\" && i + 1 < raw.length) {
      i += 2;
      continue;
    }
    if (raw[i] === "`") {
      let tickEnd = i;
      while (tickEnd < raw.length && raw[tickEnd] === "`") tickEnd += 1;
      const tickLen = tickEnd - i;

      let j = tickEnd;
      let closeStart = -1;
      while (j < raw.length) {
        if (raw[j] === "`") {
          let runEnd = j;
          while (runEnd < raw.length && raw[runEnd] === "`") runEnd += 1;
          if (runEnd - j === tickLen) {
            closeStart = j;
            break;
          }
          j = runEnd;
        } else {
          j += 1;
        }
      }

      if (closeStart !== -1) {
        result += stripNonCodeHeadingSyntax(raw.slice(plainStart, i));
        let code = raw.slice(tickEnd, closeStart);
        if (code.length >= 2 && code.startsWith(" ") && code.endsWith(" ") && /[^ ]/.test(code)) {
          code = code.slice(1, -1);
        }
        result += code;
        i = closeStart + tickLen;
        plainStart = i;
        continue;
      }
      i = tickEnd;
      continue;
    }
    i += 1;
  }

  result += stripNonCodeHeadingSyntax(raw.slice(plainStart));
  return result;
}

/**
 * Exact GitHub (github-slugger) heading anchor algorithm:
 * strips punctuation/symbols while keeping Unicode letters, marks, numbers,
 * connector punctuation (`_`), hyphens (`-`) and spaces, then turns EVERY
 * space into `-` WITHOUT collapsing consecutive hyphens (e.g. `1.4 展开 / 收起动效`
 * -> `14-展开--收起动效`).
 */
function gfmBaseSlug(headingRaw: string): string {
  const withoutClosingHashes = headingRaw.replace(/[ \t]+#+[ \t]*$/, "");
  const plain = headingInlineToPlainText(withoutClosingHashes);
  return plain
    .trim()
    .toLowerCase()
    .replace(/[^\p{L}\p{M}\p{N}\p{Pc}\- ]/gu, "")
    .replace(/ /g, "-");
}

function extractGfmSlugs(content: string): Set<string> {
  const slugs = new Set<string>();
  const occurrences = new Map<string, number>();

  for (const { text } of iterNonFencedLines(content.split(/\r?\n/))) {
    const match = /^[ ]{0,3}#{1,6}[ \t]+(.+)$/.exec(text);
    if (!match) continue;
    const base = gfmBaseSlug(match[1]);
    let candidate = base;
    if (occurrences.has(base)) {
      let count = occurrences.get(base)!;
      do {
        count += 1;
        candidate = `${base}-${count}`;
      } while (occurrences.has(candidate));
      occurrences.set(base, count);
    }
    occurrences.set(candidate, 0);
    slugs.add(candidate);
  }

  return slugs;
}

function sliceUntilClosingParen(text: string, start: number, openCh: "(" | "（"): string {
  const closeCh = openCh === "(" ? ")" : "）";
  const masked = maskInlineCode(text.slice(start));
  let depth = 1;
  for (let i = 0; i < masked.length; i += 1) {
    if (masked[i] === openCh) depth += 1;
    else if (masked[i] === closeCh) {
      depth -= 1;
      if (depth === 0) return text.slice(start, start + i);
    }
  }
  return text.slice(start);
}

function sliceUntilTableBar(text: string, start: number): string {
  const masked = maskInlineCode(text.slice(start));
  for (let i = 0; i < masked.length; i += 1) {
    if (masked[i] === "\\" && i + 1 < masked.length) {
      i += 1;
      continue;
    }
    if (masked[i] === "|") return text.slice(start, start + i);
  }
  return text.slice(start);
}

function extractGuardInfo(content: string): GuardExtraction {
  const candidates: GuardCandidate[] = [];
  const unbacktickedPaths: Array<{ lineNumber: number; rawPath: string }> = [];
  const missingGuardBullets: Array<{ lineNumber: number; preview: string }> = [];
  const emptyOrInvalidClauses: Array<{ lineNumber: number; preview: string }> = [];
  const nonFenced = iterNonFencedLines(content.split(/\r?\n/));

  for (let idx = 0; idx < nonFenced.length; idx += 1) {
    const { lineNumber, text } = nonFenced[idx];

    // Top-level invariant bullet (`- **...`) must declare `守卫：` (either on the
    // same line or in an immediately following indented continuation line).
    if (/^- \*\*/.test(text)) {
      let hasGuardDecl = /守卫(?:\*\*)?[：:](?:\*\*)?/.test(text);
      if (!hasGuardDecl) {
        let look = idx + 1;
        while (look < nonFenced.length) {
          const next = nonFenced[look];
          if (next.text.trim().length === 0) break;
          if (!/^[ \t]+/.test(next.text)) break;
          if (/守卫(?:\*\*)?[：:](?:\*\*)?/.test(next.text)) {
            hasGuardDecl = true;
            break;
          }
          look += 1;
        }
      }
      if (!hasGuardDecl) {
        const preview = text.slice(0, 48).replace(/\s+/g, " ");
        missingGuardBullets.push({ lineNumber, preview });
      }
    }

    const guardRe = /守卫(?:\*\*)?[：:](?:\*\*)?/g;
    const matches = [...text.matchAll(guardRe)];
    if (matches.length === 0) continue;

    const isTableRow = text.trimStart().startsWith("|");
    const indentLen = text.length - text.trimStart().length;

    for (let mIdx = 0; mIdx < matches.length; mIdx += 1) {
      const m = matches[mIdx];
      const matchStart = m.index ?? 0;
      const afterColon = matchStart + m[0].length;
      const nextMatchStart = mIdx + 1 < matches.length ? (matches[mIdx + 1].index ?? text.length) : text.length;

      const prefixBeforeGuard = text.slice(0, matchStart).replace(/\*\*\s*$/, "").trimEnd();
      const opener = prefixBeforeGuard.endsWith("（")
        ? "（"
        : prefixBeforeGuard.endsWith("(")
          ? "("
          : null;

      let segment: string;
      if (opener) {
        segment = sliceUntilClosingParen(text.slice(0, nextMatchStart), afterColon, opener);
      } else if (isTableRow) {
        segment = sliceUntilTableBar(text.slice(0, nextMatchStart), afterColon);
      } else {
        segment = text.slice(afterColon, nextMatchStart);
      }

      const segmentItems: Array<{ lineNumber: number; text: string }> = [{ lineNumber, text: segment }];

      // Support multi-line guard sub-lists (e.g. `- **守卫**：\n  - \`foo.test.ts\``).
      if (segment.trim().length === 0 && !opener && !isTableRow && mIdx === matches.length - 1) {
        let look = idx + 1;
        while (look < nonFenced.length) {
          const next = nonFenced[look];
          if (next.text.trim().length === 0) break;
          const nextIndent = next.text.length - next.text.trimStart().length;
          if (nextIndent <= indentLen) break;
          segmentItems.push(next);
          look += 1;
        }
      }

      const clauseCandidatesBefore = candidates.length;
      const clauseUnbacktickedBefore = unbacktickedPaths.length;

      for (const item of segmentItems) {
        // Flag file paths left outside backticks in a `守卫：` clause.
        const outsideBackticks = maskInlineCode(item.text);
        UNBACKTICKED_FILE_PATH_RE.lastIndex = 0;
        for (const bareMatch of outsideBackticks.matchAll(UNBACKTICKED_FILE_PATH_RE)) {
          unbacktickedPaths.push({ lineNumber: item.lineNumber, rawPath: bareMatch[1] });
        }

        for (const rawSpan of extractInlineCodeSpans(item.text)) {
          const trimmed = rawSpan.trim();
          if (!trimmed || trimmed === "无" || trimmed === "人工验收" || SKIPPED_LINK_SCHEME_RE.test(trimmed)) {
            continue;
          }
          for (const rawToken of trimmed.split(/\s+/)) {
            const token = rawToken.replace(/^["'(]+|["'),;]+$/g, "");
            if (!token || token.startsWith("-")) continue;
            const pathMatch = FILE_LIKE_TOKEN_RE.exec(token);
            if (!pathMatch) continue;
            candidates.push({
              lineNumber: item.lineNumber,
              rawSpan: trimmed,
              fileRef: pathMatch[1],
            });
          }
        }
      }

      const clauseText = segmentItems.map((item) => item.text.trim()).join(" ").trim();
      const isExplicitNone = /^`?(?:无|人工验收)`?(?:\s*[（(。；，]|$)/.test(clauseText);
      const foundAnyCandidate = candidates.length > clauseCandidatesBefore;
      const foundUnbackticked = unbacktickedPaths.length > clauseUnbacktickedBefore;
      if (!isExplicitNone && !foundAnyCandidate && !foundUnbackticked) {
        emptyOrInvalidClauses.push({
          lineNumber,
          preview: clauseText.slice(0, 48),
        });
      }
    }
  }

  return { candidates, unbacktickedPaths, missingGuardBullets, emptyOrInvalidClauses };
}

function buildGuardFileIndex(): { allPaths: Set<string>; byBasename: Map<string, string[]> } {
  const allPaths = new Set<string>();
  const byBasename = new Map<string, string[]>();

  const walk = (dirAbs: string) => {
    for (const entry of readdirSync(dirAbs, { withFileTypes: true })) {
      if (entry.isDirectory()) {
        if (WALK_SKIP_DIRS.has(entry.name)) continue;
        walk(path.join(dirAbs, entry.name));
      } else if (entry.isFile()) {
        const rel = toRel(path.join(dirAbs, entry.name));
        allPaths.add(rel);
        const base = path.posix.basename(rel);
        const list = byBasename.get(base);
        if (list) list.push(rel);
        else byBasename.set(base, [rel]);
      }
    }
  };

  for (const top of GUARD_SEARCH_ROOTS) {
    const dirAbs = path.join(root, top);
    if (existsSync(dirAbs)) walk(dirAbs);
  }

  return { allPaths, byBasename };
}

function resolveGuardPointer(
  fileRef: string,
  index: { allPaths: Set<string>; byBasename: Map<string, string[]> },
): string[] {
  if (GUARD_SEARCH_ROOTS.some((prefix) => fileRef.startsWith(`${prefix}/`))) {
    return index.allPaths.has(fileRef) ? [fileRef] : [];
  }
  if (fileRef.includes("/")) {
    const suffix = `/${fileRef}`;
    const matches: string[] = [];
    for (const candidate of index.allPaths) {
      if (candidate.endsWith(suffix)) matches.push(candidate);
    }
    return matches.sort();
  }
  return [...(index.byBasename.get(fileRef) ?? [])].sort();
}

function verifyGuardFileHasRealTests(resolvedRel: string, cache: Map<string, string | null>): string | null {
  if (cache.has(resolvedRel)) return cache.get(resolvedRel) ?? null;

  let failure: string | null = null;
  if (resolvedRel.endsWith(".rs")) {
    const source = readUtf8(resolvedRel);
    if (!RUST_TEST_ATTR_RE.test(source)) {
      failure = `\`${resolvedRel}\` 不含真实 Rust 测试（缺少 #[test] 或 #[tokio::test]），不得冒充守卫测试`;
    }
  } else if (/\.test\.(?:ts|tsx|mjs)$/.test(resolvedRel)) {
    const source = readUtf8(resolvedRel);
    if (!JS_TEST_CALL_RE.test(source)) {
      failure = `\`${resolvedRel}\` 不含真实测试声明（缺少 it(...) 或 test(...)），不得冒充守卫测试`;
    }
  }

  cache.set(resolvedRel, failure);
  return failure;
}

test("AGENTS.md and docs/ui-ux-spec.zh-CN.md satisfy size, hygiene, and layer-index contracts", () => {
  const violations: string[] = [];

  if (!existsSync(path.join(root, AGENTS_REL))) {
    violations.push(`缺少根目录指令文件 ${AGENTS_REL}`);
  } else {
    const agentsBytes = readBuf(AGENTS_REL).byteLength;
    const agentsText = readUtf8(AGENTS_REL);
    if (agentsBytes > AGENTS_MAX_BYTES) {
      violations.push(`${AGENTS_REL} 体积超限: ${agentsBytes} B > ${AGENTS_MAX_BYTES} B (5 KB)`);
    }
    if (!agentsText.includes(MASTER_SPEC_REL)) {
      violations.push(`${AGENTS_REL} 必须引用总纲 ${MASTER_SPEC_REL}`);
    }
    if (!agentsText.includes("docs/specs/")) {
      violations.push(`${AGENTS_REL} 必须引用活跃域契约目录 docs/specs/`);
    }
    if (!agentsText.includes("docs/archive/")) {
      violations.push(`${AGENTS_REL} 必须引用历史归档目录 docs/archive/`);
    } else {
      const paragraphs = agentsText.split(/\r?\n\r?\n/);
      const hasArchiveFreezeNote = paragraphs.some((p) => p.includes("docs/archive/") && p.includes("冻结"));
      if (!hasArchiveFreezeNote) {
        violations.push(`${AGENTS_REL} 中 docs/archive/ 所在段落必须包含「冻结」只读说明`);
      }
    }
  }

  if (!existsSync(path.join(root, MASTER_SPEC_REL))) {
    violations.push(`缺少总纲文档 ${MASTER_SPEC_REL}`);
  } else {
    const masterBytes = readBuf(MASTER_SPEC_REL).byteLength;
    const masterLines = readUtf8(MASTER_SPEC_REL).split(/\r?\n/);
    if (masterBytes > MASTER_SPEC_MAX_BYTES) {
      violations.push(`${MASTER_SPEC_REL} 体积超限: ${masterBytes} B > ${MASTER_SPEC_MAX_BYTES} B (15 KB)`);
    }
    violations.push(...findTrailingWhitespace(MASTER_SPEC_REL, masterLines));
    violations.push(...findPatternViolations(MASTER_SPEC_REL, masterLines, STALE_REF_RULES));
  }

  assert.deepEqual(violations, [], `根指令与总纲门禁失败:\n- ${violations.join("\n- ")}`);
});

test("docs/specs contains exactly the 8 active domain specs within size, heading, line-length, and hygiene budgets", () => {
  const specsDirAbs = path.join(root, SPECS_REL_DIR);
  assert.ok(existsSync(specsDirAbs), `缺少活跃域契约目录 ${SPECS_REL_DIR}`);

  const actualFiles = listMarkdownFiles(specsDirAbs);
  const expectedSet = new Set<string>(EXPECTED_SPEC_FILES);
  const actualSet = new Set<string>(actualFiles);
  const missing = EXPECTED_SPEC_FILES.filter((f) => !actualSet.has(f));
  const extra = actualFiles.filter((f) => !expectedSet.has(f));

  const violations: string[] = [];
  if (missing.length > 0) {
    violations.push(`${SPECS_REL_DIR}/ 缺少必需的域契约文件: ${missing.join(", ")}`);
  }
  if (extra.length > 0) {
    violations.push(`${SPECS_REL_DIR}/ 存在未登记的多余 .md 文件: ${extra.join(", ")}`);
  }

  for (const name of EXPECTED_SPEC_FILES) {
    const rel = `${SPECS_REL_DIR}/${name}`;
    const abs = path.join(root, rel);
    if (!existsSync(abs)) continue;

    const bytes = readBuf(rel).byteLength;
    if (bytes > DOMAIN_SPEC_MAX_BYTES) {
      violations.push(`${rel} 体积超限: ${bytes} B > ${DOMAIN_SPEC_MAX_BYTES} B (8 KB)`);
    }

    const content = readUtf8(rel);
    const lines = content.split(/\r?\n/);

    const h2Count = iterNonFencedLines(lines).filter(({ text }) => /^##[ \t]+\S/.test(text)).length;
    if (h2Count < DOMAIN_SPEC_MIN_H2) {
      violations.push(`${rel} 二级标题 (## ) 数量不足: ${h2Count} < ${DOMAIN_SPEC_MIN_H2}（请按子域分层）`);
    }

    for (let i = 0; i < lines.length; i += 1) {
      const lineBytes = Buffer.byteLength(lines[i], "utf8");
      if (lineBytes > DOMAIN_SPEC_MAX_LINE_BYTES) {
        const preview = lines[i].slice(0, 48).replace(/\s+/g, " ");
        violations.push(`${rel}:${i + 1} 单行超长: ${lineBytes} B > ${DOMAIN_SPEC_MAX_LINE_BYTES} B（"${preview}..."）`);
      }
    }

    violations.push(...findTrailingWhitespace(rel, lines));
    violations.push(...findPatternViolations(rel, lines, FORBIDDEN_SPEC_PATTERNS));
    violations.push(...findPatternViolations(rel, lines, STALE_REF_RULES));
  }

  assert.deepEqual(violations, [], `活跃域契约门禁失败:\n- ${violations.join("\n- ")}`);
});

test("docs/ui-ux-spec.zh-CN.md and all 8 docs/specs/*.md maintain bidirectional links", () => {
  const violations: string[] = [];
  const masterAbs = path.join(root, MASTER_SPEC_REL);
  assert.ok(existsSync(masterAbs), `缺少总纲文档 ${MASTER_SPEC_REL}`);

  const masterDir = path.dirname(masterAbs);
  const masterLinkedTargets = new Set<string>();
  for (const { rawTarget } of extractMarkdownLinks(readUtf8(MASTER_SPEC_REL))) {
    if (SKIPPED_LINK_SCHEME_RE.test(rawTarget)) continue;
    const rawPath = rawTarget.split("#", 1)[0].split("?", 1)[0];
    if (!rawPath) continue;
    const decoded = safeDecodeUri(rawPath);
    const resolved = decoded.startsWith("/") ? path.join(root, decoded) : path.resolve(masterDir, decoded);
    masterLinkedTargets.add(toRel(resolved));
  }

  for (const name of EXPECTED_SPEC_FILES) {
    const specRel = `${SPECS_REL_DIR}/${name}`;
    if (!masterLinkedTargets.has(specRel)) {
      violations.push(`${MASTER_SPEC_REL} 缺少指向 specs/${name} 的索引链接`);
    }

    const specAbs = path.join(root, specRel);
    if (!existsSync(specAbs)) {
      violations.push(`${specRel} 不存在，无法校验回链至 ${MASTER_SPEC_REL}`);
      continue;
    }

    const specDir = path.dirname(specAbs);
    let linksBackToMaster = false;
    for (const { rawTarget } of extractMarkdownLinks(readUtf8(specRel))) {
      if (SKIPPED_LINK_SCHEME_RE.test(rawTarget)) continue;
      const rawPath = rawTarget.split("#", 1)[0].split("?", 1)[0];
      if (!rawPath) continue;
      const decoded = safeDecodeUri(rawPath);
      const resolved = decoded.startsWith("/") ? path.join(root, decoded) : path.resolve(specDir, decoded);
      if (toRel(resolved) === MASTER_SPEC_REL) {
        linksBackToMaster = true;
        break;
      }
    }

    if (!linksBackToMaster) {
      violations.push(`${specRel} 缺少回链至 ../ui-ux-spec.zh-CN.md 的双向链接`);
    }
  }

  assert.deepEqual(violations, [], `总纲与 8 份域契约双向链接门禁失败:\n- ${violations.join("\n- ")}`);
});

test("all guard test pointers after 守卫： in docs/specs/*.md are unique, valid automated tests", () => {
  const violations: string[] = [];
  const fileIndex = buildGuardFileIndex();
  const realTestCache = new Map<string, string | null>();

  for (const name of EXPECTED_SPEC_FILES) {
    const rel = `${SPECS_REL_DIR}/${name}`;
    const abs = path.join(root, rel);
    if (!existsSync(abs)) {
      violations.push(`${rel} 不存在，无法校验守卫测试指针`);
      continue;
    }

    const { candidates, unbacktickedPaths, missingGuardBullets, emptyOrInvalidClauses } = extractGuardInfo(
      readUtf8(rel),
    );

    for (const { lineNumber, preview } of missingGuardBullets) {
      violations.push(
        `${rel}:${lineNumber} 一级不变量条目缺少「守卫：」声明（请补合法测试指针或诚实标为「守卫：无」）："${preview}..."`,
      );
    }

    for (const { lineNumber, preview } of emptyOrInvalidClauses) {
      violations.push(
        `${rel}:${lineNumber} 「守卫：」后未提供合法自动化测试文件（请用反引号包裹测试路径或诚实标为「守卫：无」）："${preview}"`,
      );
    }

    for (const { lineNumber, rawPath } of unbacktickedPaths) {
      violations.push(
        `${rel}:${lineNumber} 守卫声明中存在未用反引号包裹的文件路径 \`${rawPath}\`（请用反引号包裹合法自动化测试路径）`,
      );
    }

    for (const { lineNumber, rawSpan, fileRef } of candidates) {
      if (OBVIOUSLY_DISALLOWED_GUARD_EXT_RE.test(fileRef)) {
        violations.push(
          `${rel}:${lineNumber} 守卫指针 \`${fileRef}\`（原文 \`${rawSpan}\`）不是合法自动化测试文件（仅允许 *.test.{ts,tsx,mjs}、*.rs、scripts/test-*.mjs、tests/browser/*.mjs）`,
        );
        continue;
      }

      const matches = resolveGuardPointer(fileRef, fileIndex);
      if (matches.length === 0) {
        violations.push(
          `${rel}:${lineNumber} 守卫指针 \`${fileRef}\`（原文 \`${rawSpan}\`）在 ${GUARD_SEARCH_ROOTS.join("/")} 中不存在`,
        );
        continue;
      }

      if (matches.length > 1) {
        violations.push(
          `${rel}:${lineNumber} 守卫指针 \`${fileRef}\` 存在同名歧义（匹配 ${matches.length} 个文件：${matches.join(", ")}），请补全目录前缀消歧`,
        );
        continue;
      }

      const resolvedRel = matches[0];
      if (!ALLOWED_GUARD_FILE_RE.test(resolvedRel)) {
        violations.push(
          `${rel}:${lineNumber} 守卫指针 \`${fileRef}\` -> \`${resolvedRel}\` 不是合法自动化测试文件（仅允许 *.test.{ts,tsx,mjs}、*.rs、scripts/test-*.mjs、tests/browser/*.mjs）`,
        );
        continue;
      }

      const realTestErr = verifyGuardFileHasRealTests(resolvedRel, realTestCache);
      if (realTestErr) {
        violations.push(`${rel}:${lineNumber} 守卫指针 \`${fileRef}\`: ${realTestErr}`);
      }
    }
  }

  assert.deepEqual(violations, [], `守卫测试指针校验失败:\n- ${violations.join("\n- ")}`);
});

test("frozen archive docs/archive/ui-ux-spec-2026-12 matches SHA256SUMS.json and carries freeze headers", () => {
  const archiveDirAbs = path.join(root, ARCHIVE_REL_DIR);
  const readmeRel = `${ARCHIVE_REL_DIR}/README.md`;
  const sumsRel = `${ARCHIVE_REL_DIR}/SHA256SUMS.json`;

  const violations: string[] = [];
  if (!existsSync(path.join(root, readmeRel))) {
    violations.push(`缺少冻结归档说明文件 ${readmeRel}`);
  }
  if (!existsSync(path.join(root, sumsRel))) {
    violations.push(`缺少冻结归档校验清单 ${sumsRel}`);
    assert.deepEqual(violations, [], `冻结归档锁门禁失败:\n- ${violations.join("\n- ")}`);
  }

  let manifest: ArchiveManifest;
  try {
    manifest = JSON.parse(readUtf8(sumsRel)) as ArchiveManifest;
  } catch (err) {
    assert.fail(`${sumsRel} 不是合法 JSON: ${err instanceof Error ? err.message : String(err)}`);
  }

  assert.ok(
    manifest && typeof manifest.files === "object" && manifest.files !== null && !Array.isArray(manifest.files),
    `${sumsRel} 缺少有效的 files 对象字段`,
  );

  const manifestFiles = Object.keys(manifest.files).sort();
  const actualArchiveMdFiles = listMarkdownFiles(archiveDirAbs).filter((name) => name !== "README.md");

  if (manifestFiles.length === 0) {
    violations.push(`${sumsRel} 的 files 列表不能为空`);
  }

  const manifestSet = new Set(manifestFiles);
  const actualSet = new Set(actualArchiveMdFiles);
  const missingOnDisk = manifestFiles.filter((f) => !actualSet.has(f));
  const unlistedOnDisk = actualArchiveMdFiles.filter((f) => !manifestSet.has(f));

  if (missingOnDisk.length > 0) {
    violations.push(`${ARCHIVE_REL_DIR}/ 缺少 SHA256SUMS.json 登记的归档文件: ${missingOnDisk.join(", ")}`);
  }
  if (unlistedOnDisk.length > 0) {
    violations.push(`${ARCHIVE_REL_DIR}/ 存在未登记于 SHA256SUMS.json 的 .md 文件: ${unlistedOnDisk.join(", ")}`);
  }

  for (const name of manifestFiles) {
    const rel = `${ARCHIVE_REL_DIR}/${name}`;
    const abs = path.join(root, rel);
    if (!existsSync(abs)) continue;

    const entry = manifest.files[name];
    const expectedSha = typeof entry?.sha256 === "string" ? entry.sha256 : "";
    const expectedBytes = typeof entry?.bytes === "number" ? entry.bytes : Number.NaN;

    if (!/^[a-f0-9]{64}$/.test(expectedSha)) {
      violations.push(`${sumsRel} 中 ${name}.sha256 必须为 64 位小写十六进制字符串`);
    }
    if (!Number.isInteger(expectedBytes) || expectedBytes < 0) {
      violations.push(`${sumsRel} 中 ${name}.bytes 必须为非负整数`);
    }

    const buf = readBuf(rel);
    const actualBytes = buf.byteLength;
    const actualSha = createHash("sha256").update(buf).digest("hex");

    if (actualBytes !== expectedBytes) {
      violations.push(`${rel} 字节数不匹配: 实测 ${actualBytes} B != 锁值 ${expectedBytes} B（冻结归档不可修改）`);
    }
    if (actualSha !== expectedSha) {
      violations.push(`${rel} SHA-256 不匹配: 实测 ${actualSha} != 锁值 ${expectedSha}（冻结归档不可修改）`);
    }

    const first5Lines = buf.toString("utf8").split(/\r?\n/).slice(0, 5).join("\n");
    if (!first5Lines.includes("冻结归档")) {
      violations.push(`${rel} 前 5 行内缺少「冻结归档」只读声明`);
    }
  }

  assert.deepEqual(violations, [], `冻结归档锁门禁失败:\n- ${violations.join("\n- ")}`);
});

test("all relative Markdown links and GFM anchors resolve across AGENTS.md, master spec, specs, and archive", () => {
  const filesToScan: string[] = [];
  for (const rel of [AGENTS_REL, MASTER_SPEC_REL]) {
    if (existsSync(path.join(root, rel))) filesToScan.push(rel);
  }
  for (const name of listMarkdownFiles(path.join(root, SPECS_REL_DIR))) {
    filesToScan.push(`${SPECS_REL_DIR}/${name}`);
  }
  for (const name of listMarkdownFiles(path.join(root, ARCHIVE_REL_DIR))) {
    filesToScan.push(`${ARCHIVE_REL_DIR}/${name}`);
  }

  const slugCache = new Map<string, Set<string>>();
  const getSlugs = (absPath: string): Set<string> => {
    const cached = slugCache.get(absPath);
    if (cached) return cached;
    const slugs = extractGfmSlugs(readFileSync(absPath, "utf8"));
    slugCache.set(absPath, slugs);
    return slugs;
  };

  const violations: string[] = [];

  for (const rel of filesToScan) {
    const fileAbs = path.join(root, rel);
    const fileDir = path.dirname(fileAbs);
    const links = extractMarkdownLinks(readFileSync(fileAbs, "utf8"));

    for (const { lineNumber, rawTarget } of links) {
      if (SKIPPED_LINK_SCHEME_RE.test(rawTarget)) continue;

      const hashIdx = rawTarget.indexOf("#");
      const rawPathPart = (hashIdx === -1 ? rawTarget : rawTarget.slice(0, hashIdx)).split("?", 1)[0];
      const rawAnchor = hashIdx === -1 ? null : rawTarget.slice(hashIdx + 1);

      const targetAbs =
        rawPathPart.length === 0
          ? fileAbs
          : (() => {
              const decodedPath = safeDecodeUri(rawPathPart);
              return decodedPath.startsWith("/") ? path.join(root, decodedPath) : path.resolve(fileDir, decodedPath);
            })();

      const relFromRoot = path.relative(root, targetAbs);
      if (relFromRoot.startsWith("..") || path.isAbsolute(relFromRoot)) {
        violations.push(`${rel}:${lineNumber} 相对链接越出仓库根目录: (${rawTarget})`);
        continue;
      }

      if (!existsSync(targetAbs)) {
        violations.push(`${rel}:${lineNumber} 断链目标不存在: (${rawTarget}) -> ${toPosix(relFromRoot)}`);
        continue;
      }

      if (rawAnchor !== null && rawAnchor.length > 0) {
        const stat = statSync(targetAbs);
        if (!stat.isFile()) {
          violations.push(`${rel}:${lineNumber} 锚点目标不是文件: (${rawTarget})`);
          continue;
        }

        if (targetAbs.endsWith(".md")) {
          const decodedAnchor = safeDecodeUri(rawAnchor);
          const slugs = getSlugs(targetAbs);
          if (!slugs.has(decodedAnchor)) {
            const lowerMatch = slugs.has(decodedAnchor.toLowerCase())
              ? `（提示：小写形式 #${decodedAnchor.toLowerCase()} 存在）`
              : "";
            violations.push(
              `${rel}:${lineNumber} 锚点在目标文档中不存在: (${rawTarget}) -> ${toPosix(relFromRoot)}#${decodedAnchor}${lowerMatch}`,
            );
          }
        } else if (!/^L\d+(?:-L?\d+)?$/.test(rawAnchor)) {
          violations.push(`${rel}:${lineNumber} 非 Markdown 目标含无效锚点: (${rawTarget})`);
        }
      }
    }
  }

  assert.deepEqual(violations, [], `全链路相对链接与 GFM 锚点门禁失败:\n- ${violations.join("\n- ")}`);
});
