import { memo } from "react";
import { useTranslation } from "react-i18next";
import Sparkles from "lucide-react/dist/esm/icons/sparkles";
import Terminal from "lucide-react/dist/esm/icons/terminal";
import Zap from "lucide-react/dist/esm/icons/zap";
import { cx } from "@/utils/cx";
import type { SlashActivation } from "./slash-activation";

export interface SlashCommandPillProps {
  activation: SlashActivation;
  /** Exact leading token from the message text (e.g. "/swarm"). Keeping the
   *  visible text identical to the raw prompt preserves copy & Cmd+F ranges. */
  tokenText: string;
  /** Visual host surface: "bubble" adapts contrast for user message bubbles;
   *  "default" styles pills on neutral surfaces such as the message queue. */
  surface?: "default" | "bubble";
  /** Slightly tighter metrics for single-line queue previews. */
  compact?: boolean;
  className?: string;
}

/**
 * Highlighted inline pill for an activated leading `/command` or `/skill`,
 * styled after Codex's active command/skill token while keeping the underlying
 * text node verbatim (`tokenText`) so selection copy and timeline search
 * highlights stay 1:1 with `message.text`.
 */
export const SlashCommandPill = memo(function SlashCommandPill({
  activation,
  tokenText,
  surface = "default",
  compact = false,
  className,
}: SlashCommandPillProps) {
  const { t } = useTranslation();
  const Icon =
    activation.kind === "skill"
      ? Sparkles
      : activation.kind === "app"
        ? Zap
        : Terminal;

  const kindLabel =
    activation.kind === "app"
      ? t("chat.slashKindApp")
      : activation.kind === "skill"
        ? t("chat.slashKindSkill")
        : t("chat.slashKindCommand");

  const title = activation.description
    ? `${kindLabel} · ${tokenText} — ${activation.description}`
    : `${kindLabel} · ${tokenText}`;

  return (
    <span
      data-slash-pill=""
      data-slash-kind={activation.kind}
      data-surface={surface}
      title={title}
      className={cx(
        "slash-command-pill",
        compact && "slash-command-pill-compact",
        className,
      )}
    >
      <Icon aria-hidden className="slash-command-pill-icon" />
      <span className="slash-command-pill-text">{tokenText}</span>
    </span>
  );
});
