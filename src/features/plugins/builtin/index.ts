import { isWeb } from "@/lib/transport";
import type { LoadablePlugin } from "../runtime/loader";
import { eventCalendarBuiltin } from "./event-calendar";

/** Builtin plugins ship compiled with the host and load through the normal
 *  PluginContext pipeline at bootstrap (enable/disable/reload/quarantine use the
 *  same plugins.json state records, source "builtin"). Third-party plugins still
 *  live outside the host tree (plan ADR-2/ADR-4).
 *
 *  事件日历只服务本地桌面主界面：Web 远程前端不登记它，因而既不激活、不在插件管理里出现，
 *  也不启动计时器或读写日历存储。 */
export const BUILTIN_PLUGINS: LoadablePlugin[] = isWeb ? [] : [eventCalendarBuiltin];
