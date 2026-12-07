import { useTranslation } from "react-i18next";
import Columns2 from "lucide-react/dist/esm/icons/columns-2";
import Copy from "lucide-react/dist/esm/icons/copy";
import Link2 from "lucide-react/dist/esm/icons/link-2";
import MessageSquare from "lucide-react/dist/esm/icons/message-square";
import { ContextMenu, type ContextMenuEntry } from "@/components/context-menu";
import { resolveChatLinkInList, toChatLink, type ChatLinkTarget } from "@/lib/chatLinks";
import { useChatStore } from "@/features/chat/store";
import { dismissCenterSurfaces } from "@/features/chat/center-surfaces";
import { openSessionBeside } from "@/features/chat/split/store";
import { openChatLink } from "@/features/chat/chat-link-navigation";

export interface ChatLinkMenuState {
  x: number;
  y: number;
  href: string;
  target: ChatLinkTarget;
}

/**
 * Right-click menu for CC GUI internal conversation links (`ccgui://chat/...`):
 * - 打开对话 → jump to the conversation in the main area
 * - 在右侧分屏打开 → open the resolved conversation beside the active pane
 * - 复制对话链接 → canonical `ccgui://chat/<engine>/<session_id>` URL
 * - 复制 ID → native session id
 */
export function ChatLinkContextMenu({
  menu,
  onClose,
}: {
  menu: ChatLinkMenuState;
  onClose: () => void;
}) {
  const { t } = useTranslation();
  const resolution = resolveChatLinkInList(menu.target, useChatStore.getState().sessions);
  const resolved = resolution.kind === "found" ? resolution.session : null;

  const entries: ContextMenuEntry[] = [
    {
      id: "open-chat",
      label: t("chat.openChatLink"),
      icon: <MessageSquare className="size-4" aria-hidden />,
      onSelect: () => {
        void openChatLink(menu.href);
      },
    },
    ...(resolved
      ? [
          {
            id: "split-right",
            label: t("chat.splitRight"),
            icon: <Columns2 className="size-4" aria-hidden />,
            onSelect: () => {
              dismissCenterSurfaces();
              openSessionBeside(
                {
                  engine: resolved.engine,
                  sessionId: resolved.sessionId,
                  workspacePath: resolved.workspacePath,
                },
                "right",
              );
            },
          },
        ]
      : []),
    {
      id: "copy-chat-link",
      label: t("chat.copySessionLink"),
      icon: <Link2 className="size-4" aria-hidden />,
      onSelect: () => {
        const canonical = resolved ? toChatLink(resolved.engine, resolved.sessionId) : menu.href;
        void navigator.clipboard.writeText(canonical).catch(() => {});
      },
    },
    {
      id: "copy-session-id",
      label: t("chat.copySessionId"),
      icon: <Copy className="size-4" aria-hidden />,
      onSelect: () => {
        const id = resolved ? resolved.sessionId : menu.target.sessionId;
        void navigator.clipboard.writeText(id).catch(() => {});
      },
    },
  ];

  return (
    <ContextMenu
      x={menu.x}
      y={menu.y}
      ariaLabel={resolved ? (resolved.customTitle || resolved.title || resolved.sessionId) : menu.href}
      entries={entries}
      onClose={onClose}
    />
  );
}
