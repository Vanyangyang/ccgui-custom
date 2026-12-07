import { act } from "react";
import { createRoot, type Root } from "react-dom/client";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import { SlashCommandMenu, type SlashCommandMenuHandle } from "./slash-command-menu";
import { useSlashCommandStore } from "./slash-commands";
import { engineSupportsCompact, parseAppCommand } from "./app-commands";
import { type SlashCommandEntry } from "@/lib/ipc";
import { sessionKey, useChatStore } from "@/features/chat/store";
import { EMPTY_SESSION } from "@/features/chat/store/stream";

vi.mock("@/lib/transport", () => ({
  invoke: vi.fn(),
  isWeb: false,
  listen: vi.fn(async () => () => {}),
}));
vi.mock("react-i18next", () => ({
  useTranslation: () => ({ t: (key: string) => key }),
  // lib/i18n (pulled in via app-commands) initializes i18next with this plugin.
  initReactI18next: { type: "3rdParty", init: () => {} },
}));
// jsdom omits scrollIntoView; the menu calls it to keep the active row visible.
Element.prototype.scrollIntoView ??= () => {};

const ENTRIES: SlashCommandEntry[] = [
  { name: "commit", description: "提交变更", source: "workspace", kind: "command" },
  { name: "ccg:review", description: "多模型代码审查", source: "global", kind: "command" },
  { name: "code-review", description: "审查代码", source: "workspace", kind: "skill" },
];

const optionTexts = (node: HTMLElement) =>
  [...node.querySelectorAll('[role="option"]')].map((el) => el.textContent);

describe("SlashCommandMenu", () => {
  let node: HTMLDivElement, root: Root;
  beforeEach(() => {
    Object.assign(globalThis, { IS_REACT_ACT_ENVIRONMENT: true });
    node = document.createElement("div");
    document.body.append(node);
    root = createRoot(node);
    useSlashCommandStore.setState({
      byRoot: { "/ws": { entries: ENTRIES, status: "ready", fetchedAt: Date.now() } },
    });
  });
  afterEach(async () => {
    await act(async () => root.unmount());
    node.remove();
    useChatStore.setState({ active: null, bySession: {}, streamingByKey: {} });
  });

  it("groups commands and skills under kind headers with per-row badges", async () => {
    await act(async () =>
      root.render(
        <SlashCommandMenu root="/ws" query="" left={0} onSelect={vi.fn()} onClose={vi.fn()} />,
      ),
    );
    const headers = [...node.querySelectorAll('[role="listbox"] > div > div > div:first-child')]
      .map((el) => el.textContent)
      .filter((text) => text?.startsWith("chat.slashGroup"));
    expect(headers).toEqual(["chat.slashGroupApp", "chat.slashGroupCommands", "chat.slashGroupSkills"]);
    // Built-in app rows lead, then commands (backend catalog order), then
    // skills; each row ends with its kind badge.
    const rows = optionTexts(node);
    expect(rows).toHaveLength(10);
    ["/btw", "/sidechat", "/new", "/clear", "/compact", "/handoff", "/mcp"].forEach((name, index) => {
      expect(rows[index]).toContain(name);
      expect(rows[index]).toContain("chat.slashKindApp");
    });
    expect(rows[7]).toContain("/commit");
    expect(rows[7]).toContain("chat.slashKindCommand");
    expect(rows[9]).toContain("/code-review");
    expect(rows[9]).toContain("chat.slashKindSkill");
  });

  it("a catalog command named like an app command shadows the app row", async () => {
    useSlashCommandStore.setState({
      byRoot: {
        "/ws": {
          entries: [...ENTRIES, { name: "new", description: "用户自定义", source: "workspace", kind: "command" }],
          status: "ready",
          fetchedAt: Date.now(),
        },
      },
    });
    await act(async () =>
      root.render(
        <SlashCommandMenu root="/ws" query="" left={0} onSelect={vi.fn()} onClose={vi.fn()} />,
      ),
    );
    const rows = optionTexts(node);
    // The other six app commands remain; the catalog owns /new.
    expect(rows.filter((text) => text?.includes("chat.slashKindApp"))).toHaveLength(6);
    expect(rows.filter((text) => text?.includes("/new"))).toHaveLength(1);
    expect(rows.find((text) => text?.includes("/new"))).toContain("chat.slashKindCommand");
  });

  it("keyboard navigation crosses the kind boundary and Enter selects", async () => {
    const onSelect = vi.fn();
    const menuRef: { current: SlashCommandMenuHandle | null } = { current: null };
    await act(async () =>
      root.render(
        <SlashCommandMenu
          root="/ws"
          query=""
          left={0}
          onSelect={onSelect}
          onClose={vi.fn()}
          menuRef={menuRef}
        />,
      ),
    );
    // Read the freshly registered handle as activeIndex changes. Seven app
    // rows and two commands precede the skill, so nine downs cross both groups.
    for (let i = 0; i < 9; i++) {
      act(() => {
        expect(menuRef.current!.handleKey("ArrowDown")).toBe(true);
      });
    }
    expect(node.querySelector('[data-active="true"]')?.textContent).toContain("/code-review");
    act(() => {
      expect(menuRef.current!.handleKey("Enter")).toBe(true);
    });
    expect(onSelect).toHaveBeenCalledWith(ENTRIES[2]);
  });

  it("query filters across both kinds and keeps kind grouping intact", async () => {
    await act(async () =>
      root.render(
        <SlashCommandMenu root="/ws" query="review" left={0} onSelect={vi.fn()} onClose={vi.fn()} />,
      ),
    );
    const rows = optionTexts(node);
    expect(rows).toHaveLength(2);
    expect(rows[0]).toContain("/ccg:review");
    expect(rows[1]).toContain("/code-review");
  });

  it("parses /compact with or without custom instructions and gates supported engines", () => {
    expect(parseAppCommand("/compact", "/ws")).toEqual({ command: "compact", arg: "" });
    expect(parseAppCommand("/compact 聚焦改动", "/ws")).toEqual({
      command: "compact",
      arg: "聚焦改动",
    });
    expect(engineSupportsCompact([], "claude")).toBe(true);
    expect(engineSupportsCompact([], "codex")).toBe(true);
    expect(engineSupportsCompact([], "pi")).toBe(true);
    expect(engineSupportsCompact([], "omp")).toBe(true);
    expect(engineSupportsCompact([], "cursor")).toBe(false);
    expect(engineSupportsCompact([], "agy")).toBe(true);
    expect(
      engineSupportsCompact([{ id: "cursor", supportsCompact: true }], "cursor"),
    ).toBe(true);
    expect(
      engineSupportsCompact([{ id: "codex", supportsCompact: false }], "codex"),
    ).toBe(false);
  });

  it("scopes engine-specific commands/skills to the active engine and avoids duplicating app /compact", async () => {
    useSlashCommandStore.setState({
      byRoot: {
        "/ws": {
          entries: [
            ...ENTRIES,
            { name: "teamwork", description: "Invoke a team of agents.", source: "engine", kind: "command", engine: "agy" },
            { name: "compact", description: "Compact now.", source: "engine", kind: "command", engine: "agy" },
            { name: "swarm", description: "Run a swarm.", source: "global", kind: "skill", engine: "agy" },
          ],
          status: "ready",
          fetchedAt: Date.now(),
        },
      },
    });

    // Claude session does not show AGY-scoped commands or skills.
    await act(async () =>
      root.render(
        <SlashCommandMenu root="/ws" engine="claude" query="teamwork" left={0} onSelect={vi.fn()} onClose={vi.fn()} />,
      ),
    );
    expect(optionTexts(node)).toHaveLength(0);

    await act(async () =>
      root.render(
        <SlashCommandMenu root="/ws" engine="claude" query="swarm" left={0} onSelect={vi.fn()} onClose={vi.fn()} />,
      ),
    );
    expect(optionTexts(node)).toHaveLength(0);

    // AGY session shows /teamwork and /swarm.
    await act(async () =>
      root.render(
        <SlashCommandMenu root="/ws" engine="agy" query="teamwork" left={0} onSelect={vi.fn()} onClose={vi.fn()} />,
      ),
    );
    expect(optionTexts(node)).toHaveLength(1);
    expect(optionTexts(node)[0]).toContain("/teamwork");

    await act(async () =>
      root.render(
        <SlashCommandMenu root="/ws" engine="agy" query="swarm" left={0} onSelect={vi.fn()} onClose={vi.fn()} />,
      ),
    );
    const swarmRows = optionTexts(node);
    expect(swarmRows).toHaveLength(2);
    expect(swarmRows[0]).toContain("/swarm board");
    expect(swarmRows[0]).toContain("chat.slashKindApp");
    expect(swarmRows[1]).toContain("/swarm");
    expect(swarmRows[1]).toContain("chat.slashKindSkill");

    // AGY engine-advertised /compact does not shadow or duplicate the App /compact row.
    await act(async () =>
      root.render(
        <SlashCommandMenu root="/ws" engine="agy" query="compact" left={0} onSelect={vi.fn()} onClose={vi.fn()} />,
      ),
    );
    const compactRows = optionTexts(node);
    expect(compactRows).toHaveLength(1);
    expect(compactRows[0]).toContain("/compact");
    expect(compactRows[0]).toContain("chat.slashKindApp");
    expect(parseAppCommand("/compact", "/ws")).toEqual({ command: "compact", arg: "" });
  });

  it("renders argumentHint for /handoff and catalog entries that provide one", async () => {
    useSlashCommandStore.setState({
      byRoot: {
        "/ws": {
          entries: [
            ...ENTRIES,
            { name: "deploy", description: "部署环境", argumentHint: "[staging|prod]", source: "workspace", kind: "command" },
          ],
          status: "ready",
          fetchedAt: Date.now(),
        },
      },
    });
    await act(async () =>
      root.render(
        <SlashCommandMenu root="/ws" query="" left={0} onSelect={vi.fn()} onClose={vi.fn()} />,
      ),
    );
    const hints = [...node.querySelectorAll('[data-testid="slash-arg-hint"]')].map((el) => el.textContent);
    expect(hints).toContain("[staging|prod]");
    const handoffRow = [...node.querySelectorAll('[role="option"]')].find((el) => el.textContent?.includes("/handoff"));
    expect(handoffRow?.querySelector('[data-testid="slash-arg-hint"]')).not.toBeNull();
  });

  it("disables /handoff and blocks selection when there is no active session, session is streaming, or session is empty", async () => {
    const onSelect = vi.fn();
    const clickHandoff = async () => {
      const option = [...node.querySelectorAll<HTMLElement>('[role="option"]')].find((el) =>
        el.textContent?.includes("/handoff"),
      )!;
      expect(option).toBeTruthy();
      await act(async () => {
        option.dispatchEvent(new MouseEvent("mousedown", { bubbles: true }));
        option.click();
      });
      return option;
    };

    // 1. Blank new chat (sessionId === null)
    await act(async () => {
      useChatStore.setState({
        active: { engine: "claude", sessionId: null, workspacePath: "/ws" },
      });
    });
    await act(async () =>
      root.render(
        <SlashCommandMenu root="/ws" query="handoff" left={0} onSelect={onSelect} onClose={vi.fn()} />,
      ),
    );
    let row = await clickHandoff();
    expect(row.querySelector('[data-disabled="true"]')?.getAttribute("aria-disabled")).toBe("true");
    expect(row.textContent).toContain("chat.slashHandoffNeedsSessionHint");
    expect(onSelect).not.toHaveBeenCalled();

    // 2. Active session currently streaming
    const key = sessionKey("claude", "s1", "/ws");
    await act(async () => {
      useChatStore.setState({
        active: { engine: "claude", sessionId: "s1", workspacePath: "/ws" },
        bySession: { [key]: { ...EMPTY_SESSION, streaming: true, messages: [{ seq: 1, ts: "2026-01-01T00:00:00Z", role: "user", text: "hi" }] } },
        streamingByKey: { [key]: true },
      });
    });
    await act(async () =>
      root.render(
        <SlashCommandMenu root="/ws" query="handoff" left={0} onSelect={onSelect} onClose={vi.fn()} />,
      ),
    );
    row = await clickHandoff();
    expect(row.querySelector('[data-disabled="true"]')).not.toBeNull();
    expect(row.textContent).toContain("chat.slashHandoffStreamingHint");
    expect(onSelect).not.toHaveBeenCalled();

    // 3. Loaded empty session (0 messages)
    await act(async () => {
      useChatStore.setState({
        bySession: { [key]: { ...EMPTY_SESSION, loading: false, streaming: false, messages: [] } },
        streamingByKey: {},
      });
    });
    await act(async () =>
      root.render(
        <SlashCommandMenu root="/ws" query="handoff" left={0} onSelect={onSelect} onClose={vi.fn()} />,
      ),
    );
    row = await clickHandoff();
    expect(row.querySelector('[data-disabled="true"]')).not.toBeNull();
    expect(row.textContent).toContain("chat.slashHandoffEmptySessionHint");
    expect(onSelect).not.toHaveBeenCalled();

    // 4. Idle non-empty session allows /handoff
    await act(async () => {
      useChatStore.setState({
        bySession: { [key]: { ...EMPTY_SESSION, loading: false, streaming: false, messages: [{ seq: 1, ts: "2026-01-01T00:00:00Z", role: "user", text: "hello" }] } },
        streamingByKey: {},
      });
    });
    await act(async () =>
      root.render(
        <SlashCommandMenu root="/ws" query="handoff" left={0} onSelect={onSelect} onClose={vi.fn()} />,
      ),
    );
    row = await clickHandoff();
    expect(row.querySelector('[data-disabled="true"]')).toBeNull();
    expect(onSelect).toHaveBeenCalledOnce();
    expect(onSelect.mock.calls[0][0].name).toBe("handoff");
  });
});
