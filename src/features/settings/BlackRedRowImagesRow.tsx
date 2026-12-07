import { useRef, useState } from "react";
import { useTranslation } from "react-i18next";
import Trash2 from "lucide-react/dist/esm/icons/trash-2";
import Upload from "lucide-react/dist/esm/icons/upload";
import X from "lucide-react/dist/esm/icons/x";

import { Button } from "@/components/base/buttons/button";
import type { AppSettings } from "@/lib/ipc";
import { isWeb, pickFiles } from "@/lib/platform";
import { BACKDROP_IMAGE_EXTENSIONS, backdropErrorMessage } from "./backdrop";
import {
  applyBlackRedRowImages,
  BLACK_RED_ROW_IMAGES_MAX,
  normalizeBlackRedRowImages,
  validateAndImportBlackRedRowImages,
} from "./black-red-row-art";

function fileNameOf(path: string): string {
  return path.split(/[\\/]/).filter(Boolean).pop() ?? path;
}

/**
 * Local multi-image pool for the Black & Red Collage selected sidebar row.
 * Rendered inside AppearanceCard only on desktop when `black-red` is active.
 */
export function BlackRedRowImagesRow({
  settings,
  onSaveImages,
  onError,
}: {
  settings: AppSettings;
  onSaveImages: (images: string[]) => Promise<boolean>;
  onError: (msg: string | null) => void;
}) {
  const { t } = useTranslation();
  const [operation, setOperation] = useState<"import" | "save" | null>(null);
  const operationInFlight = useRef(false);
  const [notice, setNotice] = useState<string | null>(null);

  if (isWeb) return null;

  const images = normalizeBlackRedRowImages(settings.blackRedSelectedRowImages);
  const atLimit = images.length >= BLACK_RED_ROW_IMAGES_MAX;
  const busy = operation !== null;

  const runOperation = async (kind: "import" | "save", run: () => Promise<void>) => {
    if (operationInFlight.current) return;
    operationInFlight.current = true;
    setOperation(kind);
    try {
      await run();
    } catch (error) {
      onError(backdropErrorMessage(error, t));
    } finally {
      operationInFlight.current = false;
      setOperation(null);
    }
  };

  const handleImport = () => {
    if (atLimit) return;
    return runOperation("import", async () => {
      const picked = await pickFiles(t("settings.blackRedRowImagesPickTitle"), [
        {
          name: t("settings.chatBackdropImageFilter"),
          extensions: [...BACKDROP_IMAGE_EXTENSIONS],
        },
      ]);
      if (picked.length === 0) return;

      const result = await validateAndImportBlackRedRowImages(images, picked);
      const notices: string[] = [];
      if (result.failedCount > 0) {
        notices.push(
          t("settings.blackRedRowImagesSkippedNotice", { failed: result.failedCount }),
        );
      }
      if (result.truncatedCount > 0) {
        notices.push(
          t("settings.blackRedRowImagesCappedNotice", {
            max: BLACK_RED_ROW_IMAGES_MAX,
            truncated: result.truncatedCount,
          }),
        );
      }

      if (result.addedCount > 0) {
        const saved = await onSaveImages(result.images);
        if (saved) {
          applyBlackRedRowImages(result.images);
          onError(null);
          setNotice(notices.length > 0 ? notices.join(" ") : null);
        }
      } else if (result.firstError) {
        setNotice(null);
        onError(backdropErrorMessage(result.firstError, t));
      } else {
        onError(null);
        setNotice(notices.length > 0 ? notices.join(" ") : null);
      }
    });
  };

  const saveGallery = (next: string[]) => runOperation("save", async () => {
    if (!(await onSaveImages(next))) return;
    applyBlackRedRowImages(next);
    setNotice(null);
    onError(null);
  });

  const description =
    images.length > 0
      ? t("settings.blackRedRowImagesCountDesc", {
          count: images.length,
          max: BLACK_RED_ROW_IMAGES_MAX,
        })
      : t("settings.blackRedRowImagesDesc", { max: BLACK_RED_ROW_IMAGES_MAX });

  return (
    <div
      data-black-red-row-images-setting=""
      className="flex w-full flex-col border-b border-separator-border pr-2.5 last:border-b-0"
    >
      <div className="flex min-h-[52px] w-full items-center justify-between gap-4 py-2.5">
        <div className="flex min-w-0 flex-col">
          <p className="text-body-regular text-text-primary">{t("settings.blackRedRowImages")}</p>
          <p className="truncate text-body-2-regular text-text-secondary" title={description}>
            {description}
          </p>
        </div>
        <div className="flex shrink-0 flex-wrap items-center justify-end gap-2">
          <Button
            size="small"
            variant="secondary"
            leadingIcon={Upload}
            disabled={busy || atLimit}
            onClick={() => void handleImport()}
          >
            {operation === "import"
              ? t("settings.blackRedRowImagesImporting")
              : images.length > 0
                ? t("settings.blackRedRowImagesAdd")
                : t("settings.blackRedRowImagesImport")}
          </Button>
          <Button
            size="small"
            variant="secondary"
            leadingIcon={Trash2}
            disabled={busy || images.length === 0}
            onClick={() => void saveGallery([])}
          >
            {t("settings.blackRedRowImagesClear")}
          </Button>
        </div>
      </div>
      {(images.length > 0 || notice) && (
        <div className="flex flex-col gap-2 pb-2.5">
          {notice && (
            <p className="text-caption-1-regular text-text-warning-primary" role="status">
              {notice}
            </p>
          )}
          {images.length > 0 && (
            <div
              data-black-red-row-images-list=""
              className="flex max-h-24 flex-wrap gap-1.5 overflow-y-auto"
            >
              {images.map((path) => {
                const name = fileNameOf(path);
                return (
                  <span
                    key={path}
                    title={path}
                    className="inline-flex max-w-44 items-center gap-1 rounded-md border border-border-button-default bg-background-secondary-default px-2 py-0.5 text-caption-1-regular text-text-secondary"
                  >
                    <span className="truncate">{name}</span>
                    <button
                      type="button"
                      disabled={busy}
                      aria-label={t("settings.blackRedRowImagesRemoveItem", { name })}
                      title={t("settings.blackRedRowImagesRemoveItem", { name })}
                  onClick={() => void saveGallery(images.filter((item) => item !== path))}
                      className="inline-flex size-3.5 shrink-0 cursor-pointer items-center justify-center rounded-xs text-foreground-icon-tertiary hover:bg-background-tertiary-default hover:text-foreground-icon-primary focus-visible:outline-2 focus-visible:outline-border-focus-ring disabled:pointer-events-none disabled:opacity-40"
                    >
                      <X className="size-2.5" aria-hidden />
                    </button>
                  </span>
                );
              })}
            </div>
          )}
        </div>
      )}
    </div>
  );
}
