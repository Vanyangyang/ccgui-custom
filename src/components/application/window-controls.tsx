import { useEffect, useState, type ReactNode } from "react";
import { getCurrentWindow } from "@tauri-apps/api/window";
import Copy from "lucide-react/dist/esm/icons/copy";
import Minus from "lucide-react/dist/esm/icons/minus";
import Square from "lucide-react/dist/esm/icons/square";
import X from "lucide-react/dist/esm/icons/x";
import { useTranslation } from "react-i18next";

import { cx } from "@/utils/cx";

const buttonClass = cx(
  "flex h-6 w-8 cursor-pointer items-center justify-center rounded text-foreground-icon-secondary",
  "transition-colors duration-150 hover:bg-background-secondary-hover hover:text-foreground-icon-primary active:bg-background-tertiary-hover motion-reduce:transition-none",
  "focus-visible:outline-2 focus-visible:-outline-offset-1 focus-visible:outline-border-focus-ring",
);
const iconClass = "pointer-events-none size-3.5";

/** App toolbar for an undecorated Windows window. */
export function WindowTitlebar({ children }: { children?: ReactNode }) {
  return (
    <div
      data-window-titlebar=""
      data-tauri-drag-region="deep"
      className="flex h-10 shrink-0 items-center gap-1 border-b border-separator-border bg-background-secondary-default px-3 select-none"
    >
      {children}
      <WindowControls />
    </div>
  );
}

/** Window buttons for the undecorated Windows main window. */
function WindowControls() {
  const { t } = useTranslation();
  const [maximized, setMaximized] = useState(false);

  useEffect(() => {
    const win = getCurrentWindow();
    let alive = true;
    const refresh = () => {
      win
        .isMaximized()
        .then((max) => {
          if (alive) setMaximized(max);
        })
        .catch(() => {});
    };
    refresh();
    const unlisten = win.onResized(refresh);
    return () => {
      alive = false;
      unlisten.then((fn) => fn()).catch(() => {});
    };
  }, []);

  const minimizeLabel = t("window.minimize");
  const maximizeLabel = t(maximized ? "window.restore" : "window.maximize");
  const closeLabel = t("window.close");
  const MaximizeIcon = maximized ? Copy : Square;

  return (
    <div
      role="group"
      aria-label={t("window.controls")}
      data-window-controls=""
      className="ms-auto flex shrink-0 items-center gap-1"
      onDoubleClick={(e) => e.stopPropagation()}
    >
      <button
        type="button"
        data-window-action="minimize"
        aria-label={minimizeLabel}
        title={minimizeLabel}
        onClick={() => void getCurrentWindow().minimize()}
        className={buttonClass}
      >
        <Minus className={iconClass} aria-hidden />
      </button>
      <button
        type="button"
        data-window-action="maximize"
        aria-label={maximizeLabel}
        title={maximizeLabel}
        onClick={() => void getCurrentWindow().toggleMaximize()}
        className={buttonClass}
      >
        <MaximizeIcon className={iconClass} aria-hidden />
      </button>
      <button
        type="button"
        data-window-action="close"
        aria-label={closeLabel}
        title={closeLabel}
        onClick={() => void getCurrentWindow().close()}
        className={cx(buttonClass, "hover:text-text-error-primary")}
      >
        <X className={iconClass} aria-hidden />
      </button>
    </div>
  );
}
