# 插件生态、独立窗口与宿主桥契约

> 总纲：[docs/ui-ux-spec.zh-CN.md](../ui-ux-spec.zh-CN.md)
> 覆盖范围：`src/features/plugins/**`、`packages/plugin-{sdk,ui}/**`、`src-tauri/src/{plugins,plugin_*,handoff}*`、`src-tauri/src/app_cache/*handoff*`、`src-tauri/src/engine/plugin_instructions.rs`
> 冻结原文：[docs/archive/ui-ux-spec-2026-12/plugins-and-workbench.md](../archive/ui-ux-spec-2026-12/plugins-and-workbench.md)

## 插件市场、详情页与素材链

- **市场表与状态**：语义 `<table>` 无数据整列隐（禁「—」），更新时间仅取 `updatedAt`；安装状态仅右侧按钮表达，安装中原位显进度；官方号（`zhukunpenglinyutong`）紫色徽标代头像名，清筛选复位综合排序。守卫：`PluginHub.test.tsx`
- **开发者与权限归属**：仅 `githubLoginFor` 落真实号可点；右栏带底块 `w-fit` 且 `lg` sticky+`max-h` 自滚，左栏代码块横滚；权限必称「权限（CCGUI权限）」/「Permissions (CCGUI)」禁混改；禁用分 `cursor-wait`/`cursor-not-allowed`+`title`。守卫：`plugins/hub/permissions.test.ts`
- **素材链与大图**：图标经 `plugin_read_artwork`→渐变瓷砖，空 `screenshots` 隐图集；面板页签（`plugin:`）仅 16px 图标，设置无图落 `layout-grid`；大图 `isDismissable` 挂 `ModalOverlay`，支持空白/Esc/右上 `X`。守卫：`PluginScreenshotCarousel.test.tsx`

## 独立插件窗口、滚动与更新关闭

- **窗口持久化与归位**：按插件 ID+页签 ID 存偏好/打开态/几何/最大化/显示器/DPI，禁写随机窗 ID、凭据或快照；越界裁入可用区不覆普通尺寸，恢复不抢焦；草稿主文档唯一持有，关窗停输入排动作检未确认编辑，维护关禁丢草稿。守卫：`plugin_windows/persistence.rs`
- **固定外框与滚动**：`plugins/windows/bootstrap.tsx` 外框 `fixed inset-0` 裁外溢，禁卷走标题栏外层滚动；标题栏常显，内容链 `min-height: 0` 保对话列表独立滚，跨窗同步主题背景后达末尾。守卫：`bootstrap.backdrop.test.tsx`
- **操作恢复与增量**：未知保原 promise/代次/序号，5s 心跳只读核回执禁重发，未接纳不耗序号，重载从 `nextSequence` 恢复；`owner.ts` 仅投递败 3s 重传（≤64 项/16 MiB，禁重调）；增量双端支持才启，日志禁凭据。守卫：`plugins/windows/transport.test.ts`
- **更新前关闭与服务**：`ui.registerUpdateCloseHandler` 仅更新暂存且余阻消除触发，归位浮窗停操作等本地提交（不等模型），失败或 45s 超时保界面；常驻服务须证实退出（不可达≠退出），Windows Job+SQLite 锁保单实例。守卫：`update-close.test.tsx`
- **`ConversationSurface`**：保全部历史（禁截 32 来源/1000 条）虚拟化可视区，待问答/审批/计划及焦点行常驻，流式不拉回；图片仅本地/受管与栅格 `data:image/*`（禁 `http(s)`）；`Markdown.tsx` 仅 `remark-gfm` 前接 `@streamdown/cjk`；草稿禁驱历史重算。守卫：`ConversationSurface.test.tsx`

## 宿主通信、任务与附件桥

- **`host:chat` 隔离与截断**：仅桌面已开且载完历史会话可达，忙/待审排队不切标签不建会话；同文档重建非终态（含 `queued`）标 `unknown` 禁执行，新文档禁读旧记录；防重≠`executing` 须 ACK，停止（含 `interrupted`）必败；receipt 超 65,536 UTF-16 不截代理对置 `truncated: true`。守卫：`chat-bridge.test.ts`
- **`host:tasks` 归属与首发**：首条 `coordination: true` 受理即独占；`task_spawn` 仅同项目在线非归档 `development`；独立首发用 `run_id` 私有态不借草稿，收原生身份前不猜归属，仅终态证未建运行解锁取消；续聊重读配置，归档占用独立于标签；`deliveryMode: queue` 严排队，立即发不停子树。守卫：`task-bridge.test.ts`
- **停止收敛与未知解除**：拒访卡不证已终运行在等，仅运行证终态且无活动/队列才分离；停止后仅对停止前已受理且证终态未知输入写 `stopResolved: true` 解栅栏，保 `unknown` 禁重发；旧点缺边界仅迁停止前输入。守卫：`task-conversation-bridge.test.ts`、`task-bridge.test.ts`
- **固定规则与预测**：固定规则宿主确认能力后载入（Claude/Codex 走 system/developer，AGY 能力显式支持逐次暂存，只读禁 MCP），旧宿主保正文；预测复用宿主不加调用不落盘，仅投空闲协调者，IME/Shift+Tab 不接管。守卫：`fixed-instructions.test.ts`
- **持久图片附件**：`plugin_images.rs` 按 `pasted-images/plugin-attachments/<pluginId>/` 存 PNG/JPEG/WebP/GIF（≤8 MiB，拒 SVG/HTML/符号链接/穿越），`sweep_pasted_images` 保留；`ctx.images` 与浮窗仅传描述符与 ID，禁 base64 入持久态或 64 KiB 通道；单次 ≤8 图。守卫：`plugin_images.rs`
- **成本审核与存档**：插件禁代批/取消成本确认，须宿主确认重核归属/请求/模型/依据（价格仅精确模型参考，未知非 0）；闲置协调有审核显待确认非排队；磁盘历史 worker 源禁当新运行追加；旧 AGY 检查点空闲重读，SQLite 败禁冒充空。守卫：`task-cost-review.test.ts`

## 项目记忆宿主接口与后台围栏

- **记忆提炼与预算**：`host:memory` 限桌面主文档，授权明示模型/Vertex 消耗不绕权限/停用/解绑；提炼复核共持久预算（须 `automationVersion: 1` 保护），读不触发，前台优先阻新派发允已发无工具调用收尾；未知按原请求核对禁换 ID 重付费，连续故障熔断，禁扫全局。守卫：`memory-extraction-bridge.test.ts`

## 通用 Handoff 宿主桥与全历史压缩

- **Handoff 桥与目录**：`ctx.handoff` 复用 `/handoff` 核与设置（不建摘要聊天），显式文本仅检 `host:chat` 与主文档禁任意历史读，`discard` 结束前保更新阻塞；`handoff.catalog` 仅传名/ID 禁露凭据或切主窗；改接班模型不使摘要失效。守卫：`handoff-bridge.test.ts`
- **全历史与 8000 预算**：原生读全量可见历史（禁 40 条/6000 字代）；AGY 只读 SQLite 仅 `SQLITE_BUSY`/`LOCKED` 重试（≤150ms、≤4 次），压后失配失败不重发；8 MiB 前仅剔图片编码与 Base64 URL 留标记；锚点 ≤2000、正文 ≥6000、总 ≤8000 UTF-16，超 8 MiB/1024 调用/8 轮停。守卫：`app_cache/full_handoff.rs`
- **缓存、校验与并发**：缓存限 256 项/4 MiB/1h 仅复用需合并分段（文本/单段/终合并禁复用）；按可见投影核对、忽略空 WAL；交接压缩不设单次时限且失败禁重试/降档/换模型，Codex 仅完成事件采用并 ≤4 路并发（`PREPARATION_GATE` 90s 缓存，401/403 失效）；`handoff-timings.jsonl` ≤512 KiB 仅数值，进度禁倒退。守卫：`handoff-progress.test.ts`

## 会话模式、接力与内置事件日历

- **会话模式与退出锁**：`ui:conversation-mode` 置 CLI 旁不伪装 CLI/权限，轮次或队列未结禁切入；运行、取消待确认及恢复待核对禁经「返回普通对话」绕锁；忙碌阻关标签与换引擎，切标签不释锁；锁与草稿持久化，禁用/读败禁回落普通发送。守卫：`ConversationModeHost.test.tsx`
- **接力隔离与恢复**：规划执行分设模型/渠道，仅最新已保存无未解问题且无草稿计划准点「确认此版并执行」（发送/AI 结/保存不授权），确认冻结交接包建原生会话、历史只读；停止非回滚等终态；重开核旧进程不续跑。守卫：无
- **内置事件日历**：Web 禁登记；状态栏倒计时（<1h 到秒，≥1h 到分），到期切 `data-event-calendar-status="alert"`，点 ✓ 消除重载不复现；首报 `.evcal-chip--pulse`（减动效不播）与 `role="status"` 4s 撤；仅可见且领取落盘才播报，等锁转后台保未领、败 30s 重试，复制 1500ms。守卫：`event-calendar.desktop.test.ts`、`event-calendar.web.test.ts`
