import { describe, expect, it } from "vitest";
import type { EngineInfo, Workspace } from "@/lib/ipc";
import {
  deniedEnginesForWorkspacePath,
  isPathDeniedForEngine,
  isSessionHiddenForEngine,
  normalizeWorkspaceDeniedEngines,
  pickAllowedEngineForWorkspace,
} from "./workspace-engine-access";

const workspaces: Workspace[] = [
  { id: "ws-secret", path: "G:\\Private\\Vault", name: "Vault", lastOpenedAt: null, sortOrder: null, groupId: null },
  {
    id: "ws-secret-wt",
    path: "G:\\Private\\Vault-wt",
    name: "Vault-wt",
    parentId: "ws-secret",
    lastOpenedAt: null,
    sortOrder: null,
    groupId: null,
  },
  { id: "ws-open", path: "G:\\Public\\App", name: "App", lastOpenedAt: null, sortOrder: null, groupId: null },
];

const engines: EngineInfo[] = [
  { id: "claude", available: true, enabled: true } as EngineInfo,
  { id: "codex", available: true, enabled: true } as EngineInfo,
  { id: "agy", available: true, enabled: true } as EngineInfo,
];

describe("workspace-engine-access", () => {
  it("normalizes engine IDs, deduplicates, and drops empty entries", () => {
    expect(
      normalizeWorkspaceDeniedEngines({
        " ws-1 ": ["Claude", " claude ", "CODEX", ""],
        "ws-empty": ["  "],
        "   ": ["claude"],
      }),
    ).toEqual({
      "ws-1": ["claude", "codex"],
    });
  });

  it("hides exact workspace, subdirectories, child worktrees, and sidebar-moved sessions from denied engines", () => {
    const deniedMap = { "ws-secret": ["claude"] };

    expect(isPathDeniedForEngine("claude", "g:/private/vault/", workspaces, deniedMap)).toBe(true);
    expect(isPathDeniedForEngine("claude", "G:\\Private\\Vault\\sub\\dir", workspaces, deniedMap)).toBe(true);
    expect(isPathDeniedForEngine("claude", "G:/Private/Vault-wt", workspaces, deniedMap)).toBe(true);
    expect(isPathDeniedForEngine("claude", "G:/Private/Vault2", workspaces, deniedMap)).toBe(false);
    expect(isPathDeniedForEngine("claude", "G:/Public/App", workspaces, deniedMap)).toBe(false);
    expect(isPathDeniedForEngine("codex", "G:/Private/Vault", workspaces, deniedMap)).toBe(false);

    // Session executed in Vault -> hidden from Claude even if moved elsewhere in sidebar
    expect(
      isSessionHiddenForEngine(
        "claude",
        { workspacePath: "G:\\Private\\Vault", sidebarWorkspacePath: "G:\\Public\\App" },
        workspaces,
        deniedMap,
      ),
    ).toBe(true);

    // Session moved into Vault in sidebar -> hidden from Claude
    expect(
      isSessionHiddenForEngine(
        "claude",
        { workspacePath: "G:\\Public\\App", sidebarWorkspacePath: "G:/Private/Vault" },
        workspaces,
        deniedMap,
      ),
    ).toBe(true);

    // Unrelated engine still sees the session
    expect(
      isSessionHiddenForEngine(
        "codex",
        { workspacePath: "G:\\Private\\Vault", sidebarWorkspacePath: null },
        workspaces,
        deniedMap,
      ),
    ).toBe(false);
  });

  it("computes denied engines per workspace path including worktree inheritance and picks allowed fallback", () => {
    const deniedMap = { "ws-secret": ["claude"] };

    expect([...deniedEnginesForWorkspacePath("G:/Private/Vault", workspaces, deniedMap)]).toEqual([
      "claude",
    ]);
    expect([...deniedEnginesForWorkspacePath("G:/Private/Vault-wt", workspaces, deniedMap)]).toEqual([
      "claude",
    ]);
    expect([...deniedEnginesForWorkspacePath("G:/Public/App", workspaces, deniedMap)]).toEqual([]);

    expect(
      pickAllowedEngineForWorkspace("claude", "G:\\Private\\Vault", engines, workspaces, deniedMap),
    ).toBe("codex");
    expect(
      pickAllowedEngineForWorkspace("claude", "G:\\Public\\App", engines, workspaces, deniedMap),
    ).toBe("claude");
  });

  it("propagates denial across multi-hop cross-workspace collaboration descendants", () => {
    const deniedMap = { "ws-secret": ["claude"] };
    const branches = [
      {
        parentEngine: "codex",
        parentSessionId: "root-secret",
        parentWorkspacePath: "G:\\Private\\Vault",
        workspacePath: "G:\\Public\\App",
        engine: "codex",
        sessionId: "hop1-in-open",
      },
      {
        parentEngine: "codex",
        parentSessionId: "hop1-in-open",
        parentWorkspacePath: "G:\\Public\\App",
        workspacePath: "G:\\Public\\App",
        engine: "agy",
        sessionId: "hop2-in-open",
      },
    ];

    expect(
      isSessionHiddenForEngine(
        "claude",
        { engine: "codex", sessionId: "hop1-in-open", workspacePath: "G:\\Public\\App" },
        workspaces,
        deniedMap,
        branches,
      ),
    ).toBe(true);
    expect(
      isSessionHiddenForEngine(
        "claude",
        { engine: "agy", sessionId: "hop2-in-open", workspacePath: "G:\\Public\\App" },
        workspaces,
        deniedMap,
        branches,
      ),
    ).toBe(true);
    expect(
      isSessionHiddenForEngine(
        "claude",
        { engine: "codex", sessionId: "unrelated-open", workspacePath: "G:\\Public\\App" },
        workspaces,
        deniedMap,
        branches,
      ),
    ).toBe(false);
  });
});
