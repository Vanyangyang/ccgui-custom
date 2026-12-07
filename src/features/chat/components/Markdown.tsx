import { createContext, isValidElement, lazy, memo, Suspense, useContext, useMemo, useState, type ComponentProps, type ReactNode } from "react";
import ReactMarkdown, { type Components } from "react-markdown";
import remarkGfm from "remark-gfm";
import { cjk } from "@streamdown/cjk";
import remarkMath from "remark-math";
import rehypeKatex from "rehype-katex";
import "katex/dist/katex.min.css";
import { remarkDisplayMath } from "./remark-display-math";
import { isAlertClassName, remarkGithubAlerts } from "./remark-github-alerts";
import { AlertTitle } from "./github-alerts";
import {
  prepareMathText,
  restoreMathDollars,
} from "./math-delimiters";
import { RevealText } from "./reveal-text";
import { ChatImage } from "./ChatImage";
import { useLiveReveal } from "./use-live-reveal";
import { createRevealPlan } from "./reveal-plan";
import { createCachedHighlighter } from "./cached-highlight";
import { openExternal } from "@/lib/platform";
import { useTranslation } from "react-i18next";
import Copy from "lucide-react/dist/esm/icons/copy";
import Check from "lucide-react/dist/esm/icons/check";
import MessageSquare from "lucide-react/dist/esm/icons/message-square";
import { useFilesStore } from "@/features/files/store";
import { useChatStore } from "@/features/chat/store";
import { markdownRegistry, useRegistry } from "@ccgui/plugin-sdk";
import { useCopied } from "@/hooks/use-copied";
import { FileLinkContextMenu } from "./FileLinkContextMenu";
import { ChatLinkContextMenu } from "./ChatLinkContextMenu";
import { openChatLink } from "@/features/chat/chat-link-navigation";
import { resolveChatProjectFileLink } from "@/features/chat/project-file-links";
import { isDesktopVideoLink, openVideoFileLink } from "@/features/chat/video-file-links";
import { INTERACTIVE_LANGUAGE, isClosedInteractiveFence } from "@/features/interactive-answer/protocol";
import {
  formatChatLinkTarget,
  isChatLinkUrl,
  normalizeChatLink,
  parseChatLink,
  resolveChatLinkInList,
  type ChatLinkTarget,
} from "@/lib/chatLinks";
import {
  decodeFileLink,
  isFileLinkUrl,
  isLinkableFilePath,
  localFileUrlPath,
  resolveFilePath,
  toFileLink,
} from "@/lib/fileLinks";

// Emphasis-only CJK tokenizer (`**“文字”**中文`). It must precede remark-gfm;
// the package's "after" autolink/strikethrough changes are deliberately omitted.
const REMARK_PLUGINS = [...cjk.remarkPluginsBefore, remarkGfm, remarkMath, remarkDisplayMath, remarkGithubAlerts];
const InteractiveAnswer = lazy(() => import("@/features/interactive-answer/InteractiveAnswer"));
const InteractiveContext = createContext<{ enabled: boolean; source: string; streaming: boolean; identity?: string }>({ enabled: false, source: "", streaming: false });
const FileOpenContext = createContext<((path: string) => void) | undefined>(undefined);
const ChatOpenContext = createContext<((href: string) => void) | undefined>(undefined);
/** ReactMarkdown's plugin-list prop type, derived here instead of importing
 * `PluggableList` from unified (a transitive dep we don't declare). */
type PluginListProp = NonNullable<
  ComponentProps<typeof ReactMarkdown>["remarkPlugins"]
>;

function openFileFromChat(rawPath: string, workspacePath: string) {
  // Async on purpose: a path that only exists nested below the workspace
  // root (outer folder opened as workspace) is found through the index
  // fallback instead of dead-ending in a not-found tab.
  void resolveChatProjectFileLink(rawPath, workspacePath).then((path) => {
    if (!path) return;
    // Opens as a center-area tab; visible at every window width.
    void useFilesStore.getState().openFile(path);
  });
}

function openExternalUrl(url: string) {
  openExternal(url);
}

function containsImage(node: { type: string; tagName?: string; children?: readonly { type: string; tagName?: string }[] }): boolean {
  return node.tagName === "img" || !!node.children?.some(containsImage);
}

/** Green dotted-underline file link (parity with desktop-cc-gui). */
function FileLink({
  href,
  path,
  workspacePath,
  children,
}: {
  href: string;
  path: string;
  workspacePath: string;
  children: ReactNode;
}) {
  const resolved = resolveFilePath(path, workspacePath);
  const onOpenFile = useContext(FileOpenContext);
  const [menu, setMenu] = useState<{ x: number; y: number } | null>(null);
  return (
    <>
      <a
        className="md-file-link"
        href={href}
        title={resolved ?? path}
        onClick={(event) => {
          event.preventDefault();
          event.stopPropagation();
          if (onOpenFile) {
            onOpenFile(path);
          } else if (isDesktopVideoLink(resolved)) {
            // A double-click also emits two click events; launch once.
            if (event.detail <= 1) void openVideoFileLink(path, workspacePath);
          } else {
            openFileFromChat(path, workspacePath);
          }
        }}
        onContextMenu={(event) => {
          if (onOpenFile) return;
          event.preventDefault();
          event.stopPropagation();
          setMenu({ x: event.clientX, y: event.clientY });
        }}
      >
        {children}
      </a>
      {menu && (
        <FileLinkContextMenu
          menu={{ ...menu, path, resolvedPath: resolved, workspacePath }}
          onClose={() => setMenu(null)}
        />
      )}
    </>
  );
}

/** Accent-colored internal link that jumps directly to a saved CC GUI chat. */
function ChatLink({
  href,
  target,
  children,
}: {
  href: string;
  target: ChatLinkTarget;
  children: ReactNode;
}) {
  const { t } = useTranslation();
  const onOpenChat = useContext(ChatOpenContext);
  const [menu, setMenu] = useState<{ x: number; y: number } | null>(null);
  // Primitive selector so unrelated session metadata churn never re-renders links.
  const resolvedTitle = useChatStore((s) => {
    const match = resolveChatLinkInList(target, s.sessions);
    return match.kind === "found" ? (match.session.customTitle || match.session.title || "") : "";
  });
  const tooltip = resolvedTitle
    ? t("chat.chatLinkTooltip", { title: resolvedTitle })
    : t("chat.chatLinkTooltipFallback", { target: formatChatLinkTarget(target) });
  return (
    <>
      <a
        className="md-chat-link"
        href={href}
        title={tooltip}
        onClick={(event) => {
          event.preventDefault();
          event.stopPropagation();
          if (onOpenChat) {
            onOpenChat(href);
          } else {
            void openChatLink(href);
          }
        }}
        onContextMenu={(event) => {
          if (onOpenChat) return;
          event.preventDefault();
          event.stopPropagation();
          setMenu({ x: event.clientX, y: event.clientY });
        }}
      >
        <MessageSquare className="md-chat-link-icon" aria-hidden />
        {children}
      </a>
      {menu && (
        <ChatLinkContextMenu
          menu={{ ...menu, href, target }}
          onClose={() => setMenu(null)}
        />
      )}
    </>
  );
}

/** Pull the raw text out of a rendered <code> node (hljs wraps tokens in
 * spans, so children is a tree, not a string). */
function extractText(node: ReactNode): string {
  if (node == null || typeof node === "boolean") return "";
  if (typeof node === "string" || typeof node === "number") return String(node);
  if (Array.isArray(node)) return node.map(extractText).join("");
  if (isValidElement(node)) return extractText(node.props.children);
  return "";
}

/** shadcn-style code block card: language header + copy button, theme-aware
 * muted surface. Single-line fences render compact with a floating copy. */
function CodeBlock({ children, start, end }: { children?: ReactNode; start?: number; end?: number }) {
  const { t } = useTranslation();
  const { copied, copy } = useCopied();
  const interactive = useContext(InteractiveContext);

  const codeProps = isValidElement(children) ? children.props : undefined;
  const language = /language-([\w+-]+)/.exec(codeProps?.className ?? "")?.[1] ?? null;
  const value = extractText(codeProps?.children).replace(/\n$/, "");

  if (interactive.enabled && language === INTERACTIVE_LANGUAGE) {
    const complete = start !== undefined && end !== undefined && isClosedInteractiveFence(interactive.source.slice(start, end));
    return <Suspense fallback={<p role="status">{t("interactiveAnswer.generating")}</p>}>
      <InteractiveAnswer source={value} complete={complete} streaming={interactive.streaming}
        identity={interactive.identity && start !== undefined ? JSON.stringify([interactive.identity, start]) : undefined} />
    </Suspense>;
  }

  const copyButton = (
    <button
      type="button"
      className="md-codeblock-copy"
      aria-label={copied ? t("common.copied") : t("chat.copy")}
      title={copied ? t("common.copied") : t("chat.copy")}
      onClick={() => copy(value)}
    >
      {copied ? <Check className="size-3.5" aria-hidden /> : <Copy className="size-3.5" aria-hidden />}
    </button>
  );

  if (!value.includes("\n")) {
    return (
      <div className="md-codeblock-single-wrap">
        <div className="md-codeblock-single-actions">{copyButton}</div>
        <pre className="md-codeblock-single">{children}</pre>
      </div>
    );
  }

  return (
    <div className="md-codeblock">
      <div className="md-codeblock-header">
        <span className="md-codeblock-language">{(language ?? "text").toUpperCase()}</span>
        {copyButton}
      </div>
      <pre>{children}</pre>
    </div>
  );
}

export default memo(function Markdown({
  text,
  workspacePath,
  streaming = false,
  interactive = false,
  interactiveIdentity,
  onOpenFile,
  onOpenChat,
}: {
  text: string;
  workspacePath: string;
  streaming?: boolean;
  interactive?: boolean;
  interactiveIdentity?: string;
  onOpenFile?: (path: string) => void;
  onOpenChat?: (href: string) => void;
}) {
  const contributions = useRegistry(markdownRegistry);
  // External rehype plugins may mutate highlighted nodes in place. Avoid
  // sharing cached subtrees with that pipeline so mutations cannot accumulate.
  const cachedHighlight = useMemo(() => createCachedHighlighter(undefined, {
    entries: contributions.some(c => c.rehypePlugins?.length) ? 0 : 32,
    characters: 256_000,
  }), [contributions]);
  // Historical rows need no reveal spans/subscriptions. Once a live row uses
  // them, retain its DOM shape on settle so selection does not jump.
  const [revealEnabled, setRevealEnabled] = useState(streaming);
  if (streaming && !revealEnabled) setRevealEnabled(true);
  // `\[...\]` / `\(...\)` become the `$` delimiters remark-math knows, and
  // nested `$...$` inside box commands (e.g. `\colorbox{yellow}{$x$}`) must
  // not end remark-math's span early; the prepared text feeds both the plan
  // and the renderer so reveal offsets stay aligned with the DOM.
  const mathText = useMemo(() => prepareMathText(text), [text]);
  const interactiveContext = useMemo(() => ({ enabled: interactive, source: mathText, streaming, identity: interactiveIdentity }), [interactive, mathText, streaming, interactiveIdentity]);
  const plan = useMemo(createRevealPlan, [mathText, contributions]);
  // Show already-received text on mount (including virtualizer remounts);
  // smooth only subsequent arrivals, never replay a paragraph from empty.
  const controller = useLiveReveal(plan, streaming);
  // Stable components map: a new reference makes ReactMarkdown discard its
  // HAST tree and re-parse the whole document.
  const hostComponents = useMemo<Components>(
    () => ({
      span: ({ node, className, children, ...rest }) => {
        const start = node?.properties.dataStreamStart;
        // Forward every other prop (style, aria-hidden, ...): KaTeX positions
        // superscripts, fractions and radicals with inline styles like
        // `style="top:-3.06em"` on bare spans — dropping them collapses the
        // whole formula onto the baseline with overlapping glyphs.
        return typeof start === "number" && typeof children === "string"
          ? <RevealText controller={controller} start={start}>{children}</RevealText>
          : <span className={className} {...rest}>{children}</span>;
      },
      img: ({ src, alt }) => <ChatImage src={src ?? ""} alt={alt} workspacePath={workspacePath} />,
      a: ({ href, children, node }) => {
        // A preview button cannot be nested inside a navigable anchor.
        if (node && containsImage(node)) return <span>{children}</span>;
        const url = href ?? "";
        if (isChatLinkUrl(url)) {
          const target = parseChatLink(url);
          if (target) {
            return (
              <ChatLink href={url} target={target}>
                {children}
              </ChatLink>
            );
          }
          return <span>{children}</span>;
        }
        if (isFileLinkUrl(url)) {
          return (
            <FileLink href={url} path={decodeFileLink(url)} workspacePath={workspacePath}>
              {children}
            </FileLink>
          );
        }
        if (/^(https?:|mailto:)/.test(url)) {
          return (
            <a
              href={url}
              onClick={(event) => {
                event.preventDefault();
                event.stopPropagation();
                openExternalUrl(url);
              }}
            >
              {children}
            </a>
          );
        }
        // A relative/absolute link target that is itself a file path.
        if (url && isLinkableFilePath(url)) {
          return (
            <FileLink href={url} path={url} workspacePath={workspacePath}>
              {children}
            </FileLink>
          );
        }
        // Unrecognized or blocked scheme (blanked by urlTransform,
        // in-page "#" which would hit HashRouter, ...): render the label as
        // plain text, never a navigable anchor.
        return <span>{children}</span>;
      },
      code: ({ className, children }) => {
        // Block code (inside <pre>) carries the hljs class — leave it alone.
        if (className) return <code className={className}>{children}</code>;
        const raw = extractText(children);
        const value = raw.trim();
        if (!value || raw.includes("\n")) return <code>{children}</code>;
        if (isChatLinkUrl(value)) {
          const target = parseChatLink(value);
          const normalized = target ? normalizeChatLink(value) : null;
          if (target && normalized) {
            return (
              <ChatLink href={normalized} target={target}>
                <code>{children}</code>
              </ChatLink>
            );
          }
          return <code>{children}</code>;
        }
        if (!isLinkableFilePath(value) && localFileUrlPath(value) === null) return <code>{children}</code>;
        return (
          <FileLink href={toFileLink(value)} path={value} workspacePath={workspacePath}>
            <code>{children}</code>
          </FileLink>
        );
      },
      pre: ({ node, children }) => <CodeBlock start={node?.position?.start.offset} end={node?.position?.end.offset}>{children}</CodeBlock>,
      // GitHub-style alert (`> [!NOTE]` …): the remark plugin stamps the
      // className onto the blockquote; a plain quote keeps the flattened
      // Codex-style flow.
      blockquote: ({ node, children }) => {
        const alertType = isAlertClassName(node?.properties?.className);
        return alertType ? (
          <blockquote className={`md-alert md-alert-${alertType}`}>
            <AlertTitle type={alertType} />
            {children}
          </blockquote>
        ) : (
          <blockquote>{children}</blockquote>
        );
      },
    }),
    [workspacePath, controller],
  );
  // Plugin pipeline contributions (plan §4.2 #5): host defaults first, then
  // each plugin's in registration order. Plugin halves arrive as `unknown[]`
  // — blob bundles can't share the host's unified/react-markdown type
  // identities — so the merged lists are asserted back to ReactMarkdown's
  // prop type once, here at the boundary.
  const remarkPlugins = useMemo(
    () =>
      [
        ...REMARK_PLUGINS,
        ...contributions.flatMap((c) => c.remarkPlugins ?? []),
      ] as PluginListProp,
    [contributions],
  );
  const rehypePlugins = useMemo(
    () =>
      [
        // Math first: a display formula arrives as a code block
        // (`language-math`), and the highlighter below would otherwise try to
        // syntax-highlight the TeX as if it were source code. The dollar
        // restore runs before KaTeX so nested `$...$` reaches the renderer.
        restoreMathDollars,
        rehypeKatex,
        [cachedHighlight, { streaming }],
        ...contributions.flatMap((c) => c.rehypePlugins ?? []),
        ...(revealEnabled ? [plan.plugin] : []),
      ] as PluginListProp,
    [contributions, cachedHighlight, streaming, revealEnabled, plan],
  );
  // Later wins: plugin component overrides may intentionally shadow host
  // keys, and later registrations shadow earlier ones.
  const components = useMemo<Components>(() => {
    let merged = hostComponents;
    for (const contrib of contributions) {
      if (contrib.components) merged = { ...merged, ...contrib.components };
    }
    return merged;
  }, [hostComponents, contributions]);

  return (
    <ChatOpenContext.Provider value={onOpenChat}><FileOpenContext.Provider value={onOpenFile}><InteractiveContext.Provider value={interactiveContext}>
    <div className="prose-chat text-body-regular text-text-primary">
      <ReactMarkdown
        remarkPlugins={remarkPlugins}
        rehypePlugins={rehypePlugins}
        components={components}
        urlTransform={(url, key, node) =>
          // Images are validated by ChatImage before any browser/IPC access.
          key === "src" && node.tagName === "img" ? url :
          // Internal CC GUI chat links resolve in-app, never WebView navigation.
          isChatLinkUrl(url) ? (normalizeChatLink(url) ?? "") :
          // Local file URLs use our file action, never WebView navigation.
          // Preserve URL encoding until resolveFilePath to avoid double decoding.
          /^file:/i.test(url) ? (localFileUrlPath(url) === null ? "" : toFileLink(url)) :
          isFileLinkUrl(url) ||
          /^(https?|mailto):/i.test(url) ||
          url.startsWith("#") ||
          url.startsWith("/") ||
          url.startsWith("./") ||
          url.startsWith("../") ||
          /^[A-Za-z]:[\\/]/.test(url)
            ? url
            : ""
        }
      >
        {mathText}
      </ReactMarkdown>
    </div>
    </InteractiveContext.Provider></FileOpenContext.Provider></ChatOpenContext.Provider>
  );
});
