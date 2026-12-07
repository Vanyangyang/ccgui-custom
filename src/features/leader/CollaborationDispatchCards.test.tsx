import { act } from "react";
import { createRoot, type Root } from "react-dom/client";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import { CollaborationDispatchCards, type CollaborationDispatchCard } from "./CollaborationDispatchCards";
import type { ActiveSession } from "@/features/chat/store";
import i18n from "@/lib/i18n";
import dispatchFixture from "../../../tests/fixtures/collaboration-dispatch.json";

const mock = vi.hoisted(() => ({ invoke: vi.fn(), listen: vi.fn(), isWeb: false }));
vi.mock("@/lib/transport", () => ({ invoke: mock.invoke, listen: mock.listen, get isWeb() { return mock.isWeb; } }));
const active: ActiveSession = { engine: "codex", sessionId: "main", workspacePath: "G:/plan" };
const card: CollaborationDispatchCard = dispatchFixture;
let node: HTMLDivElement;
let root: Root;
let changed: () => void;
let stop: ReturnType<typeof vi.fn>;
const render = async (value: ActiveSession | null = active) => { await act(async () => root.render(<CollaborationDispatchCards active={value} />)); };
const button = (key: string) => [...node.querySelectorAll("button")].find((item) => item.textContent === i18n.t(`collaborationDispatch.${key}`))!;
const edit = async (index: number, text: string) => {
  const input = node.querySelectorAll<HTMLInputElement | HTMLTextAreaElement>("input, textarea")[index];
  await act(async () => {
    Object.getOwnPropertyDescriptor(input instanceof HTMLTextAreaElement ? HTMLTextAreaElement.prototype : HTMLInputElement.prototype, "value")!.set!.call(input, text);
    input.dispatchEvent(new Event("input", { bubbles: true }));
  });
};
function deferred<T>() {
  let resolve!: (value: T) => void;
  const promise = new Promise<T>((done) => { resolve = done; });
  return { promise, resolve };
}

beforeEach(() => {
  (globalThis as { IS_REACT_ACT_ENVIRONMENT?: boolean }).IS_REACT_ACT_ENVIRONMENT = true;
  mock.isWeb = false;
  mock.invoke.mockReset(); mock.listen.mockReset();
  stop = vi.fn();
  mock.listen.mockImplementation(async (_name, handler) => { changed = handler; return stop; });
  mock.invoke.mockImplementation(async (command) => command === "collaboration_dispatch_cards" ? [card] : undefined);
  node = document.createElement("div"); document.body.append(node); root = createRoot(node);
});
afterEach(async () => { await act(async () => root.unmount()); node.remove(); delete (globalThis as { IS_REACT_ACT_ENVIRONMENT?: boolean }).IS_REACT_ACT_ENVIRONMENT; });

describe("human collaboration dispatch cards", () => {
  it("leaves the conversation rail empty when the host has no pending cards", async () => {
    mock.invoke.mockResolvedValue([]);
    await render();
    expect(node.childNodes.length).toBe(0);
  });
  it("reads host cards by session and treats event payloads only as invalidations", async () => {
    await render();
    expect(mock.listen).toHaveBeenCalledWith("collaboration://dispatch-changed", expect.any(Function));
    expect(mock.invoke).toHaveBeenCalledWith("collaboration_dispatch_cards", { engine: "codex", sessionId: "main" });
    expect(node.textContent).toContain("Exact content 中文🙂");
    await act(async () => changed());
    expect(mock.invoke.mock.calls.filter(([name]) => name === "collaboration_dispatch_cards")).toHaveLength(2);
    expect(mock.invoke.mock.calls.some(([name]) => name === "collaboration_resolve_dispatch")).toBe(false);
  });

  it("retains manual workspace, goal and acceptance after failure and refresh, then retries explicitly", async () => {
    await render();
    await edit(0, "G:/unregistered"); await edit(1, "Edited 中文 goal\nsecond line"); await edit(2, "Exact acceptance");
    mock.invoke.mockImplementation(async (name) => {
      if (name === "collaboration_dispatch_cards") return [card];
      throw new Error("write unavailable");
    });
    await act(async () => button("dispatch").click());
    expect(node.querySelector('[role="alert"]')?.textContent).toContain("write unavailable");
    await act(async () => changed());
    expect([...node.querySelectorAll<HTMLInputElement | HTMLTextAreaElement>("input, textarea")].map((input) => input.value)).toEqual(["G:/unregistered", "Edited 中文 goal\nsecond line", "Exact acceptance"]);
    mock.invoke.mockResolvedValue(undefined);
    await act(async () => button("dispatch").click());
    expect(mock.invoke).toHaveBeenLastCalledWith("collaboration_resolve_dispatch", {
      cardId: "card-1", decision: "dispatch", workspacePath: "G:/unregistered", goal: "Edited 中文 goal\nsecond line", acceptance: "Exact acceptance",
    });
    expect(node.querySelector('[data-testid="collaboration-dispatch-card"]')).toBeNull();
  });

  it("blocks duplicate decisions synchronously and binds allow-once to the host card", async () => {
    const pending = deferred<void>();
    await render();
    mock.invoke.mockImplementation(() => pending.promise);
    await act(async () => { button("allowOnce").click(); button("allowOnce").click(); });
    expect(mock.invoke.mock.calls.filter(([name]) => name === "collaboration_resolve_dispatch")).toHaveLength(1);
    expect(mock.invoke).toHaveBeenLastCalledWith("collaboration_resolve_dispatch", expect.objectContaining({ cardId: card.id, decision: "allowOnce" }));
    expect([...node.querySelectorAll("button")].every((item) => item.disabled)).toBe(true);
    await act(async () => pending.resolve());
  });

  it("requires explicit target selection when ownership is unknown and never offers unsupported exceptions", async () => {
    mock.invoke.mockResolvedValue([{ ...card, targetWorkspace: null, canAllowOnce: false, writePreview: undefined }]);
    await render();
    expect(button("dispatch").disabled).toBe(true);
    expect(button("allowOnce")).toBeUndefined();
    await edit(0, "G:/manual");
    expect(button("dispatch").disabled).toBe(false);
    await act(async () => button("dismiss").click());
    expect(mock.invoke).toHaveBeenLastCalledWith("collaboration_resolve_dispatch", expect.objectContaining({ decision: "dismiss" }));
  });

  it("disables the exact write if the user changes the proposed workspace", async () => {
    await render();
    await edit(0, "G:/another-workspace");
    expect(button("allowOnce").disabled).toBe(true);
    expect(button("dispatch").disabled).toBe(false);
  });

  it("ignores late session reads and cleans up subscriptions when switching conversations", async () => {
    const old = deferred<CollaborationDispatchCard[]>();
    mock.invoke.mockImplementation((_name, args) => args.sessionId === "main" ? old.promise : Promise.resolve([]));
    await render();
    await render({ ...active, sessionId: "next" });
    expect(stop).toHaveBeenCalledTimes(1);
    await act(async () => old.resolve([card]));
    expect(node.textContent).toBe("");
  });

  it("ignores out-of-order invalidation reads and foreign-session cards", async () => {
    await render();
    const old = deferred<CollaborationDispatchCard[]>();
    mock.invoke.mockReturnValueOnce(old.promise).mockResolvedValueOnce([{ ...card, sessionId: "foreign" }]);
    await act(async () => { changed(); changed(); });
    await act(async () => old.resolve([card]));
    expect(node.textContent).toBe("");
  });

  it("exposes failed reads with a retry action and releases late subscription setup", async () => {
    mock.invoke.mockRejectedValueOnce(new Error("offline"));
    await render();
    expect(node.textContent).toContain("offline");
    await act(async () => button("retry").click());
    expect(node.querySelector('[data-testid="collaboration-dispatch-card"]')).not.toBeNull();
    const setup = deferred<() => void>();
    mock.listen.mockReturnValueOnce(setup.promise);
    await render({ ...active, sessionId: "next" });
    await render(null);
    const lateStop = vi.fn();
    await act(async () => setup.resolve(lateStop));
    expect(lateStop).toHaveBeenCalledOnce();
  });

  it("does not expose desktop authority through web sessions", async () => {
    mock.isWeb = true;
    await render();
    expect(mock.invoke).not.toHaveBeenCalled(); expect(mock.listen).not.toHaveBeenCalled();
  });
});
