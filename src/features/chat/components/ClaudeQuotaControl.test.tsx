import { act } from "react";
import { createRoot } from "react-dom/client";
import { expect, it, vi } from "vitest";
import i18n from "@/lib/i18n";
import { ipc } from "@/lib/ipc";
import { ClaudeQuotaControl } from "./ClaudeQuotaStatus";
vi.mock("@/lib/transport", () => ({ isWeb: false }));

vi.mock("@/lib/ipc", () => ({ ipc: {
  getCliConfig: vi.fn(async () => ({ claude: { claudeProfiles: [
    { id: "__claude_profile__a", name: "Account A", directory: "/a" },
    { id: "__claude_profile__b", name: "Account B", directory: "/b" },
  ], claudeAccountDrafts: [
    { id: "pending", name: "Pending account", directory: "/pending" },
  ] } })),
  claudeQuotaRead: vi.fn(async () => ({ status: "unavailable", windows: {} })),
  setCurrentProvider: vi.fn(), rememberSessionProvider: vi.fn(),
} }));
vi.mock("@/lib/events", () => ({ listenClaudeQuotaChanged: vi.fn(async () => () => {}) }));
Object.assign(globalThis, { IS_REACT_ACT_ENVIRONMENT: true });

it("selects quota accounts independently and follows conversation changes by default", async () => {
  await i18n.changeLanguage("en");
  const container = document.createElement("div"); document.body.appendChild(container);
  const root = createRoot(container);
  try {
    await act(async () => root.render(<ClaudeQuotaControl providerId="__claude_profile__a" workspacePath="C:/work" />));
    expect(ipc.claudeQuotaRead).toHaveBeenLastCalledWith(expect.objectContaining({ providerId: "__claude_profile__a", cacheOnly: true }));
    await act(async () => root.render(<ClaudeQuotaControl providerId="__claude_profile__b" workspacePath="C:/work" />));
    expect(ipc.claudeQuotaRead).toHaveBeenLastCalledWith(expect.objectContaining({ providerId: "__claude_profile__b" }));
    await act(async () => container.querySelector("button")!.click());
    const select = document.querySelector("select")!;
    expect([...select.options].map(option => option.text)).toEqual(["Follow this conversation", "Local account", "Account A", "Account B"]);
    for (const id of ["__claude_profile__a", "__local_settings_json__", "__claude_profile__b"]) {
      await act(async () => { select.value = id; select.dispatchEvent(new Event("change", { bubbles: true })); });
      expect(ipc.claudeQuotaRead).toHaveBeenLastCalledWith(expect.objectContaining({ providerId: id, cacheOnly: true, force: false }));
    }
    expect(ipc.setCurrentProvider).not.toHaveBeenCalled();
    expect(ipc.rememberSessionProvider).not.toHaveBeenCalled();
  } finally { await act(async () => root.unmount()); container.remove(); }
});

it("displays a custom local Claude account name in the quota selector", async () => {
  await i18n.changeLanguage("en");
  vi.mocked(ipc.getCliConfig).mockResolvedValueOnce({
    claude: {
      claudeLocalAccountName: "Main Personal",
      claudeProfiles: [{ id: "__claude_profile__a", name: "Account A", directory: "/a" }],
    },
  } as never);
  const container = document.createElement("div"); document.body.appendChild(container);
  const root = createRoot(container);
  try {
    await act(async () => root.render(<ClaudeQuotaControl providerId="__local_settings_json__" workspacePath="C:/work" />));
    await act(async () => container.querySelector("button")!.click());
    const select = document.querySelector("select")!;
    expect([...select.options].map(option => option.text)).toEqual(["Follow this conversation", "Main Personal", "Account A"]);
  } finally { await act(async () => root.unmount()); container.remove(); }
});
