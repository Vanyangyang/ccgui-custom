import i18n from "@/lib/i18n";
import type { SlashCommandEntry } from "@/lib/ipc";
import { useSlashCommandStore } from "./slash-commands";

/**
 * App-level commands: bare slash inputs ccgui handles itself instead of
 * sending to the engine. The CLIs only interpret their native commands in
 * interactive TUI mode — headless/protocol launches (how ccgui runs them)
 * never see them, so the GUI provides the equivalent.
 *
 * A workspace/global catalog entry of the same name always wins: the user
 * defined that command for the CLI, and the CLI expands it — the app
 * shortcut is only the fallback when no such command exists.
 */
export type AppCommand = "new" | "compact" | "handoff" | "mcp" | "cua" | "btw" | "sidechat" | "swarm-board";

/** Bare input → catalog key. `/clear` is an alias of `/new`: in-place
 *  clearing is a TUI feature no headless/protocol launch honors, and a new
 *  session is the same net effect. `/mcp` opens the app's MCP panel instead
 *  of being sent — the CLIs only run their own `/mcp` in interactive TUI
 *  mode, which is exactly what this launch path bypasses.
 *
 *  `/ccgui-cua <task>` is the one app command that takes an argument (see
 *  ARG_COMMANDS): the line after the name is the task, and the app mounts
 *  its computer-use driver on that single send. */
const APP_COMMAND_NAMES: Record<string, AppCommand> = {
  "/new": "new",
  "/clear": "new",
  "/compact": "compact",
  "/handoff": "handoff",
  "/mcp": "mcp",
  "/ccgui-cua": "cua",
  "/btw": "btw",
  "/sidechat": "sidechat",
};

/** Commands whose trailing text is a task argument rather than part of the
 *  command name. Every other app command matches the whole input —
 *  `/compact 聚焦改动` is the CLI's own command with an argument and must
 *  keep travelling to the engine verbatim. */
const ARG_COMMANDS: ReadonlySet<AppCommand> = new Set<AppCommand>(["compact", "handoff", "cua", "btw", "sidechat"]);

const DEFAULT_COMPACT_ENGINES: ReadonlySet<string> = new Set(["claude", "codex", "pi", "omp", "agy"]);

/** Whether an engine supports manual context compaction (`/compact`). Falls back
 *  to the known protocol list when `EngineInfo.supportsCompact` is not yet populated. */
export function engineSupportsCompact(
  engines: readonly { id: string; supportsCompact?: boolean }[],
  engineId: string,
): boolean {
  const found = engines.find((e) => e.id === engineId);
  if (typeof found?.supportsCompact === "boolean") {
    return found.supportsCompact;
  }
  return DEFAULT_COMPACT_ENGINES.has(engineId);
}

/** One parsed app command: the command plus its task text (`""` for the
 *  argument-less forms). */
export interface AppCommandInput {
  command: AppCommand;
  arg: string;
}

export interface ParsedHandoffArgs {
  mode?: "grok" | "local" | "detailed";
  targetEngine?: string;
  archiveSourceOnSend?: boolean;
  nextTask: string;
}

const KNOWN_HANDOFF_TARGET_ENGINES: ReadonlySet<string> = new Set([
  "claude",
  "codex",
  "agy",
  "cursor",
  "pi",
  "omp",
  "grok",
  "kimi",
  "opencode",
  "qoder",
  "qoder-cn",
  "dsh",
]);

/**
 * Parse optional leading flags for `/handoff`, preserving all remaining free
 * text verbatim as `nextTask`:
 *   `/handoff [--mode local|detailed|compress] [--to <engine>] [--archive|--no-archive] [--] [nextTask]`
 */
export function parseHandoffCommandArgs(rawArg: string): ParsedHandoffArgs {
  let rest = rawArg.trim();
  const parsed: ParsedHandoffArgs = { nextTask: "" };
  while (rest.length > 0) {
    if (rest === "--") {
      rest = "";
      break;
    }
    if (/^--\s/.test(rest)) {
      rest = rest.slice(2).trimStart();
      break;
    }
    const modeMatch = /^(?:--mode|-m)(?:=|\s+)(local|detailed|compress|grok)(?=\s|$)/i.exec(rest);
    if (modeMatch) {
      const value = modeMatch[1].toLowerCase();
      parsed.mode = value === "compress" ? "grok" : (value as "grok" | "local" | "detailed");
      rest = rest.slice(modeMatch[0].length).trimStart();
      continue;
    }
    const targetMatch = /^--to(?:=|\s+)([a-z0-9-]+)(?=\s|$)/i.exec(rest);
    if (targetMatch) {
      const engine = targetMatch[1].toLowerCase();
      if (KNOWN_HANDOFF_TARGET_ENGINES.has(engine)) {
        parsed.targetEngine = engine;
        rest = rest.slice(targetMatch[0].length).trimStart();
        continue;
      }
    }
    const archiveMatch = /^(?:--archive|-a)(?=\s|$)/i.exec(rest);
    if (archiveMatch) {
      parsed.archiveSourceOnSend = true;
      rest = rest.slice(archiveMatch[0].length).trimStart();
      continue;
    }
    const noArchiveMatch = /^--no-archive(?=\s|$)/i.exec(rest);
    if (noArchiveMatch) {
      parsed.archiveSourceOnSend = false;
      rest = rest.slice(noArchiveMatch[0].length).trimStart();
      continue;
    }
    break;
  }
  parsed.nextTask = rest.trim();
  return parsed;
}

/** Whether a user-defined catalog command of this name shadows the app
 *  command: the user defined it for the CLI, and the CLI expands it. Shared
 *  by whole-input matching and the argument form so both honor the same
 *  precedence. */
function shadowedByCatalog(
  name: string,
  workspacePath: string | null,
): boolean {
  if (!workspacePath) return false;
  const entries = useSlashCommandStore.getState().byRoot[workspacePath]?.entries;
  return Boolean(
    entries?.some(
      (entry) =>
        entry.kind === "command" &&
        entry.source !== "engine" &&
        entry.name.toLowerCase() === name.toLowerCase(),
    ),
  );
}

const SWARM_BOARD_COMMAND_RE = /^\/swarm\s+board$/i;

export function matchAppCommand(
  value: string,
  workspacePath: string | null,
): AppCommand | null {
  const name = value.trim();
  if (SWARM_BOARD_COMMAND_RE.test(name)) {
    if (shadowedByCatalog("swarm board", workspacePath)) return null;
    return "swarm-board";
  }
  const lower = name.toLowerCase();
  const command = APP_COMMAND_NAMES[lower];
  if (!command) return null;
  if (shadowedByCatalog(lower.slice(1), workspacePath)) return null;
  return command;
}

/** Parse one composer submission into an app command. Whole-input matching
 *  covers the argument-less commands; an ARG_COMMANDS entry additionally
 *  accepts trailing text as its task (`/ccgui-cua 打开计算器`). Returns null
 *  when the input is no app command — it then travels to the engine as
 *  typed. */
export function parseAppCommand(
  value: string,
  workspacePath: string | null,
): AppCommandInput | null {
  const exact = matchAppCommand(value, workspacePath);
  if (exact) return { command: exact, arg: "" };
  const trimmed = value.trim();
  const space = trimmed.search(/\s/);
  if (space < 0) return null;
  const head = trimmed.slice(0, space).toLowerCase();
  const command = APP_COMMAND_NAMES[head];
  if (!command || !ARG_COMMANDS.has(command)) return null;
  if (shadowedByCatalog(head.slice(1), workspacePath)) return null;
  const arg = trimmed.slice(space).trim();
  if (!arg) return null;
  return { command, arg };
}

/** The `/` picker's built-in group: one row per app-level command. Rows are
 *  frontend-injected (the backend catalog never emits kind "app"). */
export function appCommandEntries(engine?: string): SlashCommandEntry[] {
  const entries: SlashCommandEntry[] = [
    {
      name: "btw",
      description: i18n.t("sidechat.slashBtw"),
      argumentHint: i18n.t("sidechat.slashBtwArgHint"),
      source: "app",
      kind: "app",
    },
    {
      name: "sidechat",
      description: i18n.t("sidechat.slashSidechat"),
      argumentHint: i18n.t("sidechat.slashSidechatArgHint"),
      source: "app",
      kind: "app",
    },
    {
      name: "new",
      description: i18n.t("chat.slashAppNew"),
      source: "app",
      kind: "app",
    },
    {
      name: "clear",
      description: i18n.t("chat.slashAppClear"),
      source: "app",
      kind: "app",
    },
    {
      name: "compact",
      description: i18n.t("chat.slashAppCompact"),
      source: "app",
      kind: "app",
    },
    {
      name: "handoff",
      description: i18n.t("chat.slashAppHandoff"),
      argumentHint: i18n.t("chat.slashAppHandoffArgHint"),
      source: "app",
      kind: "app",
    },
    {
      name: "mcp",
      description: i18n.t("chat.slashAppMcp"),
      source: "app",
      kind: "app",
    },
    // 电脑操控入口：暂时隐藏（输入框仍可手动输入 /ccgui-cua），恢复时取消注释。
    // {
    //   name: "ccgui-cua",
    //   description: i18n.t("chat.slashAppCua"),
    //   source: "app",
    //   kind: "app",
    // },
  ];
  if (engine === "agy") {
    entries.push({
      name: "swarm board",
      description: i18n.t("chat.slashAppSwarmBoard"),
      source: "app",
      kind: "app",
      engine: "agy",
    });
  }
  return entries;
}

/** App rows for a picker query: same contains-filter as the catalog, minus
 *  any name a user-defined catalog command claims (precedence parity with
 *  the submit interception). */
export function matchAppCommands(
  entries: SlashCommandEntry[] | undefined,
  query: string,
  engine?: string,
): SlashCommandEntry[] {
  const q = query.trim().toLowerCase();
  return appCommandEntries(engine).filter((entry) => {
    if (
      q &&
      !entry.name.toLowerCase().includes(q) &&
      !(entry.description ?? "").toLowerCase().includes(q)
    ) {
      return false;
    }
    return !entries?.some(
      (catalog) =>
        catalog.kind === "command" &&
        catalog.source !== "engine" &&
        catalog.name.toLowerCase() === entry.name,
    );
  });
}
