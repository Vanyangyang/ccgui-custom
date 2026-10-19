import { act, createRef } from "react";
import { createRoot, type Root } from "react-dom/client";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import { useComposerActions } from "./use-composer-actions";
import { sessionKey, useChatStore } from "../store";
import { EMPTY_SESSION } from "../store/stream";
import { useSlashCommandStore } from "@/components/application/ai-chat/slash-commands";
import { buildInteractiveAnswerPrompt } from "@/features/interactive-answer/prompt";
import type { ComposerInputHandle } from "@/components/application/ai-chat/ai-chat-composer";

vi.mock("@/lib/transport", () => ({ isWeb: false, invoke: vi.fn(), listen: vi.fn(async () => () => {}), webToken: null }));
const original = useChatStore.getState();
const sends = vi.fn(async () => {}), queues = vi.fn(), steer = vi.fn(async () => {}), errors = vi.fn();
let root: Root, host: HTMLDivElement;
const tab = { engine: "codex", sessionId: "interactive-one", workspacePath: "/ui-fixture" };
const key = sessionKey(tab.engine, tab.sessionId, tab.workspacePath);
function Harness({ engine = "codex", busy = false, text = "/ui 做一个预算表", images = [] as string[] }) {
  const active = { ...tab, engine };
  const actions = useComposerActions({ active, sessionKey: sessionKey(engine, tab.sessionId, tab.workspacePath), streaming: busy,
    images, clearImages: vi.fn(), captureImageSubmission: () => vi.fn(), importImageFiles: vi.fn(), supportsImages: true,
    composerInputRef: createRef<ComposerInputHandle>() });
  return <><button onClick={() => actions.submit(text)}>submit</button><button onClick={() => actions.queue(text)}>queue</button></>;
}
beforeEach(() => {
  Object.assign(globalThis, { IS_REACT_ACT_ENVIRONMENT: true });
  vi.clearAllMocks(); useSlashCommandStore.setState({ byRoot: {} });
  useChatStore.setState({ ...original, active: tab, openTabs: [tab], drafts: { [key]: "/ui 做一个预算表" }, bySession: { [key]: { ...EMPTY_SESSION } },
    streamingByKey: {}, send: sends, queueMessage: queues, sendWhileBusy: steer, setSessionError: errors });
  host = document.createElement("div"); document.body.append(host); root = createRoot(host);
});
afterEach(async () => { await act(async () => root.unmount()); host.remove(); useChatStore.setState(original, true); });
async function click(props: Parameters<typeof Harness>[0] = {}, queue = false) {
  await act(async () => root.render(<Harness {...props} />));
  await act(async () => host.querySelectorAll("button")[queue ? 1 : 0].click());
}

describe("GPT interactive request dispatch", () => {
  it("uses the existing Codex send with attachments and per-request instructions", async () => {
    await click({ images: ["/fixture/image.png"] });
    expect(sends).toHaveBeenCalledOnce();
    expect(sends.mock.calls[0]).toEqual([buildInteractiveAnswerPrompt("做一个预算表"), ["/fixture/image.png"], undefined, tab]);
    expect(queues).not.toHaveBeenCalled();
  });
  it("keeps the same request in the existing busy queue or steer route", async () => {
    await click({ busy: true }, true);
    expect(queues).toHaveBeenCalledWith(buildInteractiveAnswerPrompt("做一个预算表"), [], undefined, tab);
    await click({ busy: true });
    expect(steer).toHaveBeenCalledWith(buildInteractiveAnswerPrompt("做一个预算表"), [], undefined, tab);
    expect(sends).not.toHaveBeenCalled();
  });
  it("does not consume an empty task or send through another engine", async () => {
    await click({ text: "/ui" });
    expect(errors).toHaveBeenCalled(); expect(sends).not.toHaveBeenCalled();
    const claude = { ...tab, engine: "claude" };
    await act(async () => useChatStore.setState({ active: claude, openTabs: [claude] }));
    await click({ engine: "claude" });
    expect(sends).not.toHaveBeenCalled();
    expect(useChatStore.getState().drafts[key]).toBe("/ui 做一个预算表");
  });
  it("preserves ordinary messages and user-defined /ui commands", async () => {
    await click({ text: "普通消息" });
    expect(sends).toHaveBeenLastCalledWith("普通消息", [], undefined, tab);
    useSlashCommandStore.setState({ byRoot: { [tab.workspacePath]: { entries: [{ name: "ui", description: null, source: "workspace", kind: "command" }], status: "ready", fetchedAt: 0 } } });
    await click();
    expect(sends).toHaveBeenLastCalledWith("/ui 做一个预算表", [], undefined, tab);
  });
});
