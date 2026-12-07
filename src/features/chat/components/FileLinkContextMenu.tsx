import { useTranslation } from "react-i18next";
import FileText from "lucide-react/dist/esm/icons/file-text";
import FolderOpen from "lucide-react/dist/esm/icons/folder-open";
import Link2 from "lucide-react/dist/esm/icons/link-2";
import Chrome from "lucide-react/dist/esm/icons/chrome";
import Play from "lucide-react/dist/esm/icons/play";
import { ContextMenu, type ContextMenuEntry } from "@/components/context-menu";
import { ipc } from "@/lib/ipc";
import { useFilesStore } from "@/features/files/store";
import { resolveChatProjectFileLink } from "@/features/chat/project-file-links";
import { isDesktopVideoLink, openVideoFileLink } from "@/features/chat/video-file-links";
import { toLocalFileUrl } from "@/lib/fileLinks";
import { errorText } from "@/lib/errors";
import {
  OPEN_APP_ICONS,
  OPEN_APP_TARGETS,
  openPathInTarget,
  openLocalFileInChrome,
  readSelectedOpenAppId,
} from "@/features/open-app/open-app";

export interface FileLinkMenuState {
  x: number;
  y: number;
  /** Path or local file URL as written in the message (may be workspace-relative). */
  path: string;
  /** Absolute path, or null when unresolvable (`~/`, `../`, empty). */
  resolvedPath: string | null;
  /** Session workspace root — anchors the async existence/index fallback
   *  (see resolveChatFileLink). */
  workspacePath: string;
}

/**
 * Right-click menu for chat file links (the green dotted-underline paths in
 * markdown). Chrome (portal anchoring, viewport clamping, Escape/outside
 * dismissal) comes from the shared ContextMenu; this component only owns the
 * file-link entry list:
 *
 * - 打开文件 → center-area editor tab, or the default application for videos
 * - 打开方式 → Windows application picker for videos
 * - 在 <app> 中打开 → the header's selected "open with" target (VS Code,
 *   Cursor, IDEA); when that target is the file manager this entry *is* the
 *   reveal action, matching the reference app
 * - 在访达/资源管理器中显示 → OS file manager
 * - 复制链接 → file:// URL for absolute paths, raw path otherwise
 *
 * HTML links also offer Chrome independently of the selected editor. Chrome
 * launch failures use the existing global alert so closing the menu cannot
 * hide a missing-installation or launch error.
 */
export function FileLinkContextMenu({
  menu,
  onClose,
}: {
  menu: FileLinkMenuState;
  onClose: () => void;
}) {
  const { t } = useTranslation();

  const target =
    OPEN_APP_TARGETS.find((candidate) => candidate.id === readSelectedOpenAppId()) ??
    OPEN_APP_TARGETS[0];

  const isMac = navigator.platform.includes("Mac");
  const isWindows = navigator.platform.includes("Win");
  const revealLabel = isMac
    ? t("files.revealInFinder")
    : isWindows
      ? t("files.revealInExplorer")
      : t("files.revealInFileManager");

  const resolved = menu.resolvedPath;
  const isVideo = isDesktopVideoLink(resolved);
  const isHtml = resolved !== null && /\.html?$/i.test(resolved);
  const openInChrome = async () => {
    try {
      const path = await resolveChatProjectFileLink(menu.path, menu.workspacePath);
      if (!path) throw new Error(t("files.fileLinkUnresolved"));
      await openLocalFileInChrome(path);
    } catch (error) {
      window.alert(t("files.openInChromeFailed", { error: errorText(error) }));
    }
  };
  // The sync `resolved` gates an entry (instant feedback); the async resolver
  // upgrades it to the path actually on disk before the action runs — a link
  // whose file sits nested below the workspace root would otherwise open
  // nothing. Resolving can reject only by returning null, so `act` is total.
  const act = (run: (path: string) => void) => {
    void resolveChatProjectFileLink(menu.path, menu.workspacePath).then((path) => {
      if (path) run(path);
    });
  };
  const revealEntry: ContextMenuEntry = {
    id: "reveal",
    label: revealLabel,
    icon: <FolderOpen className="size-4" aria-hidden />,
    disabled: !resolved,
    onSelect: () =>
      act((path) => {
        void ipc.revealInFileManager(path).catch(() => {});
      }),
  };

  const entries: ContextMenuEntry[] = [
    {
      id: "open-file",
      label: isVideo ? t("files.openInDefaultApp") : t("files.openFile"),
      icon: isVideo ? <Play className="size-4" aria-hidden /> : <FileText className="size-4" aria-hidden />,
      disabled: !resolved,
      onSelect: () => {
        if (isVideo) void openVideoFileLink(menu.path, menu.workspacePath);
        else act((path) => { void useFilesStore.getState().openFile(path); });
      },
    },
    ...(isVideo && isWindows ? [{
      id: "open-with",
      label: t("files.openWith"),
      icon: <FolderOpen className="size-4" aria-hidden />,
      onSelect: () => { void openVideoFileLink(menu.path, menu.workspacePath, true); },
    }] : []),
    ...(isHtml ? [{
      id: "open-in-chrome",
      label: t("files.openInApp", { app: "Chrome" }),
      icon: <Chrome className="size-4" aria-hidden />,
      onSelect: () => { void openInChrome(); },
    }] : []),
    target.kind === "finder"
      ? revealEntry
      : {
          id: "open-in-app",
          label: t("files.openInApp", { app: target.label }),
          icon: <img src={OPEN_APP_ICONS[target.id]} alt="" className="size-4 rounded-[3px]" />,
          disabled: !resolved,
          onSelect: () =>
            act((path) => {
              void openPathInTarget(path, target).catch(() => {});
            }),
        },
    ...(target.kind === "finder" ? [] : [revealEntry]),
    {
      id: "copy-link",
      label: t("files.copyLink"),
      icon: <Link2 className="size-4" aria-hidden />,
      onSelect: () =>
        act((path) => {
          const link = toLocalFileUrl(path) ?? path;
          void navigator.clipboard.writeText(link).catch(() => {});
        }),
    },
  ];

  return (
    <ContextMenu
      x={menu.x}
      y={menu.y}
      ariaLabel={menu.path}
      entries={entries}
      onClose={onClose}
    />
  );
}
