import { useTranslation } from "react-i18next";
import type { TFunction } from "i18next";
import Archive from "lucide-react/dist/esm/icons/archive";
import ArrowRight from "lucide-react/dist/esm/icons/arrow-right";
import Columns2 from "lucide-react/dist/esm/icons/columns-2";
import Copy from "lucide-react/dist/esm/icons/copy";
import Link2 from "lucide-react/dist/esm/icons/link-2";
import Pencil from "lucide-react/dist/esm/icons/pencil";
import Rows2 from "lucide-react/dist/esm/icons/rows-2";
import Trash2 from "lucide-react/dist/esm/icons/trash-2";
import { toChatLink } from "@/lib/chatLinks";
import {
  sessionMenuRegistry,
  useRegistry,
  type SessionMenuItemDef,
  type SessionMenuTarget,
} from "@ccgui/plugin-sdk";
import { ContextMenu, type ContextMenuEntry } from "@/components/context-menu";
import type { ThreadAction } from "@/components/application/ai-chat/sidebar-types";
import { openSessionBeside, sessionFromThreadId } from "@/features/chat/split/store";
import { sessionKey, useChatStore } from "@/features/chat/store";
import { useLeaderStore, manageLeader, branchDeletionState } from "@/features/leader/store";
import {
  effectiveGroupAnchor,
  findExplicitGroupWithLeaderTree,
  groupHasActiveDelegation,
  isExplicitGroupMember,
  useChatGroupStore,
} from "@/features/leader/chat-groups";
import { isLeaderGroupMember, parentWorkspacePath } from "@/features/leader/types";
import { isManagedLeaderSession } from "@/features/leader/event-state";
import { parentOfBranch } from "@/features/leader/tree";
import type { SessionMeta } from "@/lib/ipc";
import { isLocalSidebarWorkspace } from "./session-sidebar-workspace-dialog";
import { workspaceCatalogPathKey } from "@/lib/workspace-path";

export interface ThreadMenuState {
  x: number;
  y: number;
  threadId: string;
  workspacePath?: string;
}

type MenuEntry = ContextMenuEntry | "separator";

/** Join non-empty entry groups with a separator between each. */
function joinSections(sections: MenuEntry[][]): MenuEntry[] {
  const entries: MenuEntry[] = [];
  for (const section of sections) {
    if (section.length === 0) continue;
    if (entries.length > 0) entries.push("separator");
    entries.push(...section);
  }
  return entries;
}

// threadId 约定为 "<engine>/<sessionId>"（侧栏行 id），引擎段不含 "/"。
function parseThreadTarget(threadId: string): SessionMenuTarget | null {
  const slash = threadId.indexOf("/");
  return slash > 0
    ? { engine: threadId.slice(0, slash), sessionId: threadId.slice(slash + 1) }
    : null;
}

/** Host entries: rename/copy in one group, delete in its own (separated) group. */
function buildHostSections({
  threadId,
  isDraft,
  canHandoff,
  handoffDisabled,
  t,
  onThreadAction,
  onCopyId,
  protectedFromDeletion,
}: {
  threadId: string;
  isDraft: boolean;
  canHandoff: boolean;
  handoffDisabled: boolean;
  t: TFunction;
  onThreadAction?: (id: string, action: ThreadAction) => void;
  onCopyId?: (id: string) => void;
  protectedFromDeletion?: boolean;
}): MenuEntry[][] {
  const actions: MenuEntry[] = [];
  if (onThreadAction && canHandoff) {
    actions.push({
      id: "handoff",
      label: t("chat.sidebarHandoffSession"),
      icon: <ArrowRight className="size-4" aria-hidden />,
      disabled: handoffDisabled,
      title: handoffDisabled ? t("chat.handoffWhileStreaming") : undefined,
      onSelect: () => onThreadAction(threadId, "handoff"),
    });
  }
  if (onThreadAction && !isDraft) {
    actions.push({
      id: "rename",
      label: t("chat.renameSession"),
      icon: <Pencil className="size-4" aria-hidden />,
      onSelect: () => onThreadAction(threadId, "rename"),
    });
  }
  if (onCopyId && !isDraft) {
    actions.push({
      id: "copy-id",
      label: t("chat.copySessionId"),
      icon: <Copy className="size-4" aria-hidden />,
      onSelect: () => onCopyId(threadId),
    });
    const parsedTarget = parseThreadTarget(threadId);
    if (parsedTarget) {
      actions.push({
        id: "copy-link",
        label: t("chat.copySessionLink"),
        icon: <Link2 className="size-4" aria-hidden />,
        onSelect: () => {
          void navigator.clipboard
            .writeText(toChatLink(parsedTarget.engine, parsedTarget.sessionId))
            .catch(() => {});
        },
      });
    }
  }
  if (onThreadAction && !isDraft && !protectedFromDeletion) {
    actions.push({
      id: "archive",
      label: t("chat.archiveSession"),
      icon: <Archive className="size-4" aria-hidden />,
      onSelect: () => onThreadAction(threadId, "archive"),
    });
  }
  const danger: MenuEntry[] = onThreadAction && !protectedFromDeletion
    ? [
        {
          id: "delete",
          label: t("chat.deleteSession"),
          icon: <Trash2 className="size-4" aria-hidden />,
          danger: true,
          onSelect: () => onThreadAction(threadId, "delete"),
        },
      ]
    : [];
  return [actions, danger];
}

/** 插件追加行（ctx.ui.registerSessionMenuItem）：label 是 thunk，
 *  语言切换即时重命名；run 收到菜单所在的会话。 */
function buildPluginEntries(
  defs: readonly SessionMenuItemDef[],
  target: SessionMenuTarget | null,
): MenuEntry[] {
  if (!target) return [];
  return defs.map((def) => {
    const Icon = def.icon;
    return {
      id: def.id,
      label: def.label(),
      icon: Icon ? <Icon className="size-4" aria-hidden /> : null,
      danger: def.danger,
      onSelect: () => def.run(target),
    };
  });
}

/** 会话行的分屏入口：等价于把这个会话拖到聚焦格的左/右侧或上/下侧。 */
function buildSplitEntries(threadId: string, t: TFunction): MenuEntry[] {
  const session = sessionFromThreadId(threadId);
  if (!session) return [];
  return [
    {
      id: "split-right",
      label: t("chat.splitRight"),
      icon: <Columns2 className="size-4" aria-hidden />,
      onSelect: () => openSessionBeside(session, "right"),
    },
    {
      id: "split-down",
      label: t("chat.splitDown"),
      icon: <Rows2 className="size-4" aria-hidden />,
      onSelect: () => openSessionBeside(session, "bottom"),
    },
  ];
}

/**
 * Right-click menu for sidebar session rows. Chrome (portal anchoring,
 * viewport clamping, Escape/outside dismissal) comes from the shared
 * ContextMenu; this component only owns the session action entries.
 * Rename/delete reuse the hover-icon funnel (the page's prompt/confirm
 * dialogs); copy writes the session id to the clipboard.
 */
export function ThreadContextMenu({
  menu,
  onClose,
  onThreadAction,
  onCopyId,
  auxiliary,
  onSetAuxiliary,
  onSidebarWorkspace,
}: {
  menu: ThreadMenuState;
  onClose: () => void;
  onThreadAction?: (id: string, action: ThreadAction) => void;
  onCopyId?: (id: string) => void;
  auxiliary?: boolean;
  onSetAuxiliary?: (id: string, auxiliary: boolean) => void;
  onSidebarWorkspace?: (session: SessionMeta) => void;
}) {
  const { t } = useTranslation();
  const pluginDefs = useRegistry(sessionMenuRegistry);
  const isDraft = menu.threadId.startsWith("new:") || menu.threadId.startsWith("leader-branch:");
  const snapshot = useLeaderStore((s) => s.snapshot);
  const busy = useLeaderStore((s) => s.busy);
  const chatGroups = useChatGroupStore((s) => s.snapshot);
  const groupBusy = useChatGroupStore((s) => s.busy);
  const chat = useChatStore();
  const candidates = chat.sessions.filter((m) => `${m.engine}/${m.sessionId}` === menu.threadId);
  const meta = menu.workspacePath ? candidates.find((m) => m.workspacePath === menu.workspacePath) : candidates.length === 1 ? candidates[0] : undefined;
  const branch = snapshot.branches.find((b) => b.state !== "reclaimed" && (b.sessionId ? `${b.engine}/${b.sessionId}` : `leader-branch:${b.id}`) === menu.threadId);
  const target = parseThreadTarget(menu.threadId);
  const parentBranch = snapshot.branches.find((b) => `${b.parentEngine}/${b.parentSessionId}` === menu.threadId);
  const workspacePath = menu.workspacePath ?? meta?.workspacePath ?? branch?.workspacePath ?? (parentBranch ? parentWorkspacePath(parentBranch) : undefined);
  const identity = target && workspacePath != null ? { ...target, workspacePath } : null;
  const managed = !!identity && isLeaderGroupMember(snapshot, identity);
  const explicitGroup = identity ? findExplicitGroupWithLeaderTree(chatGroups, snapshot, identity) : undefined;
  const isExplicitAttached = !!identity && isExplicitGroupMember(chatGroups, identity);
  const inGroup = managed || !!explicitGroup;
  const groupAnchor = identity && inGroup ? effectiveGroupAnchor(chatGroups, snapshot, identity) : null;
  const isAnchor = !!identity && !!groupAnchor && groupAnchor.engine === identity.engine && groupAnchor.sessionId === identity.sessionId;
  const anchorBlocked = !!identity && inGroup && groupHasActiveDelegation(chatGroups, snapshot, identity);
  const leaderEntries: MenuEntry[] = [];
  if (branch) leaderEntries.push({ id: "leader-parent", icon: null, label: t("leader.goParent"), onSelect: () => {
    const parent = parentOfBranch(branch);
    void useChatStore.getState().selectSession(parent.engine, parent.sessionId, parent.workspacePath);
  } });
  if (branch && !branch.sessionId) leaderEntries.push({
    id: "leader-manage", icon: null, label: t("leader.manage"),
    onSelect: () => manageLeader(parentOfBranch(branch), branch.id),
  });
  const deletion = branch ? branchDeletionState(snapshot, branch.id, chat) : null;
  if (branch && deletion?.available) leaderEntries.push({
    id: "leader-delete-branch", icon: <Trash2 className="size-4" aria-hidden />, danger: true,
    label: t(deletion.branches.length > 1 ? "leader.deleteSubtree" : "leader.deleteBranch"),
    disabled: busy || deletion.active, title: deletion.active ? t("leader.deleteBranchIdle") : undefined,
    onSelect: () => useLeaderStore.setState({ deletingBranch: { parent: parentOfBranch(branch), branchId: branch.id }, error: null }),
  });
  if (identity && !meta?.remote && !isDraft && ["claude", "codex", "agy", "cursor"].includes(identity.engine)) {
    if (inGroup) {
      leaderEntries.push({ id: "leader-manage", icon: null, label: t("leader.manage"), onSelect: () => manageLeader(identity) });
      if (!isAnchor) {
        leaderEntries.push({
          id: "chat-group-set-anchor",
          icon: null,
          label: t("leader.setAsAnchor"),
          disabled: busy || groupBusy || anchorBlocked,
          title: anchorBlocked ? t("leader.setAnchorBlocked") : undefined,
          onSelect: () => {
            void useChatGroupStore.getState().setAnchor({
              groupId: explicitGroup?.id,
              currentAnchor: groupAnchor ?? undefined,
              newAnchor: identity,
            }).catch(() => {});
          },
        });
      }
      if (isExplicitAttached && explicitGroup && !branch) {
        leaderEntries.push({
          id: "chat-group-remove-member",
          icon: null,
          label: t("leader.removeMember"),
          disabled: busy || groupBusy,
          onSelect: () => {
            void useChatGroupStore.getState().removeMember(explicitGroup.id, identity).catch(() => {});
          },
        });
      }
      if (isAnchor && (explicitGroup || (!branch && managed))) {
        leaderEntries.push({ id: "leader-archive-group", icon: <Archive className="size-4" aria-hidden />, label: t("leader.archiveGroup"), disabled: busy || groupBusy, onSelect: () => manageLeader(identity) });
      }
      if (!branch && managed) {
        // Whole-group deletion remains gated to managed leader roots with an explicit confirmation dialog.
        leaderEntries.push({ id: "leader-delete-group", icon: <Trash2 className="size-4" aria-hidden />, label: t("leader.deleteGroup"), danger: true, disabled: busy || groupBusy, onSelect: () => manageLeader(identity) });
      }
    } else {
      leaderEntries.push({
        id: "chat-group-create",
        icon: null,
        label: t("leader.createGroup"),
        disabled: busy || groupBusy,
        onSelect: () => manageLeader(identity),
      });
    }
  }

  const sessionStateKey = meta
    ? sessionKey(meta.engine, meta.sessionId, meta.workspacePath)
    : target && workspacePath
      ? sessionKey(target.engine, target.sessionId, workspacePath)
      : menu.threadId;
  const handoffDisabled = Boolean(
    chat.streamingByKey[sessionStateKey] ||
    chat.streamingByKey[menu.threadId] ||
    chat.bySession[sessionStateKey]?.streaming ||
    chat.bySession[sessionStateKey]?.draftLaunching,
  );
  const hostSections = buildHostSections({
    threadId: menu.threadId,
    isDraft,
    canHandoff: !isDraft && !meta?.remote && !meta?.auxiliaryKind,
    handoffDisabled,
    t,
    onThreadAction,
    onCopyId,
    protectedFromDeletion: managed || !!branch || isManagedLeaderSession(menu.threadId),
  });
  const pluginSection =
    pluginDefs.length > 0 && !isDraft
      ? buildPluginEntries(pluginDefs, target && workspacePath ? { ...target, workspacePath } : target)
      : [];
  const entries = joinSections([
    buildSplitEntries(menu.threadId, t),
    meta && !isDraft && !meta.remote && !meta.auxiliaryKind
      && chat.workspaces.some((w) => workspaceCatalogPathKey(w.path) === workspaceCatalogPathKey(meta.workspacePath) && isLocalSidebarWorkspace(w))
      && onSidebarWorkspace ? [{
      id: "sidebar-workspace", icon: null, label: t("chat.sidebarWorkspace"),
      onSelect: () => onSidebarWorkspace(meta),
    }] : [],
    auxiliary !== undefined && onSetAuxiliary ? [{
      id: "auxiliary-classification", icon: null,
      label: t(auxiliary ? "chat.moveToOrdinarySessions" : "chat.moveToAuxiliaryTasks"),
      onSelect: () => onSetAuxiliary(menu.threadId, !auxiliary),
    }] : [],
    ...hostSections,
    leaderEntries,
    pluginSection,
  ]);

  return (
    <ContextMenu
      x={menu.x}
      y={menu.y}
      ariaLabel={menu.threadId}
      entries={entries}
      onClose={onClose}
    />
  );
}
