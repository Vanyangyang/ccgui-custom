import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import { sessionKey, useChatStore, type ActiveSession } from "@/features/chat/store";
import { registerLeaderBranchesReader } from "@/features/chat/components/child-service-tier";
import type { LeaderBranch } from "@/features/leader/types";
import { resolveSideLaunch } from "./launch";

vi.mock("@/lib/ipc", () => ({ ipc: {} }));

const parent: ActiveSession = { engine: "codex", sessionId: "parent", workspacePath: "C:/fixture" };

beforeEach(() => {
  registerLeaderBranchesReader(() => []);
  useChatStore.setState({
    openTabs: [parent],
    engines: [],
    bySession: {},
    permission: "auto",
    models: {},
    efforts: {},
    providers: {},
    defaultClaudeUltracode: false,
    codexServiceTier: null,
  });
});

afterEach(() => {
  registerLeaderBranchesReader(() => []);
});

describe("Sidechat parent launch permission", () => {
  it("reads the current parent permission for every send without keeping a separate preference", () => {
    for (const permission of ["auto", "manual", "plan", "bypass"] as const) {
      useChatStore.setState({ permission });
      expect(resolveSideLaunch(parent)?.parentPermission).toBe(permission);
    }
  });

  it("uses the same engine-supported fallback as the parent conversation", () => {
    useChatStore.setState({ permission: "manual", engines: [{ id: "agy", permissions: ["auto", "plan", "bypass"] } as ReturnType<typeof useChatStore.getState>["engines"][number]] });
    expect(resolveSideLaunch({ ...parent, engine: "agy" })?.parentPermission).toBe("auto");
    expect(resolveSideLaunch(null)).toBeNull();
  });

  it("inherits Claude ultracode from session override or global default", () => {
    const claudeParent: ActiveSession = { engine: "claude", sessionId: "c-parent", workspacePath: "C:/fixture" };
    const key = sessionKey("claude", "c-parent", "C:/fixture");
    useChatStore.setState({ openTabs: [claudeParent], defaultClaudeUltracode: true });
    expect(resolveSideLaunch(claudeParent)?.claudeUltracode).toBe(true);
    useChatStore.setState({
      bySession: {
        [key]: { claudeUltracode: false } as ReturnType<typeof useChatStore.getState>["bySession"][string],
      },
    });
    expect(resolveSideLaunch(claudeParent)?.claudeUltracode).toBe(false);
    expect(resolveSideLaunch(parent)?.claudeUltracode).toBeUndefined();
  });

  it("inherits managed Codex child service tier and clamps ultrafast on custom channels", () => {
    const managedParent: ActiveSession = {
      engine: "codex",
      sessionId: "child-codex",
      workspacePath: "C:/fixture",
    };
    const key = sessionKey("codex", "child-codex", "C:/fixture");
    registerLeaderBranchesReader(() => [{
      id: "branch-1",
      engine: "codex",
      sessionId: "child-codex",
      workspacePath: "C:/fixture",
      state: "running",
    } as LeaderBranch]);
    useChatStore.setState({
      openTabs: [managedParent],
      codexServiceTier: "priority",
      bySession: {
        [key]: { codexServiceTier: "ultrafast" } as ReturnType<typeof useChatStore.getState>["bySession"][string],
      },
    });
    expect(resolveSideLaunch(managedParent)?.codexServiceTierOverride).toBe("ultrafast");

    useChatStore.setState({ providers: { codex: "custom-relay" } });
    expect(resolveSideLaunch(managedParent)?.codexServiceTierOverride).toBe("default");

    useChatStore.setState({ bySession: {} });
    expect(resolveSideLaunch(managedParent)?.codexServiceTierOverride).toBe("default");

    // Non-managed Codex parent defers to global setting rather than forcing an override.
    expect(resolveSideLaunch(parent)?.codexServiceTierOverride).toBeUndefined();
  });
});
