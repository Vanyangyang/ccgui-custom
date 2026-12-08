# 主壳层、多预设主题、命令面板与窗口导航规格
> 覆盖范围：`src/styles/{theme,black-red,globals}.css`、`src/features/settings/{theme,backdrop,black-red-row-art,titlebar}.ts`、`src/features/chat/{components/ConversationBackdrop,components/SessionTabStrip,focus-composer,center-surfaces}.*`、`src/features/commands/CommandPalette.tsx`、`src/components/application/{window-controls,app-status-bar/*}.tsx`、`src-tauri/src/backdrop.rs`
> 总纲：[docs/ui-ux-spec.zh-CN.md](../ui-ux-spec.zh-CN.md)

## 多预设主题与 `black-red` 黑红剪贴

- **多预设主题与强调色跨窗同步**：风格与强调色须经根元素 `data-theme-preset`（`mist`/`warm`/`aurora`/`classic`/`black-red`）与 `data-accent`（`blue`/`indigo`/`violet`/`teal`/`emerald`/`amber`）覆盖语义 token，经 `localStorage` 跨全独立窗同步，未知值回默认；选中风格项内显 `✓` 非颜色提示，禁改整行总宽与换行。守卫：`theme.test.ts`、`bootstrap.backdrop.test.tsx`、`src-tauri/src/settings.rs`
- **`black-red` 两层架构与阅读区继承**：`theme.css` 供暖纸浅底/炭黑深底语义 token，`src/styles/black-red.css` 仅为主窗侧栏导航、页签、发送/停止、命令面板与窗口按钮加剪贴造型；消息/代码/diff/终端/插件阅读区须继承语义色且 `--surface-main-backdrop` 保持 `none`；程序化背景降透明度（浅 0.26/深 0.34）去饱和，自定义图按配置显示。守卫：`scripts/test-black-red-chat.mjs`
- **斜切不裁焦点与动效/高对比降级**：斜切与硬投影须画在 `::before`（投影板）/`::after`（色块）并用 `clip-path` 切角，宿主保持矩形且投影缩盒内防滚动裁切；焦点统一用 `--collage-focus` 2px 独立描边（页签外描边纵向留 6px、贴边侧栏内描边、命令面板画在 `[data-command-palette-search]`）；减动效关过渡与位移，`forced-colors` 退系统色描边。守卫：`scripts/test-black-red-chat.mjs`
- **朱红与语义色分工及 chrome 约束**：主操作实心按钮统一用朱红 `--collage-vermilion`（默认/悬停对比度 ≥ 4.5:1），链接/复选框/通用焦点环沿用 `data-accent`；危险/警告/深色成功与用户气泡（`--color-bubble-user-foreground`）各走语义 token；禁用发送键禁降透明度（实色暗块），网点仅限新建会话/可发送键/面板标题带；排队与引导（`data-composer-followup`）不斜切且引导不用强调色实底。守卫：`scripts/test-black-red-chat.mjs`
- **自定义窗口按钮对比度与高对比**：`black-red` 窗口按钮（`data-window-action`）24px 斜切造型恒用浅色图标（最小化/最大化墨底、关闭朱红），色块与投影限矩形命中区内、焦点 2px 描边；减动效即时换色无位移，Windows 高对比度改用系统色显示按钮与焦点。守卫：`scripts/test-black-red-chat.mjs`
- **侧栏选中行图集缓存与回退**：`black-red` 选中行不斜切（4px 朱红内边条），支持 `blackRedSelectedRowImages`（限 24 张、复用 `read_backdrop_image` 魔数与 32 MB 校验、10 项 LRU Blob 缓存、零联网），按引擎+对话 ID 绘至 `[data-sidebar-row-art]`（空宽 `< 30px` 隐藏）；读失败按序回退弃晚到结果，写成功生效；切出/清空/`forced-colors` 退纯色清缓存。守卫：`black-red-row-art.test.tsx`、`scripts/test-black-red-row-art.mjs`、`src-tauri/src/settings.rs`、`backdrop.rs`

## 主对话画布背景（`ConversationBackdrop`）

- **8 模式画布体系与魔数/体积校验**：`ConversationBackdrop` 提供 8 模式（`aurora-silk`、`bayer-wave` 离屏低分位图单次放大、`synth-horizon`、`komorebi`、`matrix-rain`、`starfield-nebula`、桌面 `custom-image`、`none`）并迁旧预设；自定义图须经 `read_backdrop_image` 校验魔数与 32 MB 上限并拒 SVG/伪扩展；内置 6 配方、6 三色调色板与双色 DIY，越界参数钳位。守卫：`backdrop.test.ts`、`backdrop.rs`、`src-tauri/src/settings.rs`
- **被动视差、净空衰减、流式降帧与跨窗同步**：滚动视差须被动捕获不触发 React 重渲染（忽略嵌套代码滚动）；程序化画布由 Canvas `corridorAttenuation` 单次衰减禁叠 DOM 遮罩，自定义图 `scrim=0` 零雾全幅；按预设封顶 DPR、30fps 上限且流式降帧约 6fps，隐藏/失焦恢复按经过时间绘当前帧，减动效静帧；插件页签与独立插件窗均挂载并经 `ccgui-next.chat-backdrop:v1` 跨窗同步。守卫：`backdrop.test.ts`、`bootstrap.backdrop.test.tsx`

## 搜索面板与命令面板键盘模型

- **三搜索面板无边框焦点压制**：⌘K 命令 / ⌘L 会话 / ⌘P 文件搜索框无边框，聚焦仅靠光标与键盘高亮行，须经 `.palette-search-field` 压掉 Windows WebView2 在 `outline-none` 外额外绘制的平台默认焦点框。守卫：无
- **`CommandPalette` 键盘模型与首击不串查**：焦点须始终留 `role="combobox"` 输入框（`aria-activedescendant` 指向高亮行），结果行 `tabIndex=-1` 且 Tab/Shift+Tab 不离框，↑/↓/Enter/Esc/点背景经原生 `<dialog>` 归还焦点；查询与高亮须在快捷键处理中同批重置，禁延至打开 effect（防 `showModal()` 后首击接旧查询尾）；标题带与按键提示仅 `black-red` 显示。守卫：`CommandPalette.test.tsx`

## 主窗口导航、标题栏、落焦与中心面互斥

- **跟随系统主题**：Windows 主窗口在 `system` 偏好下清除原生主题覆盖，主窗口和提醒窗按 `prefers-color-scheme` 更新浅深色，固定主题继续生效，启动缓存仅供首帧绘制。守卫：`theme.test.ts`、`src/features/assistant-notices/bootstrap.test.tsx`
- **主窗口底栏导航与通知遮罩**：点底栏「已打开页面」以 200ms 高度过渡（减动效即时）展开会话/文件/浏览器/插件/更新说明页签，展开聚焦当前页签、Esc 收起归还入口；通知列表向上展开须临时隐藏原生浏览器防遮挡；系统标题栏或 Web 左侧栏入口在底栏，macOS 侧栏收起时顶边须为系统按钮留位。守卫：无
- **Windows 自定义标题栏与 Web 降级**：标题栏选「自定义窗口控件」须重启隐藏系统标题栏，聊天与设置共用 40px 顶栏且右端固定最小化/最大化还原/关闭（不随侧栏宽移位，空白拖动、双击最大化）；按当前装饰状态渲染且已有设置更新后直效；Web 禁访原生窗口或显窗口控件。守卫：`src-tauri/src/settings.rs`、`general-web.test.tsx`
- **`focus-composer` 逐帧落焦与预填草稿末尾光标**：从插件中心/浏览器/文件切回聊天禁单次同步 `focus()`（`.invisible` 切换期静默忽略），须经 `focus-composer.ts` 在时间窗内逐帧重试并在可见框得焦或用户点他处时停手；外部草稿同步重建 editable DOM（`replaceEditableText`）后须将光标置文本末尾。守卫：`focus-composer.test.ts`、`ai-chat-composer.test.tsx`
- **中心面互斥清场（`dismissCenterSurfaces`）**：中心区（对话/文件/浏览器/插件页签/插件中心/工作台/更新说明/差异）同时仅一在视；所有激活入口（新建会话、工作区 `+`、点线程、新建浏览器、开/激活文件、`openCenterTab`/`selectSession`）激活前须清场（`dismissCenterSurfaces` 或 `files/store.ts` 先清后设 `activeFilePath`），禁页签高亮与画布错位；无原生 ID 的 Leader 分支不清场。守卫：`use-chat-sidebar.test.tsx`、`files/store.test.ts`
