import { ipc } from "@/lib/ipc";
import { toLocalFileUrl } from "@/lib/fileLinks";
import vscodeIcon from "@/assets/app-icons/vscode.png?url";
import cursorIcon from "@/assets/app-icons/cursor.png?url";
import ideaIcon from "@/assets/app-icons/idea.png?url";
import finderIcon from "@/assets/app-icons/finder.png?url";

/**
 * Curated "open with" targets for file links. Migrated from the legacy app's
 * preset catalog, trimmed to the four targets that made the cut: VS Code,
 * Cursor, IntelliJ IDEA and the OS file manager.
 */
export type OpenAppTarget = {
  id: string;
  label: string;
  kind: "app" | "finder";
  /** macOS `open -a` name; other platforms resolve a matching CLI binary. */
  appName: string | null;
};

export const OPEN_APP_TARGETS: readonly OpenAppTarget[] = [
  { id: "vscode", label: "VS Code", kind: "app", appName: "Visual Studio Code" },
  { id: "cursor", label: "Cursor", kind: "app", appName: "Cursor" },
  { id: "finder", label: "Finder", kind: "finder", appName: null },
  { id: "idea", label: "IntelliJ IDEA", kind: "app", appName: "IntelliJ IDEA" },
];

export const DEFAULT_OPEN_APP_ID = "vscode";

export const OPEN_APP_ICONS: Record<string, string> = {
  vscode: vscodeIcon,
  cursor: cursorIcon,
  idea: ideaIcon,
  finder: finderIcon,
};

export async function openPathInTarget(path: string, target: OpenAppTarget): Promise<void> {
  if (target.kind === "finder") {
    await ipc.revealInFileManager(path);
    return;
  }
  if (!target.appName) return;
  await ipc.openWorkspaceIn(path, { appName: target.appName });
}

/** Browser arguments use a file URL so #, % and spaces remain filename data. */
export async function openLocalFileInChrome(path: string): Promise<void> {
  const url = toLocalFileUrl(path);
  if (!url) throw new Error("Cannot resolve a local file URL");
  await ipc.openWorkspaceIn(url, { appName: "Google Chrome" });
}

// The default target follows the last choice saved by the former header menu.
const SELECTED_APP_KEY = "ccgui-next.openWorkspaceApp";

export function readSelectedOpenAppId(): string {
  const stored = localStorage.getItem(SELECTED_APP_KEY);
  return stored && OPEN_APP_TARGETS.some((target) => target.id === stored)
    ? stored
    : DEFAULT_OPEN_APP_ID;
}
