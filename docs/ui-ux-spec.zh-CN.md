# CC GUI 界面与交互规范（UI/UX Spec）

> **定位与范围**：`src/{styles,components,features}` 共用视觉、交互、动作反馈、错误与破坏性操作基线，及 8 份业务域硬不变量索引（仅中文，以代码测试为准）。
> **门禁**：[ui-spec-contract.test.ts](../src/styles/ui-spec-contract.test.ts)（图标/`cx`/`forwardRef`）、[literal-keys.test.ts](../src/i18n/literal-keys.test.ts)（双语键/零硬编码中文）、[platform-build.test.ts](../tests/platform-build.test.ts)（禁内联脚本样式）、[doc-spec-contract.test.ts](../tests/doc-spec-contract.test.ts)（体量/双链/守卫/归档锁）。

## 按域硬不变量索引

按需打开所改模块对应域契约（`docs/specs/*.md`）：

| 域契约文档 | 核心内容 |
|---|---|
| [应用壳层与主题](specs/app-shell-and-themes.md) | 多预设、black-red 造型焦点、画布背景、搜索键盘、底栏标题栏、落焦互斥 |
| [对话与流式输出](specs/chat-and-streaming.md) | 流式收敛、旁聊批注、斜杠胶囊、输入预测、分屏边轨、TPS、/handoff、后台任务与操控 |
| [引擎与订阅额度](specs/engines-and-quotas.md) | 多引擎档位、AGY BYOK/512K、额度账号卡、Codex 归属/恢复/交接、ccusage 边界 |
| [主协任务与通信](specs/collaboration-and-tasks.md) | 主协角色/回流预算、确认窗挂载恢复、主会话续接、任务树/TTL、群组收件箱与成本批准 |
| [插件宿主与窗口](specs/plugins-and-windows.md) | 市场权限、独立窗滚动/更新前关闭、host:chat/tasks 附件、项目记忆、Handoff 桥与日历 |
| [工作区与工具链](specs/workspace-git-and-tools.md) | 多目录与引擎隔离、Worktree 进度/分级删除、预览终端链接、CLI 扩展/Skills/MCP 与标识 |
| [助手与桌面远程](specs/assistant-and-desktop.md) | 助手提醒与对抗旁白、桌宠穿透、操作引导、设置搜索/字体栈、⌘L 计时与远程 Web 同步 |
| [自更新与生命周期](specs/updates-and-lifecycle.md) | 运行中自更新与安全时机、状态栏核对、更新说明、单实例/快捷方式、防火墙代理与任务关机 |

> **冻结归档**：2026-12 拆分前原文见 [docs/archive/ui-ux-spec-2026-12/README.md](archive/ui-ux-spec-2026-12/README.md)（冻结只读、仅排障追源，不作现行依据）。

## 1. 设计基础

### 1.1 Token 优先

- 颜色/圆角/阴影/动效一律用 `src/styles/theme.css` 语义 token（`text-*`/`background-*`/`border-*`/`foreground-icon-*`/`notification-*`/`shadow-*`），禁写死色值或原始色阶。
- `data-theme-preset` 与 `data-accent` 经 `localStorage` 跨窗同步；`black-red` 与 `ConversationBackdrop` 见 [docs/specs/app-shell-and-themes.md](specs/app-shell-and-themes.md)。
- 排版用 `typography.css` 的 `text-*`，新增须同步登记 `src/utils/cx.ts`；关键帧动画定义在 `theme.css` `@theme`（如 `--animate-refresh-spin`），组件只引用动画名。

### 1.2 组件优先

- 控件优先 `src/components/base/*`（`Button`/`IconButton`/`Dropdown`/`Select`/`Input`/`Switch`/`Tooltip`）；自造须说明原因或沉淀回 base。
- 尺寸按组件定义（`Button` 36/32/24，`IconButton` 36/32）；动态图标用 `children` 覆盖，禁 `[&_svg]:animate-spin`。
- React 18 下 `base/*` 须 `forwardRef` 透传 DOM `ref`（守卫：`ui-spec-contract.test.ts`、`input.test.tsx`）。
- 图标按需具名导入 `lucide-react/dist/esm/icons/*`，禁新库/自绘 SVG；插件三处共用 `layout-grid`（`sidebar-chrome.tsx`、`use-chat-tabs.ts`、`PluginSettingsNavIcon.tsx`）。

### 1.3 文案与无障碍

- 可见文案取自 `src/i18n/{zh,en}.ts`，双语同步，禁硬编码中文。
- 图标按钮同配 `aria-label` 与 `title`，用动作名（"刷新"/"重新加载"）。
- `Tooltip` 仅用于解释/快捷键/多行说明，trigger 须为 react-aria 组件或 `Focusable`；触屏不可达，**关键信息禁只放 tooltip**。

### 1.4 展开 / 收起动效

- **推开兄弟内容的展开/收起禁条件渲染闪现**：用 `grid-template-rows: 1fr ⇄ 0fr`（禁 `max-height`/JS 量高），复用 `SidebarDisclosure`（`repo-tree.tsx`，300ms）或 `Collapsible`（`collapsible.tsx`）；仅转箭头（`rotate-90`）并同步 `aria-expanded`。
- **收起期间保持挂载**：`SIDEBAR_COLLAPSE_MS`（300ms）后卸载回收状态，期间加 `aria-hidden="true"` + `inert`。
- **列表行禁 `opacity` 淡出**（防合成残影）；`CollapsibleMessage` 不推开兄弟行不在此限。回归：`tests/browser/sidebar-collapse.html`、`ai-chat-sidebar.test.tsx`。

## 2. 通用交互状态

- 交互元素具五态：默认/hover/`focus-visible`（`ring-border-focus-ring`）/active/disabled；按钮走 `focus-visible`，输入框可用 `focus:border-border-focus-ring`。
- `disabled` 改光标（`cursor-not-allowed`/`cursor-default`）并降强调（`opacity-50`~`60` 或语义 token）。
- **异步防重入**：进行中禁用按钮或首行 `if (running) return`。
- **刷新反馈随视图清理**：`action-feedback.tsx` 卸载清定时器，晚到结果不得重建定时器或改旧视图。
- **反馈不改布局**：切图标时外层尺寸固定（`ActionFeedbackIcon` 以 `iconClassName` 同约束容器与图标）。
- **动效可降级**：过渡带 `motion-reduce:transition-none`；关键帧见 [§6](#6-待收敛)。
- **可折叠分组箭头尾随**：设置页分组（`settings-shell.tsx`）「标签 + 右侧箭头」，标题与静态分组左对齐，展开 `rotate-90` 并同步 `aria-expanded`。
- 搜索面板键盘模型、主窗口导航、Windows 标题栏、`focus-composer` 与中心面互斥见 [docs/specs/app-shell-and-themes.md](specs/app-shell-and-themes.md)。

## 3. 动作反馈

异步动作须让用户看到**进行中**、**成功**、**失败**；失败要么有对号以外的显式反馈（错误文案/状态），要么保持原样不误导。

### 3.1 刷新 / 重新加载：转圈 → 对号

参考：`src/features/git/ChangesPanelHeader.tsx`，公共实现：`src/components/base/action-feedback.tsx`。

规则：

1. **进行中**：图标转圈，用 `animate-refresh-spin`（`--animate-refresh-spin`，0.6s 一圈，linear infinite）；禁用 `animate-spin` 或自定第二条时长。
2. **成功**：图标交叉淡出、绿色对号（`text-notification-success-foreground`）淡入，停留 **900ms** 后淡回原图标。
3. **失败**：**不出现对号**，直接复位到原图标。
4. **至少转满一圈**：动作结束若未转完本圈，等转完再换对号，图标落回正方向（`spin: true`）。
5. **纯视觉反馈**：反馈容器 `aria-hidden`，按钮 `aria-label` / `title` 保持动作名不变，不播报。

接入方式（按是否有现成 busy 状态选）：

| 场景 | API | 说明 |
|---|---|---|
| 返回 Promise，点击即发起 | `useActionFeedback({ spin: true })` → `start(action, isFailure?)` | 原样返回/抛出结果接回错误链；非抛错型动作（写进 store）用 `isFailure` 报失败 |
| 已有 store/props busy 标志或由别处触发 | `useRunningFeedback(running)` | `true` 时转圈，落回 `false` 给对号 |

```tsx
// 点击驱动
const refreshAction = useActionFeedback({ spin: true });
<button
  disabled={refreshAction.feedback === "running"}
  onClick={() =>
    void refreshAction.start(() => store.refresh(force), () => store.getState().error != null)
  }
>
  <ActionFeedbackIcon icon={RefreshCw} feedback={refreshAction.feedback} spin />
</button>

// 状态驱动
const feedback = useRunningFeedback(store.loading);
<ActionFeedbackIcon icon={RefreshCw} feedback={feedback} spin />
```

补充：非 16px 图标传 `iconClassName`（`size-3`/`size-3.5`/`size-[18px]`），忙碌态变色传 `runningClassName`（如用量卡 `text-blue-500`）。

**不要这样做**：

- 自写 `animate-spin` / 自定义时长 / 另造成功表达（绿字、toast、换图标色）。
- 把**进度**当**刷新**：安装、上传等有百分比的过程用 `Loader2`，不用转圈+对号。
- **纯文本按钮套反馈**：报错态文字型"刷新"（`FileTreeBody`、`EditorPane`）保持文本形态，见 [§6](#6-待收敛)。
- 成功后按钮立刻消失的场景硬凑对号（如插件"重新加载"后整行转健康态）——勿为看对号拖住状态更新。
- 与刷新无关的图标（更换密钥、重置、重发）借用这套反馈（语义是变更/复位，非重新读取）。

例外：变更面板 **pull / push** 只用 `ActionFeedbackIcon`（不传 `spin`），即"点击 → 对号"——云朵图标转圈易误读为故障；一次性提交型动作允许省转圈，成功/失败规则同上。

### 3.2 复制到剪贴板：Copy → Check

- 用 `src/hooks/use-copied.ts` 的 `useCopied(resetMs = COPY_FEEDBACK_MS)`，成功后换 `Check`，**1500ms** 后复位；性能诊断显式处理失败并共用 `COPY_FEEDBACK_MS` 与卸载清理语义。
- 与刷新反馈的差异：复制无其他成功信号，**可访问名同步改为"已复制"**（`aria-label`/`title`），刷新反馈不改名。
- 旁有明文内容（如密钥框）时保留原布局尺寸与分隔符，仅换图标。

## 4. 加载、空状态与错误

- 整块加载 `CenteredSpinner`，空态 `EmptyState`（`empty-state.tsx`）；局部用行内文字或 `Loader2`。
- **行内错误与 `ErrorBanner`**：`role="alert"` + `text-text-error-primary` + 下一步。`session.failedTurn` 持久挂在失败气泡/半截输出下，示 `localizeRunError` 原因、不自动消失；末尾无产出时原地替换重发，`desktopTaskMayContinue` 仅说明与关闭；已行内承载则不重复挂 `ErrorBanner`。`ErrorBanner` 5000ms 自动消失，悬停/获焦暂停、变更重置、卸载清理（回归：`ErrorBanner.test.tsx`、`turn-error.test.tsx`）。
- 警告与失败区分：可恢复给重试，不可恢复给说明/跳转；进度用 `Loader2`/百分比，与 [§3.1](#31-刷新--重新加载转圈--对号) 互不替代。
- **崩溃兜底**：`index.html` 8s watchdog、`src/lib/crash.ts`、`AppCrashBoundary` 三层兜底，示原因/详情与重载/复制/退出（Web 无退出），仅本地留存；更新恢复失败解 `inert` 但冻结提交且确认前隐藏「继续使用」；浏览器噪音与后台断网仅记诊断环（守卫：`src/lib/crash.test.ts`、`AppCrashBoundary.test.tsx`）。
- **启动层禁内联 `<style>/<script>`**：`index.html` 内联标签加 CSP nonce 使 `'unsafe-inline'` 失效并阻断插件样式；外置 `public/boot.css`、`public/boot-watchdog.js`（守卫：`tests/platform-build.test.ts`）。

## 5. 破坏性操作

- 不可逆操作经 `ConfirmDialog`（`dialogs.tsx`，`variant="danger"`）；指针行内操作用 `ConfirmPopover`。
- 文案写清**后果对象**（文件/会话/插件），不写"确定吗？"。
- **退出应用**：关窗经 `close-confirm.ts` 确认；macOS ⌘Q 有运行中会话时由 `quit_guard.rs` 拦截并复用同一弹窗，空闲不拦截。

## 6. 待收敛

- **`prefers-reduced-motion` 关键帧**：`ActionFeedbackIcon`/`CenteredSpinner`/`Loader2` 仍转动；目标加 `motion-reduce:animate-none`，由 disabled + 文案表忙碌。
- **两处纯文本"刷新"**（`FileTreeBody`、`EditorPane`）：暂维持纯文本，待定是否补按钮与图标反馈。
- **反馈时长常量分散**：刷新 `action-feedback.tsx`（600/900ms）、复制 `use-copied.ts`（1500ms），现第三处时统一抽取回登。
