# 助手旁白、桌面宠物、功能引导、设置与远程 Web 契约
> 覆盖范围：`src/features/{assistant-notices,onboarding,settings,pet}/**`、`src/components/application/settings/**`、`src/components/application/ai-chat/session-search-palette*`、`src-tauri/src/{assistant_notices,pet_overlay,pets,fonts,history/search,relay,web,cli_lifecycle,engine/side_call/agy}*`
> 总纲：[docs/ui-ux-spec.zh-CN.md](../ui-ux-spec.zh-CN.md)
> 冻结原文：[docs/archive/ui-ux-spec-2026-12/assistant-and-desktop.md](../archive/ui-ux-spec-2026-12/assistant-and-desktop.md)

## 内置助手提醒、独立旁白与对抗盲选

- **完成提醒与无正文防误报**：仅面向主对话，托管协作会话（子标签续发/worker/恢复任务）禁生浮层、内联卡、未读或语音（角标仅映活动与待批）；准入与入库按精确 `engine/session/workspace` 过滤，读失败留事件待恢复；Claude 无新正文/思考/工具不报，仅思考/工具等成功结束才报、报错/中断禁冒充；完成不调模型。守卫：`completion_capture_tests.rs`、`completion_outbox_tests.rs`
- **浮层隔离与 Spellcast 退役**：浮层独立启动且首 React 提交确看门狗，不启主聊/插件/热更新，调高或穿透切换禁隐未读；未读上限 3 与固定 8 分离；退役 Spellcast 与旧回发插件禁重启用/重装，热更新恢复留旧检查点为静态数据，不等加载、不重放回发也不阻主界面。守卫：`assistant-notices/bootstrap.test.tsx`、`retired-checkpoints.test.ts`
- **配置草稿 Rebase 与播报落盘**：主配置与 `completion-audio.json` 带修订号独立落盘；未提交补丁按白名单存 `localStorage` 草稿，切区或自更新重启按最新原生配置 rebase（同值剔除），冲突留编辑、重载仅重放改动字段禁覆他窗；本地语音守 3s 合并/每引擎 90s 冷却/仅播启动后新完成，不读正文，关即停播。守卫：`use-notice-settings.test.tsx`、`completion-audio.test.tsx`
- **对抗旁白盲选与 `debate_exposures`**：新对抗随机分 A/B 隐模型/个性/身份色，双路各 95s、整轮 180s，任路失静默；对比窗查看期暂停过期，每轮单在途草稿确认；双摘要进视区按比较 ID 幂等落 `debate_exposures`，仅确认带入草稿记 `choice`(0/1/2)，忽略/到期记未选，未曝光/取消/降级单卡禁进分母，历史引用不改投票。守卫：`debate_window.rs`、`store_tests.rs`
- **引文校验、稳定边界与双级节流**：默认静默，须逐字连续引原文由原生核验（省略/拼接拦，`CCGUI_OBSERVER_DEBUG=1` 禁落原文）；仅非流式整段或转 tool/thinking 且 ≥40 字（同回合 ≥15s）入候，双级节流（沉默/失败 15s、展示 45s、完成不受沉默拦且冷却 20s）与近 4 条去重；完成清在途进度，发布核来源/轮次/epoch；进度故障不阻完成。守卫：`assistant_notices/observer.rs`、`observer_progress_tests.rs`、`policy_tests.rs`
- **AGY 旁白独立临时 HOME 隔离**：须 CLI ≥ 1.3.4，经扫描根外独立临时 HOME/数据/工作目录跑受限 agent，禁导项目/历史/工具/MCP/插件/钩子，失败禁回退；运行中不进会话列表，终态限时清理；仅回收带可信标记、已释租约且子进程已退出目录，其余保留。守卫：`side_call/agy/tests.rs`、`agy/staging/tests.rs`、`history/agy.rs`

## 桌面宠物浮层

- **透明穿透与跨屏边界**：无边框不进任务栏，仅精灵矩形接点击（左拖、右键/键盘五档缩放持久化），气泡与透明区鼠标穿透；恢复位置校验在已连接屏内，越界回默认；多会话按失败/等待优先每 1.8s 轮播，遵循减动效；后端错误经 `petErrorMessage` 映射。守卫：`pet-scale.test.ts`、`pet-state.test.ts`

## 操作式功能引导（`OnboardingTourHost`）

- **真实入口高亮与动作边界**：Spotlight 仅框可见真实控件（禁框整聊区/输入栏），缺条件示前提，跟踪异步挂载关时清观察器与帧回调；8 主题手动切不自动前进；动作仅聚焦或开真实界面，禁代填/替换/发送草稿、禁代改/保存代理、禁代提自更新或反收旁聊/弹层，禁用不执行；顶栏胶囊可隐重开，首启弹一次。守卫：`OnboardingTour.test.tsx`

## 设置检索、缩放字体与 `⌘L` 计时

- **设置页声明式行级搜索**：左导航分「命中行」（带页面与卡片路径，跳页后 `MutationObserver` 3s 滚动并闪 focus ring）与「命中页面」两 lane；索引声明式注册，严禁预渲染扫 DOM；页签/折叠卡内行用 `activatorAnchor` 幂等展开（已开不反关）；平台缺项（Web 标题栏/授权目录）不入索引。守卫：`settings-search.test.ts`、`builtin-search.test.tsx`、`settings-shell.test.tsx`
- **缩放同步与无层字体栈防覆盖**：缩放设置/状态栏/快捷键同源经 `ccgui:zoom-change` 同步原生 zoom；自定义字体经 `read_font_file`（魔数+64MB）注 FontFace 并令终端重 fit，切回默认留路径、缺文件回退、Web 禁自定义；`theme.css` `:root` 无层重推 `--font-sans`/`--font-mono` 等变量，防 `@layer ccgui-plugins` 环引失效。守卫：`font-settings.test.tsx`、`plugin-ui-tokens.test.ts`、`fonts.rs`
- **`⌘L` 内容检索计时口径**：查询 ≥ 2 字且开内容筛常驻单行 `role="status"`（检索中/耗时+条数/失败互斥，禁留旧数）；`elapsedUs` 仅计后端 FTS/LIKE 与片段构建，禁计 `pending_count` 与 `COUNT(*)`，`pending` 不混入 `total`。守卫：`session-search-palette.test.tsx`、`history/search.rs`

## 远程 Web 协作与主机代理

- **中转协议与主机授权隔离**：开发 profile 中转强校验 `ccgui-profile-v2`、独立 origin 与凭据，缺失/旧协议或共享 origin 禁报成功且不落稳定入口；Web 复用 LAN token/已批设备，桥接逐次核存活与批准代次、写操作核来源，永久删除守本地约束；越权走主机 `GrantCard` 重试，无目录可授标已结束，未桥接能力禁放无效按钮。守卫：`WebAuthCard.test.tsx`、`grant.web.test.tsx`、`relay.rs`
- **双端同步、远程 Worktree 与引擎**：审批与 MCP/Skills 变更主机广播同步，重连不自动跑 Skills 联网、Web MCP 探测须显式发起，刷新禁覆草稿；Worktree 快照（全运行+近 128 终态）只读不消费、接管不开聊、旧快照不覆新阶段、重启标无法确认；远程 CLI 每引擎单任务（200 行按 runId/seq 去重），主机确认终态前禁报成功。守卫：`remote-notice.test.tsx`、`engine-config-sync.test.tsx`、`web/dispatch.rs`
- **CLI 更新生效版本核对**：桌面与 Web 更新按实际渠道生成（Win npm 按相邻包定向同前缀）；退出后重解析生效 CLI 并核版本，无法读取、回退或未达目标须报失败并附生效路径与版本，禁把更新他份安装报成功（已达目标允许成功）。守卫：`useCliUpdateFlow.test.tsx`、`cli_lifecycle.rs`
- **远程插件隔离与导出闭环**：Web 插件安装/启停/卸载经主机广播同步，卸载或停用令在途加载失效防重激活，Web 渲染失败仅隔当前浏览器禁全局禁桌面插件，跨会话协调由桌面单消费者执行；授权目录可撤且重连重读，Web 导出须主机绝对路径确认覆盖、防并发；轮换配对码不撤已批设备。守卫：`WebRelayDeployCard.test.tsx`、`loader.synchronization.test.ts`、`web.rs`
