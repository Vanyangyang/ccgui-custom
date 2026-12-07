import { beforeEach, expect, it, vi } from "vitest";
import { ipc } from "@/lib/ipc";
import { useChatStore } from "./store";
import { sessionKey } from "./store/persistence";
import { EMPTY_SESSION } from "./store/stream";

vi.mock("@/lib/ipc", () => ({ ipc: {
  setCurrentProvider: vi.fn(async () => {}),
  rememberSessionProvider: vi.fn(async () => {}),
} }));

const tab = { engine: "codex", sessionId: null, workspacePath: "/ws", provider: "old" };
beforeEach(() => {
  vi.resetAllMocks();
  useChatStore.setState({ active: tab, openTabs: [tab], providers: { codex: "old" }, actionError: null });
});

it("preserves the old selection when the backend refuses a channel switch", async () => {
  vi.mocked(ipc.setCurrentProvider).mockRejectedValueOnce("migration conflict");
  await useChatStore.getState().setProvider("codex", "new");
  expect(useChatStore.getState().providers.codex).toBe("old");
  expect(useChatStore.getState().active?.provider).toBe("old");
  expect(useChatStore.getState().actionError).toBe("migration conflict");
});

it("does not stamp a different tab after a delayed successful switch", async () => {
  let resolve!: () => void;
  vi.mocked(ipc.setCurrentProvider).mockImplementationOnce(() => new Promise<void>((done) => { resolve = done; }));
  const pending = useChatStore.getState().setProvider("codex", "new");
  expect(useChatStore.getState().providers.codex).toBe("old");
  const other = { ...tab, workspacePath: "/other", provider: "other" };
  useChatStore.setState({ active: other, openTabs: [tab, other] });
  resolve();
  await pending;
  expect(useChatStore.getState().providers.codex).toBe("new");
  expect(useChatStore.getState().active?.provider).toBe("other");
});

it("binds managed profiles only to a Claude draft and leaves global defaults unchanged", async () => {
  const draft = { engine: "claude", sessionId: null, workspacePath: "/ws", provider: "__local_settings_json__" };
  useChatStore.setState({ active: draft, openTabs: [draft], providers: { claude: "__local_settings_json__" } });
  await useChatStore.getState().setProvider("claude", "__claude_profile__a");
  expect(useChatStore.getState().active?.provider).toBe("__claude_profile__a");
  expect(useChatStore.getState().providers.claude).toBe("__local_settings_json__");
  await useChatStore.getState().setProvider("claude", "custom-api");
  expect(useChatStore.getState().active?.provider).toBe("custom-api");
  expect(ipc.setCurrentProvider).not.toHaveBeenCalled();
  expect(ipc.rememberSessionProvider).not.toHaveBeenCalled();
});

it("requires an explicit Claude draft before selecting a managed profile", async () => {
  await useChatStore.getState().setProvider("claude", "__claude_profile__a");
  expect(ipc.setCurrentProvider).not.toHaveBeenCalled();
  expect(useChatStore.getState().active).toEqual(tab);
  expect(useChatStore.getState().actionError).toBeTruthy();
});

it.each([
  ["__local_settings_json__", "__claude_profile__a"],
  ["__claude_profile__a", "__local_settings_json__"],
  ["__claude_profile__a", "__claude_profile__b"],
])("refuses existing-session rebinding from %s to %s", async (from, to) => {
  const active = { engine: "claude", sessionId: "existing", workspacePath: "/ws" };
  const key = sessionKey(active.engine, active.sessionId, active.workspacePath);
  useChatStore.setState({ active, openTabs: [active], bySession: { [key]: { ...EMPTY_SESSION, activeProvider: from } } });
  await useChatStore.getState().setProvider("claude", to);
  expect(ipc.rememberSessionProvider).not.toHaveBeenCalled();
  expect(useChatStore.getState().bySession[key].activeProvider).toBe(from);
  expect(useChatStore.getState().actionError).toBeTruthy();
});
