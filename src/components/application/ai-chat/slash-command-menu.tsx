"use client";

import {
  memo,
  useEffect,
  useMemo,
  type MutableRefObject,
} from "react";
import { useTranslation } from "react-i18next";
import Terminal from "lucide-react/dist/esm/icons/terminal";
import Sparkles from "lucide-react/dist/esm/icons/sparkles";
import Zap from "lucide-react/dist/esm/icons/zap";
import {
  ComposerPickerMenu,
  PickerOption,
  type ComposerPickerMenuHandle,
} from "@/components/application/ai-chat/composer-picker-menu";
import {
  matchSlashCommands,
  useSlashCommandStore,
} from "./slash-commands";
import { matchAppCommands } from "./app-commands";
import { type SlashCommandEntry } from "@/lib/ipc";
import { sessionKey as toSessionKey, useChatStore } from "@/features/chat/store";
import { cx } from "@/utils/cx";

/**
 * `/` picker, rendered above the composer while a `/` trigger is active.
 * Lists two distinct entry kinds — slash commands and skills — grouped by
 * kind with per-kind icons/badges. Same interaction model as
 * FileMentionMenu (both are thin shells over ComposerPickerMenu): the
 * contentEditable keeps focus and owns the keyboard; the menu is
 * deliberately NOT a react-aria popover (those steal focus / manage their
 * own trigger) — the composer forwards keys through `menuRef` instead.
 */

/** Imperative key handling for the composer's keydown handler. */
export type SlashCommandMenuHandle = ComposerPickerMenuHandle;

/** Section header between kind groups; keyboard navigation skips it
 *  (headers are not options — Row indices stay contiguous). */
const GROUP_HEADER =
  "px-2 pb-1 pt-1.5 text-caption-1-medium text-text-tertiary select-none";

const Row = memo(function Row({
  entry,
  index,
  active,
  kindLabel,
  disabledReason,
  onSelect,
  onHover,
}: {
  entry: SlashCommandEntry;
  index: number;
  active: boolean;
  /** Short kind badge ("命令" / "技能"); keeps commands and skills
   *  visually distinct even when their icons scroll past. */
  kindLabel: string;
  /** Non-empty when the command is unavailable in the current session state. */
  disabledReason?: string;
  onSelect: (entry: SlashCommandEntry) => void;
  onHover: (index: number) => void;
}) {
  const description = entry.description ?? "";
  const Icon =
    entry.kind === "skill" ? Sparkles : entry.kind === "app" ? Zap : Terminal;
  return (
    <PickerOption
      active={active}
      onSelect={() => {
        if (!disabledReason) onSelect(entry);
      }}
      onHover={() => onHover(index)}
    >
      <span
        aria-disabled={disabledReason ? "true" : undefined}
        data-disabled={disabledReason ? "true" : undefined}
        title={disabledReason ?? (description || undefined)}
        className={cx(
          "flex min-w-0 flex-1 items-center gap-2",
          disabledReason && "cursor-not-allowed opacity-55",
        )}
      >
        <Icon
          aria-hidden
          className="size-4 shrink-0 text-foreground-icon-secondary"
        />
        <span className="shrink-0 font-mono text-body-regular text-text-primary">
          /{entry.name}
        </span>
        {entry.argumentHint && (
          <span
            data-testid="slash-arg-hint"
            className="shrink-0 font-mono text-caption-1-regular text-text-tertiary"
          >
            {entry.argumentHint}
          </span>
        )}
        {(disabledReason || description) && (
          <span
            className={cx(
              "truncate text-body-regular",
              disabledReason ? "text-text-warning-primary" : "text-text-tertiary",
            )}
            title={disabledReason ?? description}
          >
            {disabledReason ?? description}
          </span>
        )}
        <span className="ml-auto shrink-0 text-caption-1-regular text-text-tertiary">
          {kindLabel}
        </span>
      </span>
    </PickerOption>
  );
});

export function SlashCommandMenu({
  root,
  engine,
  query,
  /** Horizontal offset (px) of the `/` caret inside the composer wrapper. */
  left,
  hasSession,
  onSelect,
  onClose,
  menuRef,
}: {
  root: string;
  engine?: string;
  query: string;
  left: number;
  /** Optional explicit session presence override (primarily for tests/embeds). */
  hasSession?: boolean;
  onSelect: (entry: SlashCommandEntry) => void;
  onClose: () => void;
  menuRef?: MutableRefObject<SlashCommandMenuHandle | null>;
}) {
  const { t } = useTranslation();
  const catalog = useSlashCommandStore((s) => (root ? s.byRoot[root] : undefined));
  const handoffDisabledReason = useChatStore((s) => {
    if (hasSession === false) return "needsSession" as const;
    const active = s.active;
    if (!active) return null;
    if (active.sessionId === null) return "needsSession" as const;
    const key = toSessionKey(active.engine, active.sessionId, active.workspacePath);
    const session = s.bySession?.[key];
    if (s.streamingByKey?.[key] || session?.streaming || session?.draftLaunching) {
      return "streaming" as const;
    }
    if (session && !session.loading && session.messages.length === 0) {
      return "emptySession" as const;
    }
    return null;
  });
  const handoffDisabledText =
    handoffDisabledReason === "needsSession"
      ? t("chat.slashHandoffNeedsSessionHint")
      : handoffDisabledReason === "streaming"
        ? t("chat.slashHandoffStreamingHint")
        : handoffDisabledReason === "emptySession"
          ? t("chat.slashHandoffEmptySessionHint")
          : undefined;

  useEffect(() => {
    if (root) useSlashCommandStore.getState().ensure(root);
  }, [root]);

  const entries = catalog?.entries;
  const items = useMemo(() => {
    // Built-in app commands lead the list; a user/disk catalog command of the
    // same name shadows its app row (precedence parity with submit
    // interception). Engine-advertised commands that duplicate an active app
    // row (e.g. AGY ACP `/compact`) stay hidden so the app row remains the
    // single entry point.
    const appItems = matchAppCommands(entries, query, engine);
    const activeAppNames = new Set(appItems.map((entry) => entry.name.toLowerCase()));
    const catalogItems = matchSlashCommands(entries ?? [], query, undefined, engine).filter(
      (entry) => !(entry.source === "engine" && activeAppNames.has(entry.name.toLowerCase())),
    );
    return [...appItems, ...catalogItems];
  }, [entries, query, engine]);

  const isEntryDisabled = (entry: SlashCommandEntry): string | undefined =>
    entry.kind === "app" && entry.name === "handoff" ? handoffDisabledText : undefined;

  const handleSelect = (entry: SlashCommandEntry) => {
    if (isEntryDisabled(entry)) return;
    onSelect(entry);
  };

  return (
    <ComposerPickerMenu
      left={left}
      width="w-[420px]"
      ariaLabel={t("chat.slashCommands")}
      scope={`${root}\n${engine ?? ""}\n${query}`}
      loading={catalog?.status === "loading" && items.length === 0}
      loadingText={t("chat.slashLoading")}
      emptyText={t("chat.slashNoMatches")}
      items={items}
      rowKey={(entry) => `${entry.kind}:${entry.engine ?? ""}:${entry.source}:${entry.name}`}
      onSelect={handleSelect}
      onClose={onClose}
      menuRef={menuRef}
      groupHeaderAt={(entry, i) =>
        // Group header at each kind boundary (app rows lead, then the
        // catalog's commands-then-skills).
        i === 0 || items[i - 1].kind !== entry.kind ? (
          <div className={GROUP_HEADER}>
            {entry.kind === "app"
              ? t("chat.slashGroupApp")
              : entry.kind === "skill"
                ? t("chat.slashGroupSkills")
                : t("chat.slashGroupCommands")}
          </div>
        ) : null
      }
      renderRow={(entry, i, active, { onHover }) => (
        <Row
          entry={entry}
          index={i}
          active={active}
          disabledReason={isEntryDisabled(entry)}
          kindLabel={
            entry.kind === "app"
              ? t("chat.slashKindApp")
              : entry.kind === "skill"
                ? t("chat.slashKindSkill")
                : t("chat.slashKindCommand")
          }
          onSelect={handleSelect}
          onHover={onHover}
        />
      )}
    />
  );
}
