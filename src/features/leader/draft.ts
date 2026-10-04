import { isWeb } from "@/lib/transport";
import type { Workspace } from "@/lib/ipc";

/** Draft intent is available only to local, registered Claude/Codex chats. */
export function canStartDraftLeader(engine: string, workspacePath: string, workspaces: Workspace[]) {
  const workspace = workspaces.find((w) => w.path === workspacePath);
  return !isWeb && ["claude", "codex"].includes(engine) && !!workspace &&
    !(workspace.meta && "wsl" in workspace.meta) &&
    (/^[A-Za-z]:[\\/]/.test(workspacePath) || workspacePath.startsWith("/"));
}
