import { Fragment, useEffect, useId, useMemo, useRef, useState } from "react";
import { useTranslation } from "react-i18next";
import ArrowDown from "lucide-react/dist/esm/icons/arrow-down";
import ArrowUp from "lucide-react/dist/esm/icons/arrow-up";
import CornerDownLeft from "lucide-react/dist/esm/icons/corner-down-left";
import Search from "lucide-react/dist/esm/icons/search";
import { cx } from "@/utils/cx";
import { Kbd } from "@/components/base/kbd";
import { commandRegistry, useRegistry } from "@ccgui/plugin-sdk";
import type { CommandDef } from "@ccgui/plugin-sdk";
// Side-effect import: registers the builtin commands into commandRegistry.
import "./builtins";
import { registerShortcutHandler } from "@/features/shortcuts/runtime";
import { resolveShortcut, shortcutActions } from "@/features/shortcuts/actions";
import { isMacPlatform, splitShortcutForPlatform } from "@/features/shortcuts/shortcuts";
import { useShortcutsStore } from "@/features/shortcuts/store";
import { isModalDialogOpen, hideModalDialog, showModalDialog } from "@/lib/engine-compat";

/**
 * Command palette (plan §4.2 #9). ⌘K / Ctrl+K toggles it from anywhere
 * (window-level keydown, so it works in the web build and the desktop shell);
 * Esc or a backdrop click closes it.
 *
 * The palette is a pure projection of commandRegistry — builtin commands
 * (./builtins) and plugin commands (ctx.ui.registerCommand) share the one
 * data source, so a plugin command appears the moment it is registered.
 * Matching is a case-insensitive substring test over title() + keywords();
 * both are thunks resolved at render time so a language flip re-titles rows.
 *
 * Keyboard model: focus stays in the search field (a combobox whose
 * aria-activedescendant names the highlighted row); ↑/↓ move the highlight,
 * Enter runs it, rows are pointer targets rather than tab stops, and Tab keeps
 * focus in the field (the dialog's only tab stop). Closing goes
 * through the native <dialog>, which hands focus back to whatever held it
 * before the palette opened.
 *
 * The header (title + configured shortcut), the Enter glyph on the active row
 * and the key-hint footer are visual-only and hidden by default; a theme
 * preset that styles the palette as a card shows them (black-red,
 * src/styles/black-red.css). Structure and behavior are the same for all.
 */

interface CommandMatch {
  def: CommandDef;
  title: string;
  keywords: string[];
}

const PALETTE_SHORTCUT_ACTION = shortcutActions.find((action) => action.id === "commandPalette");

export function CommandPalette() {
  const { t, i18n } = useTranslation();
  const commands = useRegistry(commandRegistry);
  const [open, setOpen] = useState(false);
  const [query, setQuery] = useState("");
  const [activeIndex, setActiveIndex] = useState(0);
  const inputRef = useRef<HTMLInputElement>(null);
  const listRef = useRef<HTMLDivElement>(null);
  const dialogRef = useRef<HTMLDialogElement>(null);
  const listboxId = useId();
  const optionId = (index: number) => `${listboxId}-option-${index}`;
  // Header keycaps mirror the binding that actually toggles the palette
  // (Settings → Shortcuts), not a hard-coded ⌘K. Select the one string so
  // unrelated settings reloads do not re-render the palette.
  const paletteShortcut = useShortcutsStore((s) =>
    PALETTE_SHORTCUT_ACTION ? s.values[PALETTE_SHORTCUT_ACTION.setting] : undefined,
  );
  const shortcutKeys = PALETTE_SHORTCUT_ACTION
    ? splitShortcutForPlatform(
        resolveShortcut(PALETTE_SHORTCUT_ACTION, {
          [PALETTE_SHORTCUT_ACTION.setting]: paletteShortcut,
        }),
      )
    : null;

  // Palette toggle key lives in the shortcut runtime (default ⌘K,
  // configurable in Settings → Shortcuts). The query resets in the same batch
  // as the toggle: resetting from the open effect landed after showModal()
  // had already focused the field, so keys typed right after the shortcut
  // were appended to the previous query.
  useEffect(
    () =>
      registerShortcutHandler("commandPalette", () => {
        setQuery("");
        setActiveIndex(0);
        setOpen((v) => !v);
      }),
    [],
  );

  // Native <dialog>: keep the modal open state in sync with React state.
  // Declared before the focus effect below so showModal() runs first and the
  // input focus afterwards sticks; close() gives native focus restoration.
  useEffect(() => {
    const dialog = dialogRef.current;
    if (!dialog) return;
    if (open && !isModalDialogOpen(dialog)) showModalDialog(dialog);
    else if (!open && isModalDialogOpen(dialog)) hideModalDialog(dialog);
  }, [open]);

  // Focus the (already cleared) field every time the palette opens.
  useEffect(() => {
    if (!open) return;
    inputRef.current?.focus();
  }, [open]);

  const matches = useMemo<CommandMatch[]>(() => {
    const resolved = commands.map((def) => ({
      def,
      title: def.title(),
      keywords: def.keywords?.() ?? [],
    }));
    const q = query.trim().toLowerCase();
    if (!q) return resolved;
    return resolved.filter(
      ({ title, keywords }) =>
        title.toLowerCase().includes(q) ||
        keywords.some((keyword) => keyword.toLowerCase().includes(q)),
    );
    // Titles/keywords are i18n thunks — re-resolve on language flips.
    // eslint-disable-next-line react-hooks/exhaustive-deps
  }, [commands, query, i18n.language]);

  // The filtered list can shrink under the cursor; clamp the active row.
  const active = Math.min(activeIndex, Math.max(0, matches.length - 1));

  const runCommand = (def: CommandDef) => {
    try {
      def.run();
    } catch (error) {
      // A broken command must never take the palette down with it.
      console.error(`[commands] "${def.id}" failed`, error);
      return;
    }
    setOpen(false);
  };

  // Backdrop press-to-close: with showModal() the dialog element itself is
  // the full-screen overlay, so a press whose target is the dialog (not its
  // panel contents) landed on the backdrop. Window-level listener keeps the
  // <dialog> free of interaction handlers (same pattern as ContextMenu).
  useEffect(() => {
    if (!open) return;
    const onPointerDown = (e: PointerEvent) => {
      if (e.target === dialogRef.current) setOpen(false);
    };
    window.addEventListener("pointerdown", onPointerDown);
    return () => window.removeEventListener("pointerdown", onPointerDown);
  }, [open]);

  // Keyboard navigation lives on window too: Esc/↑/↓/Enter work regardless
  // of which element inside the palette currently holds focus.
  useEffect(() => {
    if (!open) return;
    const onKeyDown = (e: KeyboardEvent) => {
      if (e.key === "Escape") {
        e.preventDefault();
        setOpen(false);
      } else if (e.key === "ArrowDown") {
        e.preventDefault();
        setActiveIndex((i) => Math.min(i + 1, matches.length - 1));
      } else if (e.key === "ArrowUp") {
        e.preventDefault();
        setActiveIndex((i) => Math.max(i - 1, 0));
      } else if (e.key === "Enter") {
        e.preventDefault();
        const match = matches[Math.min(activeIndex, Math.max(0, matches.length - 1))];
        if (match) runCommand(match.def);
      } else if (e.key === "Tab") {
        // The field is the dialog's only tab stop: keep focus in it rather
        // than letting the modal hand focus to the browser/WebView host.
        e.preventDefault();
        inputRef.current?.focus();
      }
    };
    window.addEventListener("keydown", onKeyDown);
    return () => window.removeEventListener("keydown", onKeyDown);
    // eslint-disable-next-line react-hooks/exhaustive-deps
  }, [open, matches, activeIndex]);

  // Keep the keyboard-highlighted row visible while arrowing through a
  // scrolled list.
  useEffect(() => {
    if (!open) return;
    listRef.current?.children[active]?.scrollIntoView?.({ block: "nearest" });
  }, [open, active]);

  const keySeparator = !isMacPlatform();

  return (
    <dialog
      ref={dialogRef}
      aria-label={t("commands.paletteTitle")}
      data-command-palette=""
      className={cx(
        "fixed inset-0 z-110 m-0 h-full max-h-none w-full max-w-none items-start justify-center bg-overlay-backdrop px-4 pt-[15vh]",
        open ? "flex" : "hidden",
      )}
      onCancel={() => setOpen(false)}
    >
      <div
        data-command-palette-panel=""
        className="w-[560px] max-w-full overflow-hidden rounded-2xl border border-border-button-default bg-background-primary-default shadow-dropdown"
      >
        {/* Visual-only (the dialog's accessible name already says this). */}
        <div data-command-palette-header="" aria-hidden className="hidden">
          <span data-command-palette-title="">{t("commands.paletteTitle")}</span>
          {shortcutKeys && (
            <span className="flex shrink-0 items-center gap-1 text-body-2-medium">
              {shortcutKeys.map((part, index) => (
                <Fragment key={`${index}-${part}`}>
                  {keySeparator && index > 0 && <span>+</span>}
                  <Kbd>{part}</Kbd>
                </Fragment>
              ))}
            </span>
          )}
        </div>
        <div
          data-command-palette-search=""
          className="flex items-center gap-2 border-b border-separator-border px-3"
        >
          <Search className="size-4 shrink-0 text-foreground-icon-tertiary" aria-hidden />
          <input
            ref={inputRef}
            value={query}
            onChange={(e) => {
              setQuery(e.target.value);
              setActiveIndex(0);
            }}
            placeholder={t("commands.placeholder")}
            aria-label={t("commands.placeholder")}
            role="combobox"
            aria-expanded
            aria-controls={listboxId}
            aria-autocomplete="list"
            aria-activedescendant={matches.length > 0 && active >= 0 ? optionId(active) : undefined}
            className="palette-search-field h-11 w-full bg-transparent text-body-medium text-text-primary outline-none placeholder:text-text-placeholder"
          />
        </div>
        <div
          ref={listRef}
          id={listboxId}
          role="listbox"
          aria-label={t("commands.paletteTitle")}
          className="max-h-[320px] overflow-y-auto p-2"
        >
          {matches.length === 0 ? (
            <div className="px-2 py-6 text-center text-body-medium text-text-secondary">
              {t("commands.empty")}
            </div>
          ) : (
            matches.map((match, index) => (
              <button
                key={match.def.id}
                id={optionId(index)}
                type="button"
                role="option"
                // Pointer target, not a tab stop: focus stays in the field.
                tabIndex={-1}
                aria-selected={index === active}
                onMouseEnter={() => setActiveIndex(index)}
                onClick={() => runCommand(match.def)}
                className={cx(
                  "flex w-full cursor-pointer items-center gap-2 rounded-2lg px-2 py-1.5 text-left outline-none transition-colors motion-reduce:transition-none",
                  index === active && "bg-dropdown-item-hover-background",
                )}
              >
                <span className="truncate text-body-medium text-text-primary">{match.title}</span>
                <CornerDownLeft
                  data-command-palette-enter=""
                  aria-hidden
                  className="ml-auto hidden size-4 shrink-0"
                />
              </button>
            ))
          )}
        </div>
        <div data-command-palette-footer="" aria-hidden className="hidden text-caption-1-regular">
          <span className="flex items-center gap-1.5">
            <Kbd>
              <ArrowUp className="size-3" aria-hidden />
            </Kbd>
            <Kbd>
              <ArrowDown className="size-3" aria-hidden />
            </Kbd>
            {t("commands.navigate")}
          </span>
          <span className="flex items-center gap-1.5">
            <Kbd>Enter</Kbd>
            {t("commands.run")}
          </span>
          <span className="flex items-center gap-1.5">
            <Kbd>Esc</Kbd>
            {t("common.close")}
          </span>
        </div>
      </div>
    </dialog>
  );
}
