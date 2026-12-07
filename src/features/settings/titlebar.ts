import { useEffect, useState } from "react";
import { getCurrentWindow } from "@tauri-apps/api/window";

import { IS_WINDOWS, isWeb } from "@/lib/platform";

export type TitlebarStyle = "native" | "custom";

/** Read the current window decoration while a setting change may be pending a restart. */
export function useTitlebarStyle(): TitlebarStyle {
  const [style, setStyle] = useState<TitlebarStyle>("native");
  useEffect(() => {
    // 网页访问模式（Windows 浏览器）没有窗口 API，也不该出现自绘按钮。
    if (!IS_WINDOWS || isWeb) return;
    let alive = true;
    const readStyle = async () => {
      const decorated = await getCurrentWindow().isDecorated();
      if (alive && decorated === false) setStyle("custom");
    };
    void readStyle().catch(() => {});
    return () => {
      alive = false;
    };
  }, []);
  return style;
}

/** Windows 隐藏系统标题栏时，由应用顶栏显示窗口按钮。 */
export function needsWindowControls(style: TitlebarStyle): boolean {
  return IS_WINDOWS && !isWeb && style === "custom";
}
