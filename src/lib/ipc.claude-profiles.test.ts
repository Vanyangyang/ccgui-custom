import { expect, it, vi } from "vitest";
const mocks = vi.hoisted(() => ({ native: vi.fn(async () => ({})), bridge: vi.fn(), web: false }));
vi.mock("@tauri-apps/api/core", () => ({ invoke: mocks.native }));
vi.mock("./transport", () => ({ invoke: mocks.bridge, listen: vi.fn(async () => () => {}), get isWeb() { return mocks.web; } }));
import { ipc, type ProviderSection } from "./ipc";

it("uses only native IPC for profile discovery and mutations", async () => {
  await ipc.claudeProfileDiscover();
  await ipc.claudeProfileCreate("A");
  await ipc.claudeProfileCheckLogin("a");
  await ipc.claudeProfileScan("C:/profiles");
  await ipc.claudeProfileRegister("C:/profiles/a", "A", false);
  await ipc.claudeProfileRegister("C:/profiles/new", "New", true);
  await ipc.claudeProfileOpenPowershell("__claude_profile__a");
  await ipc.claudeProfileOpenPowershell("__claude_profile__a", "setup-token");
  await ipc.claudeProfileLoginCommand("__claude_profile__a");
  await ipc.claudeProfileRename("__local_settings_json__", "Main");
  await ipc.claudeProfileForget("__claude_profile__a");
  await ipc.claudeProfileDiscardDraft("draft");
  expect(mocks.native.mock.calls).toEqual([
    ["claude_profile_discover", {}],
    ["claude_profile_create", { name: "A" }],
    ["claude_profile_check_login", { id: "a" }],
    ["claude_profile_scan", { directory: "C:/profiles" }],
    ["claude_profile_register", { directory: "C:/profiles/a", name: "A", create: false }],
    ["claude_profile_register", { directory: "C:/profiles/new", name: "New", create: true }],
    ["claude_profile_open_powershell", { id: "__claude_profile__a" }],
    ["claude_profile_open_powershell", { id: "__claude_profile__a", action: "setup-token" }],
    ["claude_profile_login_command", { id: "__claude_profile__a" }],
    ["claude_profile_rename", { id: "__local_settings_json__", name: "Main" }],
    ["claude_profile_forget", { id: "__claude_profile__a" }],
    ["claude_profile_discard_draft", { id: "draft" }],
  ]);
  expect(mocks.bridge).not.toHaveBeenCalled();
});

it("returns draft profiles unchanged and keeps the draft configuration separate", async () => {
  const draft = { id: "draft", name: "Draft", directory: "C:/draft" };
  const config: ProviderSection = { current: null, providers: {}, claudeProfiles: [], claudeAccountDrafts: [draft] };
  mocks.native.mockResolvedValueOnce(draft);
  await expect(ipc.claudeProfileCreate("Draft")).resolves.toEqual(draft);
  mocks.native.mockResolvedValueOnce(draft);
  await expect(ipc.claudeProfileRegister("C:/draft", "Draft", false)).resolves.toEqual(draft);
  expect(config.claudeProfiles).toEqual([]);
  expect(config.claudeAccountDrafts).toEqual([draft]);
});

it("rejects browser mutations without contacting either transport", async () => {
  mocks.native.mockClear(); mocks.bridge.mockClear(); mocks.web = true;
  try {
    await expect(ipc.claudeProfileDiscover()).rejects.toThrow("native protected app");
    await expect(ipc.claudeProfileCreate("A")).rejects.toThrow("native protected app");
    await expect(ipc.claudeProfileCheckLogin("a")).rejects.toThrow("native protected app");
    await expect(ipc.claudeProfileScan("C:/profiles")).rejects.toThrow("native protected app");
    await expect(ipc.claudeProfileRegister("C:/profiles/a", "A", false)).rejects.toThrow("native protected app");
    await expect(ipc.claudeProfileOpenPowershell("a")).rejects.toThrow("native protected app");
    await expect(ipc.claudeProfileOpenPowershell("a", "setup-token")).rejects.toThrow("native protected app");
    await expect(ipc.claudeProfileLoginCommand("a")).rejects.toThrow("native protected app");
    await expect(ipc.claudeProfileRename("__local_settings_json__", "Main")).rejects.toThrow("native protected app");
    await expect(ipc.claudeProfileForget("__claude_profile__a")).rejects.toThrow("native protected app");
    await expect(ipc.claudeProfileDiscardDraft("draft")).rejects.toThrow("native protected app");
    expect(mocks.native).not.toHaveBeenCalled();
    expect(mocks.bridge).not.toHaveBeenCalled();
  } finally { mocks.web = false; }
});
