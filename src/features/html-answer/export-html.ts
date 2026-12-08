import { openHtmlPreview } from "@/lib/platform";

const DEFAULT_FILENAME_BASE = "plan";
const MAX_FILENAME_BASE_CHARS = 80;
const WINDOWS_RESERVED_NAME_RE = /^(con|prn|aux|nul|com[1-9]|lpt[1-9])$/i;

function truncateCodePoints(value: string, maxChars: number): string {
  if (value.length <= maxChars) return value;
  const chars = Array.from(value);
  if (chars.length <= maxChars) return value;
  return chars.slice(0, maxChars).join("");
}

/** Sanitize a title into a cross-platform safe `.html` download filename. */
export function sanitizeHtmlFilename(filenameBase?: string): string {
  const withoutExt = (filenameBase ?? "").trim().replace(/\.html?$/i, "");
  const cleaned = withoutExt
    .replace(/[<>:"/\\|?*\u0000-\u001f]+/g, "-")
    .replace(/\s+/g, "-")
    .replace(/-+/g, "-")
    .replace(/^[.\-\s]+|[.\-\s]+$/g, "");

  const clipped = truncateCodePoints(cleaned, MAX_FILENAME_BASE_CHARS).replace(
    /[.\-\s]+$/g,
    "",
  );
  const safeBase =
    !clipped || WINDOWS_RESERVED_NAME_RE.test(clipped)
      ? DEFAULT_FILENAME_BASE
      : clipped;
  return `${safeBase}.html`;
}

/** Open a pre-sanitized standalone HTML document in the system browser. */
export async function openHtmlInSystemBrowser(
  html: string,
  _title?: string,
): Promise<void> {
  if (!html.trim()) {
    throw new Error("HTML preview content is empty");
  }
  await openHtmlPreview(html);
}

/** Trigger a client-side `.html` file download via an ephemeral Blob URL. */
export function downloadStandaloneHtml(html: string, filenameBase?: string): void {
  const filename = sanitizeHtmlFilename(filenameBase);
  const blob = new Blob([html], { type: "text/html;charset=utf-8" });
  const url = URL.createObjectURL(blob);
  const link = document.createElement("a");
  link.href = url;
  link.download = filename;
  link.rel = "noopener";
  link.style.display = "none";

  document.body.appendChild(link);
  try {
    link.click();
  } finally {
    link.remove();
    window.setTimeout(() => {
      URL.revokeObjectURL(url);
    }, 10_000);
  }
}
