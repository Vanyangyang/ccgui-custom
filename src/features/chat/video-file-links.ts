import i18n from "@/lib/i18n";
import { errorText } from "@/lib/errors";
import { ipc } from "@/lib/ipc";
import { isWeb } from "@/lib/transport";
import { resolveChatProjectFileLink } from "./project-file-links";

export function isDesktopVideoLink(path: string | null): boolean {
  // Keep the video extensions in sync with the native open_app command.
  return !isWeb && path !== null && /\.(mp4|m4v|mov|mkv|webm|avi|wmv|mpeg|mpg|m2ts|flv|ogv|3gp)$/i.test(path);
}

export async function openVideoFileLink(rawPath: string, workspacePath: string, chooseApp = false): Promise<void> {
  try {
    const path = await resolveChatProjectFileLink(rawPath, workspacePath);
    if (!path) throw new Error(i18n.t("files.fileLinkUnresolved"));
    await ipc.openLocalVideo(path, chooseApp);
  } catch (error) {
    window.alert(i18n.t("files.openVideoFailed", { error: errorText(error) }));
  }
}
