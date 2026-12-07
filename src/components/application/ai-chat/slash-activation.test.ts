import { beforeEach, describe, expect, it } from "vitest";
import { buildAgentBlock } from "@/features/chat/components/agent-block";
import type { SlashCommandEntry } from "@/lib/ipc";
import {
  captureCommittedSlashActivation,
  clearSentSlashActivationsForTest,
  extractLeadingSlashToken,
  readSentSlashActivation,
  recordSentSlashActivation,
  resolveLeadingSlashActivation,
  resolveMessageSlashActivation,
  resolveQueuedSlashActivation,
  splitLeadingSlashActivation,
} from "./slash-activation";
import { useSlashCommandStore } from "./slash-commands";

const ENTRIES: SlashCommandEntry[] = [
  {
    name: "swarm",
    description: "Coordinate native swarm agents",
    source: "global",
    kind: "skill",
    engine: "agy",
  },
  {
    name: "swarm",
    description: "Engine fallback command",
    source: "engine",
    kind: "command",
    engine: "agy",
  },
  {
    name: "ccgui-plugin-creator",
    description: "Create CC GUI plugins",
    source: "global",
    kind: "skill",
  },
  {
    name: "review",
    description: "Workspace review command",
    source: "workspace",
    kind: "command",
  },
];

describe("slash-activation", () => {
  beforeEach(() => {
    clearSentSlashActivationsForTest();
    useSlashCommandStore.setState({ byRoot: {} });
  });

  it("extracts leading slash tokens while rejecting file paths and mid-line slashes", () => {
    expect(extractLeadingSlashToken("/swarm Audit repo")).toEqual({
      rawToken: "/swarm",
      tokenName: "swarm",
    });
    expect(
      extractLeadingSlashToken("/swarm", { requireTrailingWhitespace: true }),
    ).toBeNull();
    expect(
      extractLeadingSlashToken("/swarm ", { requireTrailingWhitespace: true }),
    ).toEqual({
      rawToken: "/swarm",
      tokenName: "swarm",
    });
    expect(extractLeadingSlashToken("/Users/admin/project/file.ts")).toBeNull();
    expect(extractLeadingSlashToken("please run /swarm")).toBeNull();
    expect(extractLeadingSlashToken("/")).toBeNull();
    expect(extractLeadingSlashToken("//comment")).toBeNull();
  });

  it("scopes engine-specific skills like AGY /swarm while sharing unscoped skills", () => {
    const agyHit = resolveLeadingSlashActivation(
      "/swarm Audit all unstructured text",
      ENTRIES,
      "agy",
    );
    expect(agyHit).toEqual({
      name: "swarm",
      kind: "skill",
      rawToken: "/swarm",
      description: "Coordinate native swarm agents",
    });

    const claudeMiss = resolveLeadingSlashActivation(
      "/swarm Audit all unstructured text",
      ENTRIES,
      "claude",
    );
    expect(claudeMiss).toBeNull();

    const codexShared = resolveLeadingSlashActivation(
      "/ccgui-plugin-creator build a status bar widget",
      ENTRIES,
      "codex",
    );
    expect(codexShared?.kind).toBe("skill");
    expect(codexShared?.name).toBe("ccgui-plugin-creator");
  });

  it("recognizes active app commands and lets user workspace commands shadow them", () => {
    expect(
      resolveLeadingSlashActivation("/btw what owns state?", ENTRIES, "codex"),
    ).toMatchObject({ name: "btw", kind: "app", rawToken: "/btw" });

    // Unsupported sidechat engine stays plain text.
    expect(
      resolveLeadingSlashActivation("/btw what owns state?", ENTRIES, "kimi"),
    ).toBeNull();

    // Bare-only `/new` does not claim `/new something` as an app command.
    expect(
      resolveLeadingSlashActivation("/new feature design", ENTRIES, "codex"),
    ).toBeNull();
    expect(resolveLeadingSlashActivation("/new", ENTRIES, "codex")).toMatchObject({
      name: "new",
      kind: "app",
    });

    // User-defined `/btw` command in workspace catalog shadows the app shortcut.
    const withCustomBtw: SlashCommandEntry[] = [
      ...ENTRIES,
      { name: "btw", source: "workspace", kind: "command", description: "Custom" },
    ];
    expect(
      resolveLeadingSlashActivation("/btw custom arg", withCustomBtw, "codex"),
    ).toMatchObject({ name: "btw", kind: "command", description: "Custom" });

    // Session-scoped app commands (/handoff, /compact) stay inactive when no session exists yet.
    expect(
      resolveLeadingSlashActivation("/handoff next task", ENTRIES, "codex", { hasSession: false }),
    ).toBeNull();
    expect(
      resolveLeadingSlashActivation("/compact focus", ENTRIES, "codex", { hasSession: false }),
    ).toBeNull();
    expect(
      resolveLeadingSlashActivation("/handoff next task", ENTRIES, "codex", { hasSession: true }),
    ).toMatchObject({ name: "handoff", kind: "app", rawToken: "/handoff" });
  });

  it("preserves exact raw text when splitting a leading activation", () => {
    const text = "/Swarm   Audit\nall files";
    const act = resolveLeadingSlashActivation(text, ENTRIES, "agy");
    const split = splitLeadingSlashActivation(text, act);
    expect(split).not.toBeNull();
    expect(split!.tokenText).toBe("/Swarm");
    expect(split!.restText).toBe("   Audit\nall files");
    expect(split!.tokenText + split!.restText).toBe(text);
  });

  it("persists send-time snapshots so historical bubbles never drift when skills change", () => {
    const ws = "G:\\VibeProj\\ccgui-custom";
    useSlashCommandStore.setState({
      byRoot: {
        [ws]: { entries: ENTRIES, status: "ready", fetchedAt: Date.now() },
      },
    });

    const promptWithAgent =
      "/swarm Audit repo" +
      buildAgentBlock({ name: "Reviewer", icon: "🔍", prompt: "Be strict." });
    const captured = captureCommittedSlashActivation(ws, "agy", promptWithAgent);
    expect(captured).toMatchObject({ name: "swarm", kind: "skill" });

    // Simulate cold reload (message reconstructed from CLI history without
    // `message.slashActivation`) AND `/swarm` removed from the catalog later.
    const emptyCatalog = { entries: [], status: "ready" as const, fetchedAt: Date.now() };
    const resolvedAfterRemoval = resolveMessageSlashActivation({
      message: {},
      strippedText: "/swarm Audit repo",
      workspacePath: ws.replace(/\\/g, "/"),
      engine: "agy",
      catalog: emptyCatalog,
    });
    expect(resolvedAfterRemoval).toMatchObject({ name: "swarm", kind: "skill" });

    // Conversely, an unknown `/future-skill` verified inactive at send time
    // stays plain text even if that skill is installed later.
    const inactiveAtSend = captureCommittedSlashActivation(
      ws,
      "agy",
      "/future-skill run task",
    );
    expect(inactiveAtSend).toBeNull();
    expect(readSentSlashActivation("agy", ws, "/future-skill run task")).toBeNull();

    const catalogWithFutureSkill = {
      entries: [
        ...ENTRIES,
        { name: "future-skill", source: "global", kind: "skill" as const },
      ],
      status: "ready" as const,
      fetchedAt: Date.now(),
    };
    expect(
      resolveMessageSlashActivation({
        message: {},
        strippedText: "/future-skill run task",
        workspacePath: ws,
        engine: "agy",
        catalog: catalogWithFutureSkill,
      }),
    ).toBeNull();
  });

  it("falls back to the current catalog for legacy/external messages without snapshots", () => {
    const ws = "/repo";
    const catalog = { entries: ENTRIES, status: "ready" as const, fetchedAt: Date.now() };
    expect(
      resolveMessageSlashActivation({
        message: {},
        strippedText: "/swarm legacy prompt",
        workspacePath: ws,
        engine: "agy",
        catalog,
      }),
    ).toMatchObject({ name: "swarm", kind: "skill" });
  });

  it("keeps queue snapshots stable on the same engine and re-evaluates on engine switch", () => {
    const snapshot = { name: "swarm", kind: "skill" as const, rawToken: "/swarm" };
    const emptyCatalog = { entries: [], status: "ready" as const, fetchedAt: Date.now() };

    // Same engine: keeps enqueue snapshot even while catalog refreshes.
    expect(
      resolveQueuedSlashActivation({
        slashActivation: snapshot,
        queuedEngine: "agy",
        strippedText: "/swarm Audit repo",
        engine: "agy",
        catalog: emptyCatalog,
      }),
    ).toEqual(snapshot);

    // Engine switched to claude before send: re-evaluates against claude catalog.
    const fullCatalog = { entries: ENTRIES, status: "ready" as const, fetchedAt: Date.now() };
    expect(
      resolveQueuedSlashActivation({
        slashActivation: snapshot,
        queuedEngine: "agy",
        strippedText: "/swarm Audit repo",
        engine: "claude",
        catalog: fullCatalog,
      }),
    ).toBeNull();

    // Unused helper silence check: recordSentSlashActivation supports explicit writes.
    recordSentSlashActivation("codex", "/repo", "/review check diff", {
      name: "review",
      kind: "command",
      rawToken: "/review",
    });
    expect(readSentSlashActivation("codex", "/repo", "/review check diff")).toMatchObject({
      name: "review",
      kind: "command",
    });
  });
});
