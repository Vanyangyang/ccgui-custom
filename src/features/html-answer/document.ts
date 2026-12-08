/** Fenced HTML views: the model writes one ```ccgui-html block; the host shows
 *  it in a script-less sandboxed frame. Only static HTML, CSS and inline SVG
 *  render, so the frame can share the app origin for sizing and link routing
 *  without giving model output a way to run code or reach the network. */
export const HTML_ANSWER_LANGUAGE = "ccgui-html";
export const HTML_ANSWER_LIMIT_BYTES = 262_144;

/** Theme tokens exposed to views as `--ccgui-*`, mapped from app tokens. */
export const HTML_ANSWER_TOKENS = {
  fg: "--color-text-primary",
  "fg-muted": "--color-text-secondary",
  "fg-subtle": "--color-text-tertiary",
  surface: "--color-background-primary-default",
  "surface-alt": "--color-background-secondary-default",
  border: "--color-separator-border",
  accent: "--color-accent-500",
  positive: "--color-state-success-text",
  warning: "--color-text-warning-primary",
  danger: "--color-text-error-primary",
  font: "--font-sans",
  mono: "--font-mono",
} as const;

export type HtmlAnswerTheme = { dark: boolean; tokens: Partial<Record<keyof typeof HTML_ANSWER_TOKENS, string>> };

export type HtmlAnswerMeta = {
  title: string;
  summary: string;
  decisionCount: number;
  headingCount: number;
};

export type BuildHtmlAnswerOptions = {
  standalone?: boolean;
  title?: string;
};

const FALLBACK_FONT = "system-ui, -apple-system, 'PingFang SC', 'Hiragino Sans GB', 'Noto Sans CJK SC', 'Segoe UI', 'Microsoft YaHei UI', 'Microsoft YaHei', sans-serif";
const FALLBACK_MONO = "ui-monospace, 'Cascadia Code', Consolas, monospace";

const FALLBACK: Record<keyof typeof HTML_ANSWER_TOKENS, [light: string, dark: string]> = {
  fg: ["#1f2328", "#e6edf3"],
  "fg-muted": ["#59636e", "#9198a1"],
  "fg-subtle": ["#656d76", "#8b949e"],
  surface: ["#ffffff", "#0d1117"],
  "surface-alt": ["#f6f8fa", "#161b22"],
  border: ["#d1d9e0", "#3d444d"],
  accent: ["#0969da", "#4493f8"],
  positive: ["#1a7f37", "#3fb950"],
  warning: ["#9a6700", "#d29922"],
  danger: ["#d1242f", "#f85149"],
  font: [FALLBACK_FONT, FALLBACK_FONT],
  mono: [FALLBACK_MONO, FALLBACK_MONO],
};

// The frame inherits the app CSP as well; this narrower copy keeps the same
// guarantees where the host page policy differs (web mode, tests).
const FRAME_CSP = "default-src 'none'; style-src 'unsafe-inline'; img-src 'self' data: blob: asset: http://asset.localhost https://asset.localhost; font-src data:; media-src 'none'; form-action 'none'; base-uri 'none'";
// Standalone browser exports stay zero-script and zero-network while allowing
// local file: images alongside data/blob URIs.
const STANDALONE_CSP = "default-src 'none'; style-src 'unsafe-inline'; img-src 'self' data: blob: file:; font-src data:; media-src 'none'; form-action 'none'; base-uri 'none'";
const REMOVED_ELEMENTS = "script, iframe, frame, frameset, object, embed, applet, portal, base, link, meta[http-equiv]";
const XLINK_NS = "http://www.w3.org/1999/xlink";

export function isClosedHtmlFence(raw: string): boolean {
  const lines = raw.replace(/\r\n/g, "\n").split("\n");
  const first = /^ {0,3}(`{3,}|~{3,})ccgui-html[ \t]*$/.exec(lines[0] ?? "");
  if (!first || lines.length < 2) return false;
  const last = lines.at(-1)?.trim() ?? "";
  return last.length >= first[1].length && [...last].every(char => char === first[1][0]);
}

export function htmlAnswerBytes(source: string): number {
  return new TextEncoder().encode(source).length;
}

/** Reads the app's resolved theme tokens; var() references are substituted by
 *  getComputedStyle, so the frame receives concrete colors. */
export function readHtmlAnswerTheme(root: HTMLElement = document.documentElement): HtmlAnswerTheme {
  const style = getComputedStyle(root);
  const tokens: HtmlAnswerTheme["tokens"] = {};
  for (const [name, appToken] of Object.entries(HTML_ANSWER_TOKENS) as [keyof typeof HTML_ANSWER_TOKENS, string][]) {
    const value = style.getPropertyValue(appToken).trim();
    if (value) tokens[name] = value;
  }
  return { dark: root.classList.contains("dark"), tokens };
}

function cssValue(value: string): string {
  // Tokens come from our own stylesheet, but never let one close the rule.
  return value.replace(/[;{}<>]/g, "");
}

function cleanText(raw: string | null | undefined, maxLength?: number): string {
  const normalized = (raw ?? "").replace(/\s+/g, " ").trim();
  if (!maxLength || normalized.length <= maxLength) return normalized;
  return `${normalized.slice(0, maxLength - 1).trimEnd()}…`;
}

function firstNonEmptyText(elements: Iterable<Element>, maxLength?: number): string {
  for (const element of elements) {
    const text = cleanText(element.textContent, maxLength);
    if (text) return text;
  }
  return "";
}

/** Extracts title, summary, decision count and TOC heading count from raw HTML
 *  source without executing scripts or leaking CSS rules into text. */
export function extractHtmlAnswerMeta(source: string): HtmlAnswerMeta {
  const doc = new DOMParser().parseFromString(source, "text/html");
  doc.querySelectorAll(`${REMOVED_ELEMENTS}, style, noscript, template`).forEach(node => node.remove());

  const title = firstNonEmptyText(doc.body.querySelectorAll("h1"), 120)
    || firstNonEmptyText(doc.body.querySelectorAll("h2"), 120)
    || cleanText(doc.head.querySelector("title")?.textContent, 120)
    || firstNonEmptyText(doc.body.querySelectorAll("h3"), 120);

  let summary = "";
  const tldr = doc.body.querySelector(".cc-tldr");
  if (tldr) {
    summary = firstNonEmptyText(tldr.querySelectorAll("p"), 180);
    if (!summary) {
      const clone = tldr.cloneNode(true) as Element;
      clone.querySelectorAll("h1, h2, h3, h4, .cc-tldr-label, .cc-badge, [data-decision]").forEach(node => node.remove());
      summary = cleanText(clone.textContent, 180);
    }
  }
  if (!summary) {
    const topParagraphs = Array.from(doc.body.querySelectorAll("p")).filter(p => !p.closest("details"));
    summary = firstNonEmptyText(topParagraphs, 180)
      || firstNonEmptyText(doc.body.querySelectorAll("p"), 180)
      || firstNonEmptyText(doc.body.querySelectorAll("blockquote"), 180);
  }

  const decisionIds = new Set<string>();
  let anonymousDecisions = 0;
  doc.body.querySelectorAll("[data-decision]").forEach(el => {
    const id = el.getAttribute("data-decision")?.trim();
    if (id) decisionIds.add(id);
    else anonymousDecisions += 1;
  });

  const headingCount = Array.from(doc.body.querySelectorAll("h1, h2, h3"))
    .filter(el => cleanText(el.textContent).length > 0)
    .length;

  return {
    title,
    summary,
    decisionCount: decisionIds.size + anonymousDecisions,
    headingCount,
  };
}

function baseStyle(theme: HtmlAnswerTheme, standalone = false): string {
  const vars = (Object.keys(HTML_ANSWER_TOKENS) as (keyof typeof HTML_ANSWER_TOKENS)[])
    .map(name => `--ccgui-${name}:${cssValue(theme.tokens[name] ?? FALLBACK[name][theme.dark ? 1 : 0])}`)
    .join(";");

  const derived = [
    "--ccgui-accent-soft:color-mix(in srgb,var(--ccgui-accent) 12%,transparent)",
    "--ccgui-accent-border:color-mix(in srgb,var(--ccgui-accent) 32%,transparent)",
    "--ccgui-positive-soft:color-mix(in srgb,var(--ccgui-positive) 12%,transparent)",
    "--ccgui-positive-border:color-mix(in srgb,var(--ccgui-positive) 32%,transparent)",
    "--ccgui-warning-soft:color-mix(in srgb,var(--ccgui-warning) 12%,transparent)",
    "--ccgui-warning-border:color-mix(in srgb,var(--ccgui-warning) 32%,transparent)",
    "--ccgui-danger-soft:color-mix(in srgb,var(--ccgui-danger) 12%,transparent)",
    "--ccgui-danger-border:color-mix(in srgb,var(--ccgui-danger) 32%,transparent)",
    "--ccgui-hover:color-mix(in srgb,var(--ccgui-fg) 4%,transparent)",
    "--ccgui-border-subtle:color-mix(in srgb,var(--ccgui-border) 60%,transparent)",
    "--ccgui-radius:10px",
    "--ccgui-radius-sm:6px",
    "--ccgui-measure:42em",
    "--ccgui-zoom:1",
  ].join(";");

  const bodyBg = standalone ? "var(--ccgui-surface)" : "transparent";
  const bodyPadding = standalone ? "28px 24px 48px" : "18px 20px 24px";

  const proseScope = ":is(p,ul,ol,dl,blockquote,h1,h2,h3,h4,hr,details,.cc-callout,.cc-timeline)";
  const wideScope = ":is(.cc-wide,.cc-table-wrap,.cc-grid,.cc-kpi-row,.cc-tldr,.cc-decision,pre,figure,svg)";
  const plainSection = ":is(section,article,main,div):not(.cc-tldr):not(.cc-card):not(.cc-callout):not(.cc-decision):not(.cc-grid):not(.cc-kpi-row):not(.cc-kpi):not(.cc-timeline):not(.cc-table-wrap)";

  return [
    `:root{color-scheme:${theme.dark ? "dark" : "light"};${vars};${derived}}`,
    "*,*::before,*::after{box-sizing:border-box}",
    "html{scroll-behavior:smooth;-webkit-text-size-adjust:100%}",
    `html,body{margin:0;background:${bodyBg}}`,
    `body{padding:${bodyPadding};color:var(--ccgui-fg);font-family:var(--ccgui-font);font-size:calc(15px * var(--ccgui-zoom, 1));line-height:1.7;overflow-wrap:break-word;word-break:normal;text-rendering:optimizeLegibility;-webkit-font-smoothing:antialiased}`,
    "#ccgui-doc-root{display:flow-root;container-type:inline-size;min-width:0}",
    // Reading measure vs full width modes
    `html[data-width="measure"] #ccgui-doc-root>${proseScope},html[data-width="measure"] #ccgui-doc-root>${plainSection}>${proseScope}{max-width:min(100%,var(--ccgui-measure));margin-inline:auto}`,
    `html[data-width="measure"] #ccgui-doc-root>${wideScope},html[data-width="measure"] #ccgui-doc-root>${plainSection}>${wideScope}{max-width:min(100%,72rem);margin-inline:auto}`,
    'html[data-width="full"] #ccgui-doc-root>*{max-width:none}',
    // Headings & hierarchy
    "h1,h2,h3,h4{color:var(--ccgui-fg);line-height:1.32;scroll-margin-top:16px}",
    "h1{font-size:1.55em;font-weight:700;letter-spacing:-0.015em;margin:0 0 0.65em;padding-bottom:0.35em;border-bottom:1px solid var(--ccgui-border-subtle)}",
    "h2{font-size:1.25em;font-weight:600;letter-spacing:-0.01em;margin:1.45em 0 0.55em;padding-bottom:0.25em;border-bottom:1px solid var(--ccgui-border-subtle)}",
    "h3{font-size:1.07em;font-weight:600;margin:1.2em 0 0.45em}",
    "h4{font-size:0.96em;font-weight:600;color:var(--ccgui-fg-muted);margin:1em 0 0.35em}",
    "h1:first-child,h2:first-child,h3:first-child,h4:first-child{margin-top:0}",
    // Paragraphs, inline text & links
    "p{margin:0.75em 0}p:first-child{margin-top:0}p:last-child{margin-bottom:0}",
    "strong,b{font-weight:600;color:var(--ccgui-fg)}",
    "small{font-size:0.875em;color:var(--ccgui-fg-muted)}",
    "a{color:var(--ccgui-accent);text-decoration:underline;text-decoration-color:color-mix(in srgb,var(--ccgui-accent) 42%,transparent);text-underline-offset:2px;transition:color 0.15s ease,text-decoration-color 0.15s ease}",
    "a:hover{text-decoration-color:var(--ccgui-accent)}",
    "a:focus-visible,summary:focus-visible,[data-decision] [data-option]:focus-visible{outline:2px solid var(--ccgui-accent);outline-offset:2px;border-radius:4px}",
    ":target{scroll-margin-top:16px;background:var(--ccgui-accent-soft);box-shadow:0 0 0 4px var(--ccgui-accent-soft);border-radius:var(--ccgui-radius-sm)}",
    // Lists & definition lists
    "ul,ol{margin:0.7em 0;padding-left:1.55em}li{margin:0.32em 0}li>ul,li>ol{margin:0.25em 0}",
    "dl{margin:0.8em 0}dt{font-weight:600;color:var(--ccgui-fg);margin-top:0.6em}dd{margin:0.2em 0 0.5em 1.2em;color:var(--ccgui-fg-muted)}",
    // Blockquote, hr, figure, mark
    "blockquote{margin:0.9em 0;padding:10px 16px;border-left:3px solid var(--ccgui-accent);background:var(--ccgui-surface-alt);border-radius:0 var(--ccgui-radius-sm) var(--ccgui-radius-sm) 0;color:var(--ccgui-fg-muted)}",
    "blockquote>:first-child{margin-top:0}blockquote>:last-child{margin-bottom:0}",
    "hr{border:0;border-top:1px solid var(--ccgui-border);margin:1.4em 0}",
    "figure{margin:1em 0;padding:0}",
    "figure img{display:block;margin-inline:auto}",
    "figcaption{margin-top:0.45em;font-size:0.86em;color:var(--ccgui-fg-subtle);text-align:center;line-height:1.5}",
    "mark{background:var(--ccgui-warning-soft);color:inherit;padding:0.08em 0.32em;border-radius:4px;box-decoration-break:clone}",
    // Tables
    ".cc-table-wrap{overflow-x:auto;border:1px solid var(--ccgui-border);border-radius:var(--ccgui-radius);margin:0.9em 0;background:var(--ccgui-surface)}",
    "table{border-collapse:separate;border-spacing:0;width:100%;margin:0;font-size:0.93em;line-height:1.55;font-variant-numeric:tabular-nums}",
    "th,td{padding:9px 13px;text-align:left;vertical-align:top;border:0;border-bottom:1px solid var(--ccgui-border-subtle);word-break:normal;overflow-wrap:break-word}",
    "th{position:sticky;top:0;z-index:1;background:var(--ccgui-surface-alt);color:var(--ccgui-fg);font-weight:600;border-bottom:1px solid var(--ccgui-border)}",
    "tbody:last-child tr:last-child td,tfoot:last-child tr:last-child td,table>tr:last-child td{border-bottom:0}",
    "tfoot td{background:var(--ccgui-surface-alt);font-weight:600;border-top:1px solid var(--ccgui-border)}",
    "tbody tr:hover td{background:var(--ccgui-hover)}",
    ".cc-num,th[data-num],td[data-num]{text-align:right;font-variant-numeric:tabular-nums;white-space:nowrap}",
    "th.cc-col-rec{background:var(--ccgui-accent-soft);color:var(--ccgui-accent);border-bottom-color:var(--ccgui-accent-border)}",
    "td.cc-col-rec{background:color-mix(in srgb,var(--ccgui-accent) 6%,transparent)}",
    "tbody tr:hover td.cc-col-rec{background:var(--ccgui-accent-soft)}",
    "tr.cc-row-diff td{background:var(--ccgui-warning-soft)}",
    "tr.cc-row-diff td:first-child{box-shadow:inset 3px 0 0 var(--ccgui-warning)}",
    "tr.cc-row-diff td.cc-col-rec{background:color-mix(in srgb,var(--ccgui-accent) 10%,var(--ccgui-warning-soft))}",
    // Details & summary
    "details{margin:0.85em 0;border:1px solid var(--ccgui-border);border-radius:var(--ccgui-radius);background:var(--ccgui-surface-alt);overflow:hidden}",
    "summary{cursor:pointer;padding:10px 14px;font-weight:600;color:var(--ccgui-fg);list-style:none;display:flex;align-items:center;gap:8px;user-select:none;transition:background 0.15s ease}",
    "summary::-webkit-details-marker{display:none}",
    'summary::before{content:"";display:inline-block;flex:none;width:0;height:0;border-style:solid;border-width:4.5px 0 4.5px 7px;border-color:transparent transparent transparent var(--ccgui-fg-subtle);transition:transform 0.16s ease,border-left-color 0.16s ease}',
    "summary:hover{background:var(--ccgui-hover)}",
    "details[open]>summary{border-bottom:1px solid var(--ccgui-border-subtle)}",
    "details[open]>summary::before{transform:rotate(90deg);border-left-color:var(--ccgui-accent)}",
    "details>:not(summary){margin-inline:14px}",
    "details>:nth-child(2){margin-top:12px}",
    "details>:last-child{margin-bottom:12px}",
    // Code, pre, kbd & host copy button
    "code,pre,kbd{font-family:var(--ccgui-mono);font-size:0.88em}",
    ":not(pre)>code{background:var(--ccgui-surface-alt);border:1px solid var(--ccgui-border-subtle);border-radius:4px;padding:0.12em 0.38em;word-break:break-word}",
    "pre{position:relative;margin:0.9em 0;padding:13px 16px;background:var(--ccgui-surface-alt);border:1px solid var(--ccgui-border);border-radius:var(--ccgui-radius);overflow-x:auto;line-height:1.55}",
    "pre code{background:transparent;border:0;padding:0;font-size:inherit;color:inherit;white-space:pre}",
    "kbd{display:inline-block;padding:0.1em 0.42em;font-size:0.82em;line-height:1.4;color:var(--ccgui-fg);background:var(--ccgui-surface-alt);border:1px solid var(--ccgui-border);border-bottom-width:2px;border-radius:5px}",
    ".cc-code-copy{position:absolute;top:8px;right:8px;z-index:2;padding:3px 8px;font-family:var(--ccgui-font);font-size:12px;line-height:1.3;color:var(--ccgui-fg-muted);background:var(--ccgui-surface);border:1px solid var(--ccgui-border);border-radius:var(--ccgui-radius-sm);cursor:pointer;opacity:0;transition:opacity 0.15s ease,color 0.15s ease,border-color 0.15s ease}",
    'pre:hover .cc-code-copy,pre:focus-within .cc-code-copy,.cc-code-copy:focus-visible,.cc-code-copy[data-copied="true"]{opacity:1}',
    ".cc-code-copy:hover{color:var(--ccgui-fg);border-color:var(--ccgui-accent-border)}",
    '.cc-code-copy[data-copied="true"]{color:var(--ccgui-positive);border-color:var(--ccgui-positive-border);background:var(--ccgui-positive-soft)}',
    // Media & SVG
    "img,svg,video{max-width:100%;height:auto}",
    "#ccgui-doc-root img{cursor:zoom-in;border-radius:var(--ccgui-radius-sm)}",
    "#ccgui-doc-root>svg,figure svg{display:block;margin-inline:auto}",
    // Semantic components: TL;DR, KPI, Grid/Card, Badge, Callout, Diff, Timeline, Decision
    ".cc-tldr{position:relative;margin:0 0 1.15em;padding:14px 18px;background:linear-gradient(135deg,var(--ccgui-accent-soft),var(--ccgui-surface-alt) 72%);border:1px solid var(--ccgui-accent-border);border-left:4px solid var(--ccgui-accent);border-radius:var(--ccgui-radius)}",
    ".cc-tldr>:first-child{margin-top:0}.cc-tldr>:last-child{margin-bottom:0}",
    ".cc-tldr-label{font-size:0.78em;font-weight:700;letter-spacing:0.04em;text-transform:uppercase;color:var(--ccgui-accent);margin-bottom:4px}",
    ".cc-kpi-row{display:grid;grid-template-columns:repeat(auto-fit,minmax(min(100%,124px),1fr));gap:10px;margin:0.9em 0}",
    ".cc-kpi{padding:12px 14px;background:var(--ccgui-surface-alt);border:1px solid var(--ccgui-border);border-radius:var(--ccgui-radius);display:flex;flex-direction:column;gap:3px;min-width:0}",
    ".cc-kpi-label{font-size:0.8em;color:var(--ccgui-fg-subtle);line-height:1.35}",
    ".cc-kpi-value{font-size:1.45em;font-weight:700;line-height:1.2;color:var(--ccgui-fg);font-variant-numeric:tabular-nums;letter-spacing:-0.02em}",
    ".cc-kpi-note{font-size:0.8em;color:var(--ccgui-fg-muted);line-height:1.4}",
    ".cc-grid{display:grid;grid-template-columns:repeat(auto-fit,minmax(min(100%,240px),1fr));gap:12px;margin:0.9em 0}",
    ".cc-card{padding:14px 16px;background:var(--ccgui-surface-alt);border:1px solid var(--ccgui-border);border-radius:var(--ccgui-radius);min-width:0}",
    ".cc-card>:first-child{margin-top:0}.cc-card>:last-child{margin-bottom:0}",
    ".cc-badge{display:inline-flex;align-items:center;gap:4px;padding:0.14em 0.6em;font-size:0.78em;font-weight:600;line-height:1.45;border-radius:999px;border:1px solid var(--ccgui-border);background:var(--ccgui-surface-alt);color:var(--ccgui-fg-muted);vertical-align:middle;white-space:nowrap}",
    ".cc-badge-ok{background:var(--ccgui-positive-soft);border-color:var(--ccgui-positive-border);color:var(--ccgui-positive)}",
    ".cc-badge-warn{background:var(--ccgui-warning-soft);border-color:var(--ccgui-warning-border);color:var(--ccgui-warning)}",
    ".cc-badge-danger{background:var(--ccgui-danger-soft);border-color:var(--ccgui-danger-border);color:var(--ccgui-danger)}",
    ".cc-badge-accent{background:var(--ccgui-accent-soft);border-color:var(--ccgui-accent-border);color:var(--ccgui-accent)}",
    ".cc-callout{margin:0.9em 0;padding:12px 15px;border-radius:var(--ccgui-radius);border:1px solid var(--ccgui-border);border-left-width:3.5px;background:var(--ccgui-surface-alt)}",
    ".cc-callout>:first-child{margin-top:0}.cc-callout>:last-child{margin-bottom:0}",
    ".cc-callout-info{background:var(--ccgui-accent-soft);border-color:var(--ccgui-accent-border);border-left-color:var(--ccgui-accent)}",
    ".cc-callout-ok{background:var(--ccgui-positive-soft);border-color:var(--ccgui-positive-border);border-left-color:var(--ccgui-positive)}",
    ".cc-callout-warn{background:var(--ccgui-warning-soft);border-color:var(--ccgui-warning-border);border-left-color:var(--ccgui-warning)}",
    ".cc-callout-danger{background:var(--ccgui-danger-soft);border-color:var(--ccgui-danger-border);border-left-color:var(--ccgui-danger)}",
    ".cc-diff-add{background:var(--ccgui-positive-soft);color:var(--ccgui-positive);border-radius:3px;padding:0.05em 0.3em}",
    ".cc-diff-del{background:var(--ccgui-danger-soft);color:var(--ccgui-danger);border-radius:3px;padding:0.05em 0.3em;text-decoration:line-through}",
    ".cc-timeline{position:relative;margin:1em 0;padding-left:22px;list-style:none;border-left:2px solid var(--ccgui-border)}",
    ".cc-timeline>*{position:relative;margin:0 0 14px;padding:0}",
    ".cc-timeline>*:last-child{margin-bottom:0}",
    '.cc-timeline>*::before{content:"";position:absolute;left:-28px;top:0.45em;width:10px;height:10px;border-radius:999px;background:var(--ccgui-surface);border:2px solid var(--ccgui-accent)}',
    ".cc-decision,[data-decision]{margin:1em 0;padding:14px 16px;border:1px solid var(--ccgui-border);border-radius:var(--ccgui-radius);background:var(--ccgui-surface-alt)}",
    "[data-decision]>:first-child{margin-top:0}[data-decision]>:last-child{margin-bottom:0}",
    "[data-decision] [data-option]{position:relative;cursor:pointer;padding:10px 38px 10px 14px;border:1px solid var(--ccgui-border);border-radius:var(--ccgui-radius-sm);background:var(--ccgui-surface);transition:border-color 0.15s ease,background 0.15s ease,box-shadow 0.15s ease}",
    "[data-decision] button[data-option]{width:100%;font:inherit;color:inherit;text-align:left}",
    "[data-decision] [data-option]:not(tr):not(td):not(th){display:block;margin:8px 0}",
    ".cc-grid>[data-option]{margin:0}",
    "[data-decision] [data-option]:hover{border-color:var(--ccgui-accent-border);background:color-mix(in srgb,var(--ccgui-accent) 5%,var(--ccgui-surface))}",
    '[data-decision] [data-option][data-recommended="true"]{border-color:var(--ccgui-accent-border);box-shadow:inset 3px 0 0 var(--ccgui-accent)}',
    '[data-decision] [data-option][data-cc-selected="true"]{border-color:var(--ccgui-accent);background:var(--ccgui-accent-soft);box-shadow:0 0 0 1.5px var(--ccgui-accent)}',
    '[data-decision] [data-option][data-cc-selected="true"]:not(tr)::after{content:"✓";position:absolute;top:10px;right:12px;width:20px;height:20px;border-radius:999px;background:var(--ccgui-accent);color:#ffffff;font-size:12px;font-weight:700;display:flex;align-items:center;justify-content:center;line-height:1}',
    // Container responsiveness for narrow side panels
    "@container (max-width:525px){.cc-tldr,.cc-card,.cc-decision,[data-decision]{padding:12px 13px}.cc-kpi-row{grid-template-columns:repeat(auto-fit,minmax(min(100%,120px),1fr));gap:8px}.cc-kpi{padding:10px 12px}.cc-kpi-value{font-size:1.3em}th,td{padding:7px 10px}}",
    "@container (max-width:503px){.cc-kpi-row{grid-template-columns:repeat(auto-fit,minmax(min(100%,164px),1fr))}}",
    // Reduced motion & print
    "@media (prefers-reduced-motion:reduce){html{scroll-behavior:auto}*,*::before,*::after{transition-duration:0.01ms !important;animation-duration:0.01ms !important}}",
    "@media print{html,body{background:#ffffff !important;color:#1f2328 !important;padding:0}th{position:static}.cc-table-wrap{overflow:visible;border-color:#d1d9e0}tr,.cc-card,.cc-kpi,.cc-callout,.cc-tldr,.cc-decision,pre,blockquote,figure{break-inside:avoid;page-break-inside:avoid}h1,h2,h3,h4{break-after:avoid;page-break-after:avoid}.cc-code-copy{display:none !important}a{text-decoration:none;color:inherit}}",
  ].join("\n");
}

/** Local absolute paths (`C:/x.png`, `/home/x.png`, `file:///...`) → a URL the
 *  frame may load; anything else is left for the CSP to allow or block. */
function localImagePath(src: string): string | null {
  const value = src.trim();
  if (/^file:\/\//i.test(value)) {
    try {
      const path = decodeURIComponent(new URL(value).pathname);
      return path.replace(/^\/(?=[A-Za-z]:\/)/, "");
    } catch { return null; }
  }
  if (/^[A-Za-z]:[\\/]/.test(value) || /^\/(?!\/)/.test(value)) return value;
  return null;
}

function toLocalFileUrl(path: string): string {
  const normalized = path.replace(/\\/g, "/");
  if (/^[A-Za-z]:\//.test(normalized)) {
    const encoded = normalized
      .split("/")
      .map((segment, index) => (index === 0 ? segment : encodeURIComponent(segment)))
      .join("/");
    return `file:///${encoded}`;
  }
  const encoded = normalized
    .split("/")
    .map(segment => encodeURIComponent(segment))
    .join("/");
  return `file://${encoded}`;
}

function rewriteImageSources(doc: Document, fileUrl?: (path: string) => string): void {
  doc.querySelectorAll("img[src]").forEach(img => {
    const path = localImagePath(img.getAttribute("src") ?? "");
    if (!path) return;
    img.setAttribute("data-cc-local-path", path);
    if (fileUrl) img.setAttribute("src", fileUrl(path));
  });

  doc.querySelectorAll("svg image").forEach(image => {
    const rawHref = image.getAttribute("href");
    const rawXlink = image.getAttribute("xlink:href") ?? image.getAttributeNS(XLINK_NS, "href");
    const primaryPath = localImagePath(rawHref ?? rawXlink ?? "");
    const xlinkPath = rawXlink !== null ? localImagePath(rawXlink) : null;
    const localPath = primaryPath ?? xlinkPath;
    if (!localPath) return;

    image.setAttribute("data-cc-local-path", localPath);
    if (!fileUrl) return;

    if (rawHref !== null) {
      const hrefPath = localImagePath(rawHref);
      if (hrefPath) image.setAttribute("href", fileUrl(hrefPath));
    }
    if (xlinkPath) {
      const rewritten = fileUrl(xlinkPath);
      if (image.hasAttributeNS(XLINK_NS, "href")) {
        image.setAttributeNS(XLINK_NS, "xlink:href", rewritten);
      } else {
        image.setAttribute("xlink:href", rewritten);
      }
    }
  });
}

function wrapDocRoot(doc: Document): HTMLElement {
  if (doc.body.children.length === 1 && doc.body.firstElementChild?.id === "ccgui-doc-root") {
    return doc.body.firstElementChild as HTMLElement;
  }
  const root = doc.createElement("div");
  root.id = "ccgui-doc-root";
  while (doc.body.firstChild) {
    root.append(doc.body.firstChild);
  }
  doc.body.append(root);
  return root;
}

function assignSectionIds(doc: Document, root: HTMLElement): void {
  const usedIds = new Set<string>();
  doc.querySelectorAll("[id]").forEach(el => {
    const id = el.getAttribute("id")?.trim();
    if (id) usedIds.add(id);
  });

  let index = 1;
  root.querySelectorAll("h1, h2, h3").forEach(heading => {
    const existing = heading.getAttribute("id")?.trim();
    if (existing) return;
    while (usedIds.has(`cc-sec-${index}`)) index += 1;
    const id = `cc-sec-${index}`;
    index += 1;
    usedIds.add(id);
    heading.setAttribute("id", id);
  });
}

function wrapTables(doc: Document, root: HTMLElement): void {
  Array.from(root.querySelectorAll("table")).forEach(table => {
    if (table.closest(".cc-table-wrap")) return;
    const wrap = doc.createElement("div");
    wrap.className = "cc-table-wrap";
    table.parentNode?.insertBefore(wrap, table);
    wrap.append(table);
  });
}

/** Builds the srcdoc for a view: strips active and fetching elements, rewrites
 *  local image paths, wraps content in `#ccgui-doc-root`, assigns heading IDs
 *  and table wrappers, and prepends the CSP and theme base style so the view's
 *  own styles still win. Always emits a doctype (no quirks mode). */
export function buildHtmlAnswerDocument(
  source: string,
  theme: HtmlAnswerTheme,
  fileUrl?: (path: string) => string,
  options?: BuildHtmlAnswerOptions,
): string {
  const standalone = options?.standalone === true;
  const doc = new DOMParser().parseFromString(source, "text/html");
  doc.querySelectorAll(REMOVED_ELEMENTS).forEach(node => node.remove());
  for (const element of Array.from(doc.querySelectorAll("*"))) {
    for (const attribute of Array.from(element.attributes)) {
      if (/^on/i.test(attribute.name)) element.removeAttribute(attribute.name);
    }
  }

  const effectiveFileUrl = fileUrl ?? (standalone ? toLocalFileUrl : undefined);
  rewriteImageSources(doc, effectiveFileUrl);

  const root = wrapDocRoot(doc);
  assignSectionIds(doc, root);
  wrapTables(doc, root);

  if (standalone) {
    doc.documentElement.setAttribute("data-width", "measure");
  }

  const head = doc.head;
  const titleText = options?.title?.trim();
  if (titleText) {
    let titleEl = head.querySelector("title");
    if (!titleEl) {
      titleEl = doc.createElement("title");
      head.append(titleEl);
    }
    titleEl.textContent = titleText;
  }

  const style = doc.createElement("style");
  style.textContent = baseStyle(theme, standalone);
  head.prepend(style);
  const csp = doc.createElement("meta");
  csp.setAttribute("http-equiv", "Content-Security-Policy");
  csp.setAttribute("content", standalone ? STANDALONE_CSP : FRAME_CSP);
  head.prepend(csp);
  const charset = doc.createElement("meta");
  charset.setAttribute("charset", "utf-8");
  head.prepend(charset);

  return `<!doctype html>${doc.documentElement.outerHTML}`;
}

/** Builds a self-contained, zero-script standalone HTML document suitable for
 *  opening in the system browser or downloading as an `.html` file. */
export function buildStandaloneHtmlExport(
  source: string,
  theme: HtmlAnswerTheme,
  title?: string,
): string {
  const resolvedTitle = title?.trim() || extractHtmlAnswerMeta(source).title || "HTML View";
  return buildHtmlAnswerDocument(source, theme, toLocalFileUrl, {
    standalone: true,
    title: resolvedTitle,
  });
}
