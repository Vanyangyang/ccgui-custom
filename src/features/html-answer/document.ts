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

const FALLBACK: Record<keyof typeof HTML_ANSWER_TOKENS, [light: string, dark: string]> = {
  fg: ["#1f2328", "#e6edf3"],
  "fg-muted": ["#59636e", "#9198a1"],
  "fg-subtle": ["#818b98", "#6e7681"],
  surface: ["#ffffff", "#0d1117"],
  "surface-alt": ["#f6f8fa", "#161b22"],
  border: ["#d1d9e0", "#3d444d"],
  accent: ["#0969da", "#4493f8"],
  positive: ["#1a7f37", "#3fb950"],
  warning: ["#9a6700", "#d29922"],
  danger: ["#d1242f", "#f85149"],
  font: ["system-ui, -apple-system, 'Segoe UI', 'Microsoft YaHei', sans-serif", "system-ui, -apple-system, 'Segoe UI', 'Microsoft YaHei', sans-serif"],
  mono: ["ui-monospace, 'Cascadia Code', Consolas, monospace", "ui-monospace, 'Cascadia Code', Consolas, monospace"],
};

// The frame inherits the app CSP as well; this narrower copy keeps the same
// guarantees where the host page policy differs (web mode, tests).
const FRAME_CSP = "default-src 'none'; style-src 'unsafe-inline'; img-src 'self' data: blob: asset: http://asset.localhost https://asset.localhost; font-src data:; media-src 'none'; form-action 'none'; base-uri 'none'";
const REMOVED_ELEMENTS = "script, iframe, frame, frameset, object, embed, applet, portal, base, link, meta[http-equiv]";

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

function baseStyle(theme: HtmlAnswerTheme): string {
  const vars = (Object.keys(HTML_ANSWER_TOKENS) as (keyof typeof HTML_ANSWER_TOKENS)[])
    .map(name => `--ccgui-${name}:${cssValue(theme.tokens[name] ?? FALLBACK[name][theme.dark ? 1 : 0])}`)
    .join(";");
  return `:root{color-scheme:${theme.dark ? "dark" : "light"};${vars}}`
    + "*,*::before,*::after{box-sizing:border-box}"
    + "html,body{margin:0;background:transparent}"
    + "body{padding:14px 16px;color:var(--ccgui-fg);font-family:var(--ccgui-font);font-size:14px;line-height:1.6;overflow-wrap:anywhere}"
    + "h1,h2,h3,h4{line-height:1.3;margin:0.9em 0 0.5em}h1:first-child,h2:first-child,h3:first-child{margin-top:0}"
    + "p,ul,ol{margin:0.5em 0}a{color:var(--ccgui-accent)}"
    + "table{border-collapse:collapse;width:100%;margin:0.6em 0}th,td{border:1px solid var(--ccgui-border);padding:6px 10px;text-align:left;vertical-align:top}th{background:var(--ccgui-surface-alt)}"
    + "code,pre,kbd{font-family:var(--ccgui-mono);font-size:0.92em}pre{overflow:auto}"
    + "img,svg,video{max-width:100%;height:auto}summary{cursor:pointer}";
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

/** Builds the srcdoc for a view: strips active and fetching elements, rewrites
 *  local image paths, and prepends the CSP and theme base style so the view's
 *  own styles still win. Always emits a doctype (no quirks mode). */
export function buildHtmlAnswerDocument(source: string, theme: HtmlAnswerTheme, fileUrl?: (path: string) => string): string {
  const doc = new DOMParser().parseFromString(source, "text/html");
  doc.querySelectorAll(REMOVED_ELEMENTS).forEach(node => node.remove());
  for (const element of Array.from(doc.querySelectorAll("*"))) {
    for (const attribute of Array.from(element.attributes)) {
      if (/^on/i.test(attribute.name)) element.removeAttribute(attribute.name);
    }
  }
  if (fileUrl) {
    doc.querySelectorAll("img[src]").forEach(img => {
      const path = localImagePath(img.getAttribute("src") ?? "");
      if (path) img.setAttribute("src", fileUrl(path));
    });
  }
  const head = doc.head;
  const style = doc.createElement("style");
  style.textContent = baseStyle(theme);
  head.prepend(style);
  const csp = doc.createElement("meta");
  csp.setAttribute("http-equiv", "Content-Security-Policy");
  csp.setAttribute("content", FRAME_CSP);
  head.prepend(csp);
  const charset = doc.createElement("meta");
  charset.setAttribute("charset", "utf-8");
  head.prepend(charset);
  return `<!doctype html>${doc.documentElement.outerHTML}`;
}
