import type { Workspace } from "@/lib/ipc";
import { isWindowsWorkspacePath, sameLeaderWorkspace } from "./workspace-path";

/** Draft intent is available only to local, registered Claude/Codex chats. */
export function canStartDraftLeader(engine: string, workspacePath: string, workspaces: Workspace[]) {
  const workspace = workspaces.find((w) => sameLeaderWorkspace(w.path, workspacePath));
  return ["claude", "codex"].includes(engine) && !!workspace &&
    !(workspace.meta && "wsl" in workspace.meta) &&
    (isWindowsWorkspacePath(workspacePath) || workspacePath.startsWith("/"));
}
