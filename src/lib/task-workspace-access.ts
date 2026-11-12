import { invoke, isWeb } from "./transport";

export interface TaskAccessWorkspace {
  id: string;
  path: string;
  label: string;
  available: boolean;
  reason: string | null;
  targetAllowed: boolean;
  targetReason: string | null;
}
export interface TaskWorkspaceGrant {
  id: string;
  parentWorkspaceId: string;
  parentPath: string;
  targetWorkspaceId: string;
  targetPath: string;
  createdAt: number;
  available: boolean;
  reason: string | null;
}
export interface TaskWorkspaceAccessCatalog {
  workspaces: TaskAccessWorkspace[];
  grants: TaskWorkspaceGrant[];
}
function localInvoke<T>(command: string, args?: Record<string, unknown>): Promise<T> {
  if (isWeb) return Promise.reject(new Error("Task workspace access is available only on the local desktop"));
  return invoke<T>(command, args);
}
export const taskWorkspaceAccess = {
  list: () => localInvoke<TaskWorkspaceAccessCatalog>("list_task_workspace_access"),
  grant: (parentWorkspaceId: string, targetWorkspaceId: string) =>
    localInvoke<{ granted: boolean; catalog: TaskWorkspaceAccessCatalog }>("grant_task_workspace_access", {
      request: { parentWorkspaceId, targetWorkspaceId },
    }),
  revoke: (grantId: string) => localInvoke<TaskWorkspaceAccessCatalog>("revoke_task_workspace_access", { grantId }),
};
