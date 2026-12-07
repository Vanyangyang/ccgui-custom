import { memo, useMemo, type ComponentType, type SVGProps } from "react";
import { useTranslation } from "react-i18next";
import Brain from "lucide-react/dist/esm/icons/brain";
import Clock from "lucide-react/dist/esm/icons/clock";
import Database from "lucide-react/dist/esm/icons/database";
import Wrench from "lucide-react/dist/esm/icons/wrench";
import Zap from "lucide-react/dist/esm/icons/zap";
import type { Message } from "@/lib/ipc";
import { formatTokens } from "@/utils/format-tokens";
import { buildTurnSummary, type TurnSpeedBreakdown } from "../turn-summary";
import { formatDuration } from "./format-duration";

type Chip = {
  key: string;
  icon?: ComponentType<SVGProps<SVGSVGElement>>;
  text: string;
  tip: string;
};

function formatBreakdownParts(
  breakdown: TurnSpeedBreakdown,
  t: (key: string, options?: Record<string, unknown>) => string,
  codex = false,
): string {
  const parts: string[] = [
    t(codex ? "chat.throughputCodexBreakdownModel" : "chat.throughputBreakdownModel", { value: formatDuration(breakdown.modelMs) ?? "0.0s" }),
  ];
  if (breakdown.toolMs >= 50) {
    parts.push(t("chat.throughputBreakdownTool", { value: formatDuration(breakdown.toolMs) ?? "0.1s" }));
  }
  if (breakdown.waitMs >= 50) {
    parts.push(t("chat.throughputBreakdownWait", { value: formatDuration(breakdown.waitMs) ?? "0.1s" }));
  }
  if (breakdown.startupMs >= 50) {
    parts.push(t("chat.throughputBreakdownStartup", { value: formatDuration(breakdown.startupMs) ?? "0.1s" }));
  }
  parts.push(t("chat.throughputBreakdownWall", { value: formatDuration(breakdown.wallMs) ?? "0.0s" }));
  return parts.join(" · ");
}

/** What the finished reply cost, kept visible under it: total time, first-text
 *  latency, tokens, cache hits, reasoning, tools and model inference speed. Every
 *  figure is something the engine reported or the turn measured; a missing one
 *  is left out instead of being shown as zero. */
export const TurnSummaryBar = memo(function TurnSummaryBar({
  message,
  tools,
  engine,
}: {
  message: Message;
  tools: number;
  engine?: string;
}) {
  const { t } = useTranslation();
  const { usage, durationMs, firstTextMs } = message;
  const chips = useMemo<Chip[]>(() => {
    const summary = buildTurnSummary({ usage, durationMs, firstTextMs }, tools, engine);
    if (!summary) return [];
    const list: Chip[] = [];
    const duration = formatDuration(summary.durationMs);
    if (duration) {
      list.push({ key: "duration", icon: Clock, text: duration, tip: t("chat.turnSummaryDuration") });
    }
    if (summary.firstTextMs !== null) {
      const value = summary.firstTextMs < 1000 ? `${summary.firstTextMs} ms` : formatDuration(summary.firstTextMs);
      list.push({
        key: "firstText",
        text: t("chat.turnSummaryFirstTextValue", { value }),
        tip: t("chat.turnSummaryFirstText"),
      });
    }
    if (summary.input || summary.output) {
      const parts: string[] = [];
      if (summary.input) parts.push(`↑${formatTokens(summary.input)}`);
      if (summary.output) parts.push(`↓${formatTokens(summary.output)}`);
      list.push({
        key: "tokens",
        text: summary.usageComplete ? parts.join(" ") : t("chat.turnSummaryReported", { value: parts.join(" ") }),
        tip: summary.usageComplete ? t("chat.turnSummaryTokens", {
          input: formatTokens(summary.input),
          output: formatTokens(summary.output),
        }) : t("chat.turnSummaryIncomplete"),
      });
    }
    if (summary.cacheHitPercent != null) {
      const percent = summary.cacheHitPercent;
      const value = `${percent}%`;
      const lastRequest = summary.cacheHitScope === "last_request";
      const reported = summary.cacheHitScope === "reported";
      list.push({
        key: "cache",
        icon: Database,
        text: lastRequest ? t("chat.turnSummaryLastRequest", { value })
          : reported ? t("chat.turnSummaryReported", { value }) : value,
        tip: t(lastRequest ? "chat.turnSummaryCacheLastRequest"
          : reported ? "chat.turnSummaryCacheReported" : "chat.turnSummaryCache", { percent }),
      });
    }
    if (summary.reasoning != null) {
      list.push({
        key: "reasoning",
        icon: Brain,
        text: formatTokens(summary.reasoning),
        tip: t("chat.turnSummaryReasoning", { tokens: formatTokens(summary.reasoning) }),
      });
    }
    if (summary.tools > 0) {
      list.push({
        key: "tools",
        icon: Wrench,
        text: String(summary.tools),
        tip: t("chat.turnSummaryTools", { count: summary.tools }),
      });
    }
    if (summary.outputTps != null) {
      const tps = summary.outputTps;
      const codex = engine === "codex";
      let tip = t(codex ? "chat.throughputEndToEndHint" : "chat.turnSummarySpeed");
      if (summary.speedBasis === "model") {
        const breakdown = summary.breakdown && formatBreakdownParts(summary.breakdown, t, codex);
        if (codex) {
          tip = t("chat.throughputCodexAverageHint");
          if (breakdown) tip += ` ${breakdown}`;
        } else {
          tip = breakdown ? t("chat.turnSummaryModelSpeedBreakdown", { breakdown }) : t("chat.turnSummaryModelSpeed");
        }
      }
      list.push({
        key: "speed",
        icon: Zap,
        text: t("chat.turnSummarySpeedValue", { value: tps < 10 ? tps.toFixed(1) : Math.round(tps) }),
        tip,
      });
    }
    return list;
  }, [durationMs, engine, firstTextMs, t, tools, usage]);
  if (chips.length === 0) return null;
  return (
    <div
      role="group"
      aria-label={t("chat.turnSummaryLabel")}
      className="mt-1.5 flex flex-wrap items-center gap-1.5 text-caption-1-regular tabular-nums text-text-tertiary"
    >
      {chips.map(({ key, icon: Icon, text, tip }) => (
        <span
          key={key}
          title={tip}
          className="inline-flex items-center gap-1 rounded-full border border-border-secondary bg-background-secondary-default px-2 py-0.5"
        >
          {Icon && <Icon className="size-3 shrink-0 text-foreground-icon-secondary" aria-hidden />}
          {text}
        </span>
      ))}
    </div>
  );
});
