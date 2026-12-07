import { lazy, memo, Suspense, useCallback, useEffect, useMemo, useRef, useState, type MutableRefObject, type RefObject } from "react";
import { useVirtualizer, type Virtualizer } from "@tanstack/react-virtual";
import { useTranslation } from "react-i18next";
import Copy from "lucide-react/dist/esm/icons/copy";
import Check from "lucide-react/dist/esm/icons/check";
import MessagesSquare from "lucide-react/dist/esm/icons/messages-square";
import CircleAlert from "lucide-react/dist/esm/icons/circle-alert";
import ExternalLink from "lucide-react/dist/esm/icons/external-link";
import RotateCcw from "lucide-react/dist/esm/icons/rotate-ccw";
import { ipc, type Message, type SessionHandoffLineage, type SessionHandoffLink } from "@/lib/ipc";

import type { SessionState } from "../store";
import { useChatStore } from "../store";
import { useScopedSessionKey } from "../split/session-scope";
import { useSplitStore } from "../split/store";
import { desktopTaskMayContinue, localizeRunError } from "../run-error";
import { parseUsage } from "../usage";
import { formatTokens } from "@/utils/format-tokens";
import { cx } from "@/utils/cx";
import { AgentThinking } from "@/components/application/agent-thinking/agent-thinking";
import { useLiveParseInterval, useThrottled } from "@/hooks/use-throttled";
import { useCopied } from "@/hooks/use-copied";
import { MessageImages } from "./MessageImages";
import { ChatImageGalleryProvider } from "./chat-image-gallery";
import { GrantCard } from "./GrantCard";
import { QuestionRecord } from "./QuestionCard";
import { AutoReviewCard } from "./AutoReviewCard";
import { CodexApprovalCard } from "./CodexApprovalCard";
import { PlanReviewCard } from "./PlanReviewCard";
import { MESSAGE_ANCHOR_RAIL_BAND_CLASS, MessageAnchorRail } from "./MessageAnchorRail";
import { createAnchorRowsBuilder } from "./timeline-anchors";
import { buildRows, collectToolKeys, rowKey, type TimelineRow } from "./timeline-rows";
import { TurnSummaryBar } from "./TurnSummaryBar";
import { modelDisplayName } from "@/features/settings/usage-model";
import { supportsIndependentModelEffort } from "@/components/application/ai-chat/model-effort";
import { ProcessDisclosure, type ProcessSearchTarget } from "./ProcessDisclosure";
import { CollapsibleMessage } from "./CollapsibleMessage";
import { useScrollFollow, useTailPin } from "./use-scroll-follow";
import { ScrollControl } from "./ScrollControl";
import { pluginIdFromRegistryKey, timelineRowRegistry, useRegistry } from "@ccgui/plugin-sdk";
import { PluginBoundary } from "@/features/plugins/boundary/PluginBoundary";
import { useAnchorRailScroll } from "./use-anchor-rail-scroll";
import { hasSwarmBoardCue } from "@/features/swarm/store";
import { SwarmMessageBanner } from "@/features/swarm/SwarmMessageBanner";
import { useLoadEarlier } from "./use-load-earlier";
import { stripAgentBlock } from "./agent-block";
import {
  extractLeadingSlashToken,
  readSentSlashActivation,
  resolveMessageSlashActivation,
  splitLeadingSlashActivation,
} from "@/components/application/ai-chat/slash-activation";
import { SlashCommandPill } from "@/components/application/ai-chat/slash-command-pill";
import { useSlashCommandStore } from "@/components/application/ai-chat/slash-commands";
import { internalMessageTitle, parseInternalMessage, type InternalMessageSource } from "./internal-message";
import { supportsInteractiveAnswer } from "@/features/interactive-answer/prompt";
import { registerShortcutHandler } from "@/features/shortcuts/runtime";
import { TimelineSearchBar } from "./TimelineSearchBar";
import { findTimelineMatches, paintSearchHighlights } from "./timeline-search";

/** Lightweight bidirectional `/handoff` lineage strip (predecessor / successors). */
export function HandoffLineageBanner({
  sessionKey: resolvedKey,
  messageCount,
}: {
  sessionKey?: string;
  messageCount: number;
}) {
  const { t } = useTranslation();
  const [lineage, setLineage] = useState<SessionHandoffLineage | null>(null);

  const sessionId = useMemo(() => {
    if (!resolvedKey || resolvedKey.startsWith("new:")) return null;
    const slash = resolvedKey.indexOf("/");
    return slash > 0 ? resolvedKey.slice(slash + 1) : null;
  }, [resolvedKey]);

  useEffect(() => {
    if (!sessionId || typeof ipc.getSessionHandoffLineage !== "function") {
      setLineage(null);
      return;
    }
    let cancelled = false;
    let fetchSeq = 0;
    const fetchLineage = () => {
      const mySeq = ++fetchSeq;
      void ipc
        .getSessionHandoffLineage(sessionId)
        .then((result) => {
          if (!cancelled && mySeq === fetchSeq) setLineage(result ?? null);
        })
        .catch(() => {
          if (!cancelled && mySeq === fetchSeq) setLineage(null);
        });
    };
    fetchLineage();
    const onLineageRecorded = (event: Event) => {
      const detail = (
        event as CustomEvent<{ sourceSessionId?: string; targetSessionId?: string }>
      ).detail;
      if (detail?.sourceSessionId === sessionId || detail?.targetSessionId === sessionId) {
        fetchLineage();
      }
    };
    if (typeof window !== "undefined") {
      window.addEventListener("ccgui:handoff-lineage-recorded", onLineageRecorded);
    }
    return () => {
      cancelled = true;
      if (typeof window !== "undefined") {
        window.removeEventListener("ccgui:handoff-lineage-recorded", onLineageRecorded);
      }
    };
  }, [sessionId, messageCount > 0]);

  if (!lineage || (!lineage.from && (!lineage.to || lineage.to.length === 0))) {
    return null;
  }

  const openLink = async (link: SessionHandoffLink) => {
    const store = useChatStore.getState();
    const targetKey = `${link.engine}/${link.sessionId}`;
    if (store.archivedSessionKeys[targetKey] && typeof ipc.listArchivedSessions === "function") {
      try {
        const archived = await ipc.listArchivedSessions();
        const found = archived?.find(
          (item) => item.engine === link.engine && item.sessionId === link.sessionId,
        );
        if (found) await store.restoreSession(found);
      } catch {
        // Proceed with direct selection if archive list fails.
      }
    }
    void store.selectSession(link.engine, link.sessionId, link.workspacePath);
  };

  return (
    <div
      data-testid="handoff-lineage-banner"
      className="mx-auto mt-2 mb-1 flex max-w-[750px] flex-wrap items-center gap-2 rounded-lg border border-border-button-default bg-background-secondary-default/80 px-2.5 py-1.5 text-caption-1-regular text-text-secondary"
    >
      {lineage.from && (
        <button
          type="button"
          data-testid="handoff-lineage-from-btn"
          onClick={() => void openLink(lineage.from!)}
          className="inline-flex min-w-0 max-w-full cursor-pointer items-center gap-1 rounded-md px-1.5 py-0.5 text-caption-1-medium text-text-primary transition-colors hover:bg-background-primary-hover"
        >
          <span className="truncate">
            {t("chat.handoffLineageFrom", {
              title: lineage.from.title || lineage.from.sessionId.slice(0, 8),
            })}
          </span>
          <span className="shrink-0 font-mono text-caption-2-medium text-text-tertiary">
            {lineage.from.engine}/{lineage.from.sessionId.slice(0, 8)}
          </span>
          <ExternalLink className="size-3 shrink-0 text-text-tertiary" aria-hidden />
        </button>
      )}
      {lineage.to.map((target) => (
        <button
          key={`${target.engine}:${target.sessionId}`}
          type="button"
          data-testid="handoff-lineage-to-btn"
          onClick={() => void openLink(target)}
          className="inline-flex min-w-0 max-w-full cursor-pointer items-center gap-1 rounded-md px-1.5 py-0.5 text-caption-1-medium text-text-primary transition-colors hover:bg-background-primary-hover"
        >
          <span className="truncate">
            {t("chat.handoffLineageTo", {
              title: target.title || target.sessionId.slice(0, 8),
            })}
          </span>
          <span className="shrink-0 font-mono text-caption-2-medium text-text-tertiary">
            {target.engine}/{target.sessionId.slice(0, 8)}
          </span>
          <ExternalLink className="size-3 shrink-0 text-text-tertiary" aria-hidden />
        </button>
      ))}
    </div>
  );
}

function TurnErrorNotice({
  error,
  align,
  retryDisabled,
  onRetry,
  onDismiss,
}: {
  error: string;
  align: "start" | "end";
  retryDisabled?: boolean;
  onRetry?: () => void;
  onDismiss?: () => void;
}) {
  const { t } = useTranslation();
  const displayError = localizeRunError(error, t) ?? error;
  const canRetry = !desktopTaskMayContinue(error) && Boolean(onRetry);
  return (
    <div
      role="alert"
      data-turn-error=""
      className={cx(
        "flex w-fit min-w-0 flex-col gap-2 rounded-xl border border-border-error-default bg-background-tertiary-error px-3 py-2 text-left text-caption-1-regular text-text-error-primary",
        align === "end"
          ? "mt-1.5 ml-auto max-w-[72%] max-md:max-w-[85%]"
          : "mt-2 max-w-[85%]",
      )}
    >
      <div className="flex min-w-0 items-start gap-2">
        <CircleAlert className="mt-0.5 size-3.5 shrink-0" aria-hidden />
        <span className="max-h-32 min-w-0 flex-1 overflow-y-auto overscroll-contain whitespace-pre-wrap [overflow-wrap:anywhere]">
          {displayError}
        </span>
      </div>
      {(canRetry || onDismiss) && (
        <div className="flex flex-wrap items-center gap-2">
          {canRetry && (
            <button
              type="button"
              disabled={retryDisabled}
              onClick={onRetry}
              className="inline-flex cursor-pointer items-center gap-1 rounded-md bg-background-primary-default px-2.5 py-1 text-caption-1-medium text-text-error-primary transition-colors hover:bg-background-tertiary-hover disabled:cursor-not-allowed disabled:opacity-50"
            >
              <RotateCcw className="size-3.5" aria-hidden />
              {t("chat.turnFailedRetry")}
            </button>
          )}
          {onDismiss && (
            <button
              type="button"
              onClick={onDismiss}
              className="inline-flex cursor-pointer items-center rounded-md px-2 py-1 text-caption-1-medium text-text-secondary transition-colors hover:bg-background-tertiary-hover hover:text-text-primary"
            >
              {t("common.close")}
            </button>
          )}
        </div>
      )}
    </div>
  );
}

const TimelineRowView = memo(function TimelineRowView({
  engine,
  sessionIdentity,
  row,
  workspacePath,
  turnLive,
  autoExpand,
  thinkingAutoCollapse,
  seenTools,
  searchTarget,
  messageSearchRequest,
  turnError,
  retryDisabled,
  onRetryTurn,
  onDismissTurnError,
}: {
  engine?: string;
  sessionIdentity?: string;
  row: TimelineRow;
  workspacePath: string;
  /** True only for rows in the currently streaming turn; suppresses its footer. */
  turnLive: boolean;
  /** True on the timeline's last process row: it rides open until a newer
   * one appears, and stays open once the turn settles. */
  autoExpand: boolean;
  /** False keeps a settled thinking row expanded (设置 → 通用 → 行为). */
  thinkingAutoCollapse: boolean;
  seenTools: Set<string>;
  searchTarget?: ProcessSearchTarget;
  messageSearchRequest?: string;
  turnError?: string | null;
  retryDisabled?: boolean;
  onRetryTurn?: () => void;
  onDismissTurnError?: () => void;
}) {
  // Plugin-defined row kinds (plan §4.2 #5) dispatch to the registered
  // renderer before the builtin switch below; builtin kinds never hit this
  // unless a plugin deliberately shadows one.
  const customRenderers = useRegistry(timelineRowRegistry);
  const custom = customRenderers.find((r) => r.kind === row.kind);
  if (custom) {
    const pluginId = pluginIdFromRegistryKey(custom.id);
    const Renderer = custom.component;
    return (
      <PluginBoundary pluginId={pluginId}>
        <Renderer row={row} />
        {turnError && (
          <TurnErrorNotice
            error={turnError}
            align="start"
            retryDisabled={retryDisabled}
            onRetry={onRetryTurn}
            onDismiss={onDismissTurnError}
          />
        )}
      </PluginBoundary>
    );
  }
  // Every process run — thinking, tools, or both — folds into the same
  // collapsed summary line ("思考 N 次 工具调用 M 次 >"); expanding shows
  // the per-step details.
  if (row.kind === "process") {
    return (
      <>
        <ProcessDisclosure
          items={row.items}
          autoExpand={autoExpand}
          turnLive={turnLive}
          thinkingAutoCollapse={thinkingAutoCollapse}
          processId={row.firstSeq}
          seenTools={seenTools}
          searchTarget={searchTarget}
        />
        {turnError && (
          <TurnErrorNotice
            error={turnError}
            align="start"
            retryDisabled={retryDisabled}
            onRetry={onRetryTurn}
            onDismiss={onDismissTurnError}
          />
        )}
      </>
    );
  }
  const errorForUserRow = row.message.role === "user" ? turnError : null;
  const errorAfterMessage = row.message.role !== "user" ? turnError : null;
  return (
    <>
      <MessageRow
        engine={engine}
        sessionIdentity={sessionIdentity}
        message={row.message}
        workspacePath={workspacePath}
        turnFinal={row.turnFinal && !turnLive}
        turnTools={row.turnTools}
        searchRequest={messageSearchRequest}
        turnError={errorForUserRow}
        retryDisabled={errorForUserRow ? retryDisabled : undefined}
        onRetryTurn={errorForUserRow ? onRetryTurn : undefined}
        onDismissTurnError={errorForUserRow ? onDismissTurnError : undefined}
      />
      {errorAfterMessage && (
        <TurnErrorNotice
          error={errorAfterMessage}
          align="start"
          retryDisabled={retryDisabled}
          onRetry={onRetryTurn}
          onDismiss={onDismissTurnError}
        />
      )}
    </>
  );
});

const LazyMarkdown = lazy(() => import("./Markdown"));

/** Markdown body; the react-markdown/highlight stack loads in a lazy chunk. */
function Markdown({ text, workspacePath, streaming, interactive, interactiveIdentity }: {
  text: string;
  workspacePath: string;
  streaming?: boolean;
  interactive?: boolean;
  interactiveIdentity?: string;
}) {
  const { t } = useTranslation();
  return (
    <Suspense
      fallback={
        <div className="prose-chat text-body-regular whitespace-pre-wrap text-text-primary">
          {text.replace(/data:image\/[^\s)]+/gi, t("chat.imageName"))}
        </div>
      }
    >
      <LazyMarkdown text={text} workspacePath={workspacePath} streaming={streaming} interactive={interactive} interactiveIdentity={interactiveIdentity} />
    </Suspense>
  );
}

/** Format a message timestamp: HH:mm today, MM-dd HH:mm this year, full date
 * beyond. ts is RFC3339 (claude/pi) or epoch millis as a string (kimi/dsh). */
function formatMessageTime(ts: string | null | undefined): string | null {
  if (!ts) return null;
  const ms = /^\d+$/.test(ts) ? Number(ts) : Date.parse(ts);
  if (!Number.isFinite(ms)) return null;
  const d = new Date(ms);
  const now = new Date();
  const pad = (n: number) => String(n).padStart(2, "0");
  const hm = `${pad(d.getHours())}:${pad(d.getMinutes())}`;
  if (d.toDateString() === now.toDateString()) return hm;
  if (d.getFullYear() === now.getFullYear())
    return `${pad(d.getMonth() + 1)}-${pad(d.getDate())} ${hm}`;
  return `${d.getFullYear()}-${pad(d.getMonth() + 1)}-${pad(d.getDate())} ${hm}`;
}

/** Compact usage for the live reply, including cache reads/writes in input. */
function formatUsage(usage: unknown): string | null {
  const u = parseUsage(usage);
  if (!u) return null;
  const input = u.input + u.cacheRead + u.cacheWrite;
  if (!input && !u.output) return null;
  const parts: string[] = [];
  if (input) parts.push(`↑${formatTokens(input)}`);
  if (u.output) parts.push(`↓${formatTokens(u.output)}`);
  return parts.join(" ");
}

/** Passive per-message facts, revealed on message hover: time · model · effort.
 *  Duration and token usage live in the always-visible TurnSummaryBar. */
function MessageMeta({ message, engine }: { message: Message; engine?: string }) {
  const { t } = useTranslation();
  const effortText = useMemo(() => {
    if (!message.effort) return null;
    if (message.model && !supportsIndependentModelEffort(engine ?? "agy", message.model)) return null;
    const key = `chat.effort${message.effort.charAt(0).toUpperCase() + message.effort.slice(1).toLowerCase()}`;
    const translated = t(key);
    const effortVal = translated && translated !== key ? translated : message.effort;
    return t("chat.metaEffort", { effort: effortVal });
  }, [engine, message.effort, message.model, t]);

  const modelFormatted = useMemo(() => {
    return message.model
      ? t("chat.metaModel", { model: modelDisplayName(message.model) })
      : null;
  }, [message.model, t]);

  const parts = [
    formatMessageTime(message.ts),
    modelFormatted,
    effortText,
  ].filter((p): p is string => Boolean(p));
  if (parts.length === 0) return null;
  return (
    <span className="text-caption-1-regular tabular-nums text-text-tertiary opacity-0 transition-opacity duration-150 group-hover:opacity-100">
      {parts.join(" · ")}
    </span>
  );
}

/** Assistant message hover actions (copy). */
function MessageActions({ text }: { text: string }) {
  const { t } = useTranslation();
  const { copied, copy } = useCopied();
  const iconBtn =
    "flex size-6 cursor-pointer items-center justify-center rounded-md text-foreground-icon-secondary transition-colors hover:bg-background-tertiary-hover hover:text-foreground-icon-primary";
  return (
    <div className="flex items-center gap-0.5 opacity-0 transition-opacity duration-150 group-hover:opacity-100">
      <button
        type="button"
        aria-label={t("chat.copy")}
        onClick={() => copy(text)}
        className={iconBtn}
      >
        {copied ? (
          <Check className="size-3.5 text-lime-500" aria-hidden />
        ) : (
          <Copy className="size-3.5" aria-hidden />
        )}
      </button>
    </div>
  );
}

/** Copy affordance for a user bubble: icon only, no chrome, in a footer row
 *  under the bubble's bottom-right corner. A side-slot button vertically
 *  centers against the bubble, so long messages push it far from the text
 *  it copies; a footer stays put regardless of bubble height. Mirrors the
 *  assistant row's hover-reveal so a settled conversation stays clean, and
 *  stays reachable by keyboard. */
function UserMessageCopy({ text }: { text: string }) {
  const { t } = useTranslation();
  const { copied, copy } = useCopied();
  if (!text.trim()) return null;
  return (
    <button
      type="button"
      aria-label={t("chat.copy")}
      title={t("chat.copy")}
      onClick={() => copy(text)}
      className="flex size-6 cursor-pointer items-center justify-center rounded-md bg-transparent text-foreground-icon-secondary opacity-0 transition-opacity duration-150 group-hover:opacity-100 focus-visible:opacity-100 hover:bg-background-tertiary-hover hover:text-foreground-icon-primary"
    >
      {copied ? (
        <Check className="size-3.5 text-lime-500" aria-hidden />
      ) : (
        <Copy className="size-3.5" aria-hidden />
      )}
    </button>
  );
}

/** User bubble. The agent block sendPrompt appended stays in history (the
 *  CLI transcript owns it), but the bubble strips it and carries the agent
 *  identity as a small badge above, mirroring the meta row's caption type. */
function UserMessageRow({
  engine,
  message,
  workspacePath,
  searchRequest,
  turnError,
  retryDisabled,
  onRetryTurn,
  onDismissTurnError,
}: {
  engine?: string;
  message: Message;
  workspacePath: string;
  searchRequest?: string;
  turnError?: string | null;
  retryDisabled?: boolean;
  onRetryTurn?: () => void;
  onDismissTurnError?: () => void;
}) {
  const { t } = useTranslation();
  const stripped = useMemo(() => stripAgentBlock(message.text), [message.text]);
  const internal = useMemo(() => message.internalSource ? { source: message.internalSource, text: stripped.text }
    : parseInternalMessage(stripped.text), [message.internalSource, stripped.text]);
  const needsSlashCatalog = useMemo(() => {
    if (internal) return false;
    if (!extractLeadingSlashToken(stripped.text)) return false;
    if (message.slashActivation !== undefined) return false;
    return (
      readSentSlashActivation(engine, workspacePath, stripped.text) === undefined
    );
  }, [internal, stripped.text, message.slashActivation, engine, workspacePath]);
  const slashCatalog = useSlashCommandStore((s) =>
    needsSlashCatalog && workspacePath ? s.byRoot[workspacePath] : undefined,
  );
  useEffect(() => {
    if (needsSlashCatalog && workspacePath) {
      useSlashCommandStore.getState().ensure(workspacePath);
    }
  }, [needsSlashCatalog, workspacePath]);
  const slashSplit = useMemo(() => {
    if (internal) return null;
    const activation = resolveMessageSlashActivation({
      message,
      strippedText: stripped.text,
      workspacePath,
      engine,
      catalog: slashCatalog,
    });
    return splitLeadingSlashActivation(stripped.text, activation);
  }, [internal, message, stripped.text, workspacePath, engine, slashCatalog]);

  if (internal) return <InternalMessageRow source={internal.source} text={internal.text} message={message} workspacePath={workspacePath}
    agentName={stripped.agentName} agentIcon={stripped.agentIcon}
    searchRequest={searchRequest} turnError={turnError} retryDisabled={retryDisabled} onRetryTurn={onRetryTurn} onDismissTurnError={onDismissTurnError} />;
  return (
    <div className="group -mr-1.5 ml-auto flex w-full min-w-0 flex-col items-end">
      {stripped.agentName && (
        <span
          aria-label={t("chat.agentBadge", { name: stripped.agentName })}
          className="mb-1 flex items-center gap-1 text-caption-1-regular text-text-tertiary"
        >
          {stripped.agentIcon && <span aria-hidden>{stripped.agentIcon}</span>}
          {stripped.agentName}
        </span>
      )}
      <div className="flex w-fit min-w-0 max-w-[72%] flex-col rounded-2xl bg-bubble-user bg-[image:var(--gradient-bubble-user)] px-3.5 py-2.5 text-left text-body-regular whitespace-pre-wrap [overflow-wrap:anywhere] text-bubble-user-foreground [box-shadow:var(--shadow-bubble-user)] max-md:max-w-[85%]">
        <CollapsibleMessage searchRequest={searchRequest}>
          {message.images && message.images.length > 0 && (
            <MessageImages images={message.images} workspacePath={workspacePath} />
          )}
          {slashSplit ? (
            <>
              <SlashCommandPill
                activation={slashSplit.activation}
                tokenText={slashSplit.tokenText}
                surface="bubble"
              />
              {slashSplit.restText}
            </>
          ) : (
            stripped.text
          )}
        </CollapsibleMessage>
      </div>
      {turnError && (
        <TurnErrorNotice
          error={turnError}
          align="end"
          retryDisabled={retryDisabled}
          onRetry={onRetryTurn}
          onDismiss={onDismissTurnError}
        />
      )}
      <UserMessageCopy text={stripped.text} />
    </div>
  );
}

function InternalMessageRow({ source, text, message, workspacePath, agentName, agentIcon, searchRequest, turnError, retryDisabled, onRetryTurn, onDismissTurnError }: {
  source: InternalMessageSource;
  text: string;
  message: Message;
  workspacePath: string;
  agentName?: string;
  agentIcon?: string;
  searchRequest?: string;
  turnError?: string | null;
  retryDisabled?: boolean;
  onRetryTurn?: () => void;
  onDismissTurnError?: () => void;
}) {
  const { t } = useTranslation();
  const sessions = useChatStore(state => state.sessions);
  const title = useMemo(() => internalMessageTitle(source, sessions), [source, sessions]);
  const label = t("chat.internalMessageFrom", { title });
  return (
    <div data-internal-message className="group flex w-full min-w-0 flex-col items-start">
      <span title={`${label}\n${source.engine} · ${source.sessionId}${source.workspacePath ? `\n${source.workspacePath}` : ""}`} className="mb-1 flex max-w-full min-w-0 items-center gap-1.5 text-caption-1-medium text-text-secondary">
        <MessagesSquare className="size-3.5 shrink-0" aria-hidden />
        <span className="truncate">{label}</span>
      </span>
      {agentName && <span aria-label={t("chat.agentBadge", { name: agentName })} className="mb-1 flex items-center gap-1 text-caption-1-regular text-text-tertiary">
        {agentIcon && <span aria-hidden>{agentIcon}</span>}
        {agentName}
      </span>}
      <div className="flex w-fit min-w-0 max-w-full flex-col rounded-xl border border-border-secondary bg-background-secondary-default px-3.5 py-2.5 text-left text-body-regular whitespace-pre-wrap [overflow-wrap:anywhere] text-text-primary">
        <CollapsibleMessage tone="neutral" searchRequest={searchRequest}>
          {message.images && message.images.length > 0 && <MessageImages images={message.images} workspacePath={workspacePath} />}
          {text}
        </CollapsibleMessage>
      </div>
      {turnError && (
        <TurnErrorNotice
          error={turnError}
          align="start"
          retryDisabled={retryDisabled}
          onRetry={onRetryTurn}
          onDismiss={onDismissTurnError}
        />
      )}
      <UserMessageCopy text={text} />
    </div>
  );
}

export const MessageRow = memo(function MessageRow({
  engine,
  sessionIdentity,
  message,
  workspacePath,
  turnFinal,
  turnTools,
  searchRequest,
  turnError,
  retryDisabled,
  onRetryTurn,
  onDismissTurnError,
}: {
  engine?: string;
  sessionIdentity?: string;
  message: Message;
  workspacePath: string;
  turnFinal: boolean;
  /** Tool calls in the turn this reply closes (turnFinal rows only). */
  turnTools?: number;
  searchRequest?: string;
  turnError?: string | null;
  retryDisabled?: boolean;
  onRetryTurn?: () => void;
  onDismissTurnError?: () => void;
}) {
  // A live row's text grows per store flush; a full markdown reparse per
  // flush scales linearly with reply length (~30ms at 32KB) and starves the
  // main thread, so the parse is throttled — and backed off further when the
  // previous commit overran the frame budget (fast streams need the frames
  // for the reveal more than they need an extra parse).
  const parseMs = useLiveParseInterval(message.live === true, message.text.length);
  const text = useThrottled(message.text, parseMs);
  if (message.role === "grant") {
    // Permission-denial card: actionable directory grant, not a chat bubble.
    return <GrantCard message={message} />;
  }
  if (message.role === "question") {
    // The interaction lives in the dock above the composer; the timeline
    // keeps only the placeholder / settled history row.
    return message.question?.codexApproval ? <CodexApprovalCard message={message} record /> : <QuestionRecord message={message} />;
  }
  if (message.role === "auto_review") return <AutoReviewCard message={message} />;
  if (message.role === "plan_review") {
    // Plan preview & approval card: one row per planId+revision; the
    // decision actions live in the dock, settled rows stay as history.
    return <PlanReviewCard message={message} workspacePath={workspacePath} />;
  }
  if (message.role === "user") {
    return (
      <UserMessageRow
        engine={engine}
        message={message}
        workspacePath={workspacePath}
        searchRequest={searchRequest}
        turnError={turnError}
        retryDisabled={retryDisabled}
        onRetryTurn={onRetryTurn}
        onDismissTurnError={onDismissTurnError}
      />
    );
  }
  const showSwarmBanner = engine === "agy" && hasSwarmBoardCue(message.text);
  const swarmSessionId =
    showSwarmBanner && sessionIdentity?.startsWith("agy/")
      ? sessionIdentity.slice(4)
      : null;
  return (
    <div className="group flex flex-col text-left">
      {message.images && message.images.length > 0 && <MessageImages images={message.images} workspacePath={workspacePath} />}
      <Markdown text={text} workspacePath={workspacePath} streaming={message.live} interactive={supportsInteractiveAnswer(engine)}
        interactiveIdentity={sessionIdentity ? JSON.stringify([sessionIdentity, message.seq]) : undefined} />
      {showSwarmBanner && (
        <SwarmMessageBanner
          sessionId={swarmSessionId}
          workspacePath={workspacePath}
        />
      )}
      {turnFinal && (
        <div className="mt-1 flex items-center gap-2">
          <MessageActions text={message.text} />
          <MessageMeta message={message} engine={engine} />
        </div>
      )}
      {turnFinal && <TurnSummaryBar message={message} tools={turnTools ?? 0} engine={engine} />}
    </div>
  );
});

/** 对话内搜索（⌘F / Ctrl+F）：匹配走数据层（全量行，含未挂载的），
 * 高亮走 DOM（Custom Highlight API，仅已挂载行），互不改渲染管线。 */
function useTimelineSearch({
  rows,
  scrollRef,
  virtualizer,
  atBottomRef,
  userPausedRef,
}: {
  rows: TimelineRow[];
  scrollRef: RefObject<HTMLDivElement | null>;
  virtualizer: Virtualizer<HTMLDivElement, Element>;
  atBottomRef: MutableRefObject<boolean>;
  userPausedRef: MutableRefObject<boolean>;
}) {
  const [searchOpen, setSearchOpen] = useState(false);
  const [searchQuery, setSearchQuery] = useState("");
  const [searchCursor, setSearchCursor] = useState(0);
  const [searchRevision, setSearchRevision] = useState(0);
  const searchInputRef = useRef<HTMLInputElement | null>(null);
  const revealRef = useRef<{ key: string; stage: "pending" | "row" | "text" } | null>(null);
  useEffect(
    () =>
      registerShortcutHandler("chatSearch", () => {
        const { root, focusedPaneId } = useSplitStore.getState();
        const pane = scrollRef.current?.closest<HTMLElement>("[data-split-pane]");
        if (root && pane && pane.dataset.splitPane !== focusedPaneId) return;
        setSearchOpen((open) => !open);
      }),
    [scrollRef],
  );
  useEffect(() => {
    if (!searchOpen) return;
    const frame = requestAnimationFrame(() => {
      searchInputRef.current?.focus();
      searchInputRef.current?.select();
    });
    return () => cancelAnimationFrame(frame);
  }, [searchOpen]);
  const searchMatches = useMemo(
    () => (searchOpen ? findTimelineMatches(rows, searchQuery) : []),
    [searchOpen, rows, searchQuery],
  );
  // 流式追加可能让命中总数变化；光标只钳位不重置，保留用户的浏览位置。
  const safeCursor =
    searchMatches.length > 0
      ? Math.min(searchCursor, searchMatches.length - 1)
      : 0;
  const currentMatch = searchMatches[safeCursor];
  const currentSearchRow = currentMatch?.rowIndex ?? null;
  const currentSearchItem = currentMatch?.itemIndex;
  const currentSearchOccurrence = currentMatch?.occurrence;
  const currentSearchCount = currentMatch?.occurrenceCount;
  const searchRequestKey = currentSearchRow === null ? undefined
    : JSON.stringify([searchRevision, currentSearchRow, currentSearchItem, currentSearchOccurrence]);
  const processSearchTarget = useMemo<ProcessSearchTarget | undefined>(
    () => currentSearchItem !== undefined && searchRequestKey !== undefined
      ? { itemIndex: currentSearchItem, requestKey: searchRequestKey }
      : undefined,
    [currentSearchItem, searchRequestKey],
  );
  const handleSearchQuery = (value: string) => {
    setSearchQuery(value);
    setSearchCursor(0);
    setSearchRevision((value) => value + 1);
  };
  const gotoNextMatch = () => {
    setSearchRevision((value) => value + 1);
    if (searchMatches.length > 0)
      setSearchCursor((safeCursor + 1) % searchMatches.length);
  };
  const gotoPrevMatch = () => {
    setSearchRevision((value) => value + 1);
    if (searchMatches.length > 0)
      setSearchCursor(
        (safeCursor - 1 + searchMatches.length) % searchMatches.length,
      );
  };
  useEffect(() => {
    const el = scrollRef.current;
    if (!el || currentSearchRow === null || currentSearchOccurrence === undefined || currentSearchCount === undefined || searchRequestKey === undefined) {
      revealRef.current = null;
      return;
    }
    if (revealRef.current?.key !== searchRequestKey) {
      revealRef.current = { key: searchRequestKey, stage: "pending" };
      // Pause streaming follow and mount the row before looking for the range.
      userPausedRef.current = true;
      atBottomRef.current = false;
      if (!el.querySelector(`:scope > [data-virtual-inner] > [data-index="${currentSearchRow}"]`)) {
        // The sentinel / load-earlier button precede the virtualized rows.
        virtualizer.scrollToIndex(currentSearchRow, { align: "center" });
      }
    }
    const reveal = revealRef.current;
    let raf = 0;
    let clear: (() => void) | undefined;
    const paint = () => {
      clear?.();
      const { activeRange, fallback, clear: removeRanges } = paintSearchHighlights(el, searchQuery, {
        rowIndex: currentSearchRow,
        itemIndex: currentSearchItem,
        occurrence: currentSearchOccurrence,
        occurrenceCount: currentSearchCount,
      });
      clear = removeRanges;
      if (reveal.stage === "text" || !fallback || el.clientHeight === 0) return;
      const rect = activeRange && Array.from(activeRange.getClientRects()).find(({ width, height }) => width > 0 && height > 0);
      if (!rect && reveal.stage !== "pending") return;
      const target = rect ?? fallback.getBoundingClientRect();
      const viewport = el.getBoundingClientRect();
      if (rect && activeRange) {
        const code = activeRange.startContainer.parentElement?.closest("pre");
        if (code && code.scrollWidth > code.clientWidth) {
          const bounds = code.getBoundingClientRect();
          if (rect.left < bounds.left || rect.right > bounds.right) {
            code.scrollLeft += rect.left - bounds.left - code.clientWidth / 4;
          }
        }
      }
      const targetCenter = target.top + (rect ? rect.height / 2 : Math.min(20, target.height / 2));
      virtualizer.scrollToOffset(el.scrollTop + targetCenter - viewport.top - el.clientHeight / 2);
      reveal.stage = rect ? "text" : "row";
    };
    // Mounting, expanded process pages and lazy Markdown can all change the
    // available ranges. Repaint without pulling the viewport back after a jump.
    const schedulePaint = () => {
      cancelAnimationFrame(raf);
      raf = requestAnimationFrame(paint);
    };
    schedulePaint();
    const observer = new MutationObserver(schedulePaint);
    observer.observe(el, {
      childList: true,
      subtree: true,
      characterData: true,
      attributeFilter: ["hidden", "aria-hidden"],
    });
    return () => {
      cancelAnimationFrame(raf);
      observer.disconnect();
      clear?.();
    };
  }, [atBottomRef, currentSearchCount, currentSearchItem, currentSearchOccurrence, currentSearchRow, scrollRef, searchQuery, searchRequestKey, userPausedRef, virtualizer]);
  return {
    searchOpen,
    setSearchOpen,
    searchQuery,
    handleSearchQuery,
    safeCursor,
    matchCount: searchMatches.length,
    currentSearchRow,
    searchRequestKey,
    processSearchTarget,
    gotoNextMatch,
    gotoPrevMatch,
    searchInputRef,
  };
}

export const MessageTimeline = memo(function MessageTimeline({
  engine,
  sessionIdentity,
  session,
  streaming,
  onLoadEarlier,
  workspacePath,
}: {
  engine?: string;
  sessionIdentity?: string;
  session: SessionState;
  streaming: boolean;
  onLoadEarlier: () => void;
  workspacePath: string;
}) {

  const { t } = useTranslation();
  const thinkingAutoCollapse = useChatStore((s) => s.thinkingAutoCollapse);
  const resendLastUser = useChatStore((s) => s.resendLastUser);
  const dismissTurnError = useChatStore((s) => s.dismissTurnError);
  const scopedSessionKey = useScopedSessionKey();
  const resolvedSessionKey = sessionIdentity || scopedSessionKey || "";
  const handleRetryTurn = useCallback(() => {
    if (resolvedSessionKey) void resendLastUser(resolvedSessionKey);
  }, [resendLastUser, resolvedSessionKey]);
  const handleDismissTurnError = useCallback(() => {
    if (resolvedSessionKey) dismissTurnError(resolvedSessionKey);
  }, [dismissTurnError, resolvedSessionKey]);
  const scrollRef = useRef<HTMLDivElement | null>(null);
  const items = session.messages;
  const rows = useMemo(() => buildRows(items), [items]);
  const failedTurnRowIndex = useMemo(() => {
    if (streaming || !session.failedTurn) return -1;
    const targetSeq = session.failedTurn.userSeq;
    const userIdx = rows.findIndex(
      (row) => row.kind === "msg" && row.message.role === "user" && row.message.seq === targetSeq,
    );
    if (userIdx < 0) return -1;
    let endIdx = userIdx;
    for (let i = userIdx + 1; i < rows.length; i++) {
      const row = rows[i];
      if (row.kind === "msg" && row.message.role === "user" && !row.message.steer) break;
      endIdx = i;
    }
    return endIdx;
  }, [rows, session.failedTurn, streaming]);
  // Match buildRows' turn boundaries: steering prompts continue the same
  // turn. Starting a new turn must not hide earlier replies' settled facts.
  const currentTurnStart = useMemo(() => {
    for (let i = rows.length - 1; i >= 0; i--) {
      const row = rows[i];
      if (row.kind === "msg" && row.message.role === "user" && !row.message.steer) return i;
    }
    return 0;
  }, [rows]);
  // Anchor rail: one dash per user message (reference: messageAnchors).
  const buildAnchorRows = useMemo(createAnchorRowsBuilder, []);
  const anchors = useMemo(() => buildAnchorRows(rows), [buildAnchorRows, rows]);
  // Per-timeline, not a module singleton: ChatConversation remounts this
  // with key={sessionKey}, so a tab switch gets a fresh set. Prime from
  // the first snapshot that already has rows so history / tab-open does
  // not replay height 0→auto. Do not lock an empty set — loading failure
  // and load-earlier both flip `session.loading`, and an empty new chat
  // must still animate the first live tools.
  const [seenTools] = useState(() => new Set<string>());
  const [primed, setPrimed] = useState(false);
  if (!primed && rows.length > 0) {
    for (const key of collectToolKeys(rows)) seenTools.add(key);
    setPrimed(true);
  }
  // Key of the last process row — the one that stays expanded by default.
  const lastProcessKey = useMemo(() => {
    for (let i = rows.length - 1; i >= 0; i--) {
      if (rows[i].kind === "process") return rowKey(rows[i]);
    }
    return null;
  }, [rows]);
  // Live stream rows are ordinary rows that grow in place; the only extra
  // tail item is the turn-status indicator below them.
  // The tail indicator stays mounted AND visible for the whole turn — a
  // constant status anchor below the growing rows. Hiding it while content
  // grew made every idle ↔ growing transition read as disconnect/reconnect:
  // the status line kept popping in and out at each tool call and pause.
  // Only the current turn's footer waits for settlement: mid-turn segments
  // (kimi multi-message replies) are not the final word. Earlier turns keep
  // their copy actions, metadata and summaries visible while this one runs.
  const count = rows.length + (streaming ? 1 : 0);

  const virtualizer = useVirtualizer({
    count,
    getScrollElement: () => scrollRef.current,
    estimateSize: () => 72,
    overscan: 8,
    getItemKey: (index) =>
      index < rows.length ? rowKey(rows[index]) : "streaming-tail",
  });

  const { atBottomRef, userPausedRef, isFollowing, scrollToBottom, scrollToEdge } = useScrollFollow({ scrollRef });
  const {
    searchOpen,
    setSearchOpen,
    searchQuery,
    handleSearchQuery,
    safeCursor,
    matchCount,
    currentSearchRow,
    searchRequestKey,
    processSearchTarget,
    gotoNextMatch,
    gotoPrevMatch,
    searchInputRef,
  } = useTimelineSearch({ rows, scrollRef, virtualizer, atBottomRef, userPausedRef });
  const { activeAnchorId, handleScrollToAnchor } = useAnchorRailScroll({
    scrollRef,
    anchors,
    virtualizer,
    rowCount: rows.length,
    atBottomRef,
    userPausedRef,
  });
  useTailPin({ scrollRef, count, items, streaming, isFollowing, scrollToBottom });
  useLoadEarlier({
    scrollRef,
    virtualizer,
    rows,
    itemCount: items.length,
    nextBefore: session.nextBefore,
    onLoadEarlier,
  });

  // A turn handed to Codex Desktop runs with Desktop's own settings.
  const handoff = session.handoff ?? null;
  const stopping = session.interruptRequestedAt != null;

  const activeModel = useMemo(() => {
    if (handoff) return handoff.model;
    if (session.activeModel) return session.activeModel;
    for (let i = items.length - 1; i >= 0; i--) {
      if (items[i].model) return items[i].model;
    }
    return null;
  }, [handoff, session.activeModel, items]);

  const activeEffort = useMemo(() => {
    if (handoff) return handoff.effort;
    if (activeModel && !supportsIndependentModelEffort(engine ?? "agy", activeModel)) return null;
    if (session.activeEffort) return session.activeEffort;
    for (let i = items.length - 1; i >= 0; i--) {
      if (items[i].model && !supportsIndependentModelEffort(engine ?? "agy", items[i].model!)) return null;
      if (items[i].effort) return items[i].effort;
    }
    return null;
  }, [activeModel, engine, handoff, session.activeEffort, items]);

  const activeModelFormatted = useMemo(() => {
    return activeModel
      ? t("chat.metaModel", { model: modelDisplayName(activeModel) })
      : null;
  }, [activeModel, t]);

  const activeEffortFormatted = useMemo(() => {
    if (!activeEffort) return null;
    const key = `chat.effort${activeEffort.charAt(0).toUpperCase() + activeEffort.slice(1).toLowerCase()}`;
    const translated = t(key);
    const effortVal = translated && translated !== key ? translated : activeEffort;
    return t("chat.metaEffort", { effort: effortVal });
  }, [activeEffort, t]);

  // Tokens the reply in flight has spent, in the same "↑in ↓out" shape the
  // settled rows use. `turnUsage` is the run's reports summed (omp per
  // message, codex token_count); engines that report only at the end have
  // nothing until they do. Nothing is estimated from streamed text, so the
  // number is always real.
  const liveUsage = useMemo(
    () => formatUsage(session.turnUsage ?? session.usage),
    [session.turnUsage, session.usage],
  );

  return (
    // Chat image previews step through every image in this conversation.
    <ChatImageGalleryProvider messages={items} workspacePath={workspacePath}>
    <div className="relative flex min-h-0 flex-1 flex-col">
      <MessageAnchorRail
        activeAnchorId={activeAnchorId}
        anchors={anchors}
        navigationLabel={t("chat.anchorNavigation")}
        getFallbackTitle={(index) => t("chat.anchorUserTitle", { index: index + 1 })}
        onScrollToAnchor={handleScrollToAnchor}
      />
      <ScrollControl scrollRef={scrollRef} onJump={scrollToEdge} />
      {searchOpen && (
        <TimelineSearchBar
          query={searchQuery}
          onQueryChange={handleSearchQuery}
          current={safeCursor}
          total={matchCount}
          onPrev={gotoPrevMatch}
          onNext={gotoNextMatch}
          onClose={() => setSearchOpen(false)}
          inputRef={searchInputRef}
        />
      )}
      {/* The rail is absolutely positioned, so its band must be reserved here or
          a narrow window slides the centered column under the dashes. Only when
          the rail actually renders (anchors present) — otherwise the padding
          would be lopsided for no reason. */}
      <div
        ref={scrollRef}
        className={cx(
          "min-h-0 flex-1 overflow-y-auto overflow-x-hidden px-4",
          searchOpen && "mt-11",
          anchors.length > 0 && MESSAGE_ANCHOR_RAIL_BAND_CLASS,
        )}
      >
        <div data-sentinel className="h-px" />
        <HandoffLineageBanner sessionKey={resolvedSessionKey} messageCount={items.length} />
        {session.nextBefore && (
          <button
            type="button"
            onClick={onLoadEarlier}
            className="mx-auto my-2 block rounded-full bg-background-tertiary-default px-3 py-1 text-caption-1-medium text-text-secondary hover:bg-background-secondary-hover"
          >
            {t("chat.loadEarlier")}
          </button>
        )}
        <div
          data-virtual-inner
          style={{ height: virtualizer.getTotalSize(), position: "relative" }}
          className="mx-auto max-w-[750px]"
        >
          {virtualizer.getVirtualItems().map((item) => {
            const isTail = item.index >= rows.length;
            return (
              <div
                key={item.key}
                data-index={item.index}
                data-timeline-search-current={item.index === currentSearchRow ? "" : undefined}
                ref={virtualizer.measureElement}
                style={{
                  position: "absolute",
                  top: 0,
                  left: 0,
                  width: "100%",
                  transform: `translateY(${item.start}px)`,
                }}
                className="py-2"
              >
                {isTail ? (
                  <AgentThinking
                    variant="wave"
                    label={
                      stopping
                        ? t("chat.stopping")
                        : handoff
                          ? t(`chat.handoff.${handoff.stage}`)
                          : session.compaction
                            ? t("chat.compactingContext")
                            : session.nativeActivity === "waiting"
                              ? t("chat.nativeWaiting")
                              : session.nativeActivity === "requires_action"
                                ? t("chat.nativeRequiresAction")
                                : t("chat.thinking")
                    }
                    attention={
                      handoff?.stage === "approval" || handoff?.stage === "input"
                        ? t("chat.handoff.attention")
                        : stopping
                          ? t("chat.stoppingAttention")
                          : null
                    }
                    className="py-2"
                    startedAt={session.turnStartedAt ?? undefined}
                    durationFormatter={(d) => t("chat.metaDuration", { duration: d })}
                    model={activeModelFormatted}
                    effort={activeEffortFormatted}
                    usage={liveUsage}
                    retry={
                      session.retry
                        ? session.retry.max > 0
                          ? t("chat.retrying", {
                              attempt: session.retry.attempt,
                              max: session.retry.max,
                            })
                          : t("chat.retryingNoMax", { attempt: session.retry.attempt })
                        : null
                    }
                    retryDetail={session.retry?.message || null}
                  />
                ) : (
                  <TimelineRowView
                    engine={engine}
                    sessionIdentity={sessionIdentity}
                    row={rows[item.index]}
                    workspacePath={workspacePath}
                    turnLive={streaming && item.index >= currentTurnStart}
                    autoExpand={
                      rowKey(rows[item.index]) === lastProcessKey ||
                      item.index === currentSearchRow
                    }
                    thinkingAutoCollapse={thinkingAutoCollapse}
                    seenTools={seenTools}
                    searchTarget={item.index === currentSearchRow ? processSearchTarget : undefined}
                    messageSearchRequest={!processSearchTarget && item.index === currentSearchRow ? searchRequestKey : undefined}
                    turnError={
                      item.index === failedTurnRowIndex && !streaming
                        ? (session.failedTurn?.error ?? null)
                        : undefined
                    }
                    retryDisabled={item.index === failedTurnRowIndex ? streaming : undefined}
                    onRetryTurn={
                      item.index === failedTurnRowIndex && resolvedSessionKey
                        ? handleRetryTurn
                        : undefined
                    }
                    onDismissTurnError={
                      item.index === failedTurnRowIndex && resolvedSessionKey
                        ? handleDismissTurnError
                        : undefined
                    }
                  />
                )}
              </div>
            );
          })}
        </div>
      </div>
    </div>
    </ChatImageGalleryProvider>
  );
});
