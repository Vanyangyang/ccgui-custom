import Globe from "lucide-react/dist/esm/icons/globe";
import MessageSquarePlus from "lucide-react/dist/esm/icons/message-square-plus";
import Plus from "lucide-react/dist/esm/icons/plus";
import { useCallback, useRef, useState } from "react";
import { useTranslation } from "react-i18next";
import { ContextMenu } from "@/components/context-menu";
import { useOptionalSplitDrag } from "../split/drag";
import { SessionTab, type SessionTabItem } from "./SessionTab";
import { useTabDragReorder } from "./use-tab-drag-reorder";
import { useTabStripChrome } from "./use-tab-strip-chrome";
import { TabStripContextMenu } from "./TabStripContextMenu";

export type { SessionTabItem };

interface SessionTabStripProps {
  tabs: SessionTabItem[];
  activeKey: string | null;
  onSelect: (key: string) => void;
  onClose: (key: string) => void;
  /** Tab right-click menu entry: close every tab. Omit to hide the menu. */
  onCloseAll?: () => void;
  /** Tab right-click menu entry: close every tab but the one in view. */
  onCloseInactive?: () => void;
  closeLabel: string;
  /** Drag-reorder: dragged tab key dropped before/after a target tab key. */
  onReorder?: (draggedKey: string, targetKey: string, before: boolean) => void;
  /** Invoked by the trailing "+" button; omit to hide it. */
  onNew?: () => void;
  /** "+" button right-click menu entry: open a browser tab. When set, the
   *  button's context menu offers 新建会话 and 新建浏览器; left-click stays
   *  onNew. Right-clicking the strip's blank area opens the same menu. */
  onNewBrowser?: () => void;
  /** False while the bottom drawer is collapsed. */
  visible?: boolean;
}

/**
 * The on-demand strip for open conversations and other center views.
 * Vertical wheel deltas scroll tabs horizontally.
 */
export function SessionTabStrip({
  tabs,
  activeKey,
  onSelect,
  onClose,
  onCloseAll,
  onCloseInactive,
  closeLabel,
  onReorder,
  onNew,
  onNewBrowser,
  visible = true,
}: SessionTabStripProps) {
  const scrollRef = useRef<HTMLDivElement>(null);
  const { t } = useTranslation();
  // 页签向上拖出底栏 = 拖到对话区分屏（横向仍是排序）。没有分屏 provider 时
  // （独立渲染/测试）保持原行为。
  const splitDrag = useOptionalSplitDrag();
  const handleDragOut = useCallback(
    (tab: SessionTabItem, event: PointerEvent) => {
      if (!splitDrag || !tab.session || event.pointerType === "touch") return false;
      // 交接发生在 pointermove 上：那里 `button` 是 -1（“没有按键变化”），
      // 按拖拽起点重建一个显式的左键事件，拖拽层才认。
      splitDrag.startDrag(
        { kind: "session", session: tab.session, label: tab.label },
        {
          button: 0,
          clientX: event.clientX,
          clientY: event.clientY,
          pointerType: event.pointerType,
        },
      );
      return true;
    },
    [splitDrag],
  );
  const { dropTarget, suppressClickRef, handleTabPointerDown } = useTabDragReorder(
    visible ? onReorder : undefined,
    visible && splitDrag ? handleDragOut : undefined,
  );
  const [menu, setMenu] = useState<{ x: number; y: number } | null>(null);
  // "+" button right-click menu (新建会话 / 新建浏览器), separate anchor
  // state from the tab menu.
  const [newMenu, setNewMenu] = useState<{ x: number; y: number } | null>(null);
  const { handleTabListKeyDown } = useTabStripChrome({
    scrollRef,
    activeKey: visible ? activeKey : null,
    tabCount: tabs.length,
  });

  return (
    <div
      data-tab-strip=""
      className="flex h-10 shrink-0 items-center border-t border-separator-border bg-[color:var(--color-tabstrip-bg)] select-none"
    >
      <div
        ref={scrollRef}
        data-tab-scroller=""
        onKeyDown={handleTabListKeyDown}
        onContextMenu={
          onNew && onNewBrowser
            ? (e) => {
                // 空白区域右键：与“+”按钮同一菜单。落在标签或“+”上的
                // contextmenu 由各自处理器接管（且标签菜单会
                // preventDefault），这里只认直接命中容器本身的事件。
                if (e.defaultPrevented || e.target !== e.currentTarget) return;
                e.preventDefault();
                setNewMenu({ x: e.clientX, y: e.clientY });
              }
            : undefined
        }
        className="group scrollbar-none flex min-w-0 flex-1 items-center overflow-x-auto px-2"
      >
      <div role="tablist" aria-label={t("chat.openPages")} className="flex min-w-0 items-center gap-1">
      {tabs.map((tab) => (
        <SessionTab
          key={tab.key}
          tab={tab}
          isActive={tab.key === activeKey}
          dragged={dropTarget?.draggedKey === tab.key}
          dropBefore={dropTarget?.key === tab.key ? dropTarget.before : null}
          closeLabel={closeLabel}
          onShowMenu={onCloseAll || onCloseInactive ? setMenu : undefined}
          onSelect={onSelect}
          onClose={onClose}
          onPointerDown={visible && (onReorder || splitDrag) ? handleTabPointerDown(tab) : undefined}
          suppressClickRef={suppressClickRef}
        />
      ))}
      </div>
      {onNew && (
        <button
          type="button"
          aria-label={t("chat.newChat")}
          title={t("chat.newChat")}
          onClick={onNew}
          onContextMenu={
            onNewBrowser
              ? (e) => {
                  e.preventDefault();
                  setNewMenu({ x: e.clientX, y: e.clientY });
                }
              : undefined
          }
          className="ml-1 flex h-7 w-7 shrink-0 items-center justify-center rounded-lg text-foreground-icon-tertiary opacity-0 transition-opacity hover:bg-background-secondary-hover hover:text-foreground-icon-primary focus-visible:opacity-100 group-hover:opacity-100"
        >
          <Plus className="size-4" aria-hidden />
        </button>
      )}
      </div>
      <TabStripContextMenu
        menu={menu}
        onCloseAll={onCloseAll}
        onCloseInactive={onCloseInactive}
        onDismiss={() => setMenu(null)}
      />
      {newMenu && onNewBrowser && onNew && (
        <ContextMenu
          x={newMenu.x}
          y={newMenu.y}
          ariaLabel={t("chat.newChat")}
          entries={[
            {
              id: "new-session",
              label: t("chat.newSession"),
              icon: <MessageSquarePlus className="size-4" aria-hidden />,
              onSelect: onNew,
            },
            {
              id: "new-browser",
              label: t("chat.newBrowser"),
              icon: <Globe className="size-4" aria-hidden />,
              onSelect: onNewBrowser,
            },
          ]}
          onClose={() => setNewMenu(null)}
        />
      )}
    </div>
  );
}
