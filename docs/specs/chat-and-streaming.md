# 对话、流式输出、旁聊、交接与吞吐
> 覆盖范围：`src/features/chat/**`、`src/features/sidechat/**`、`src/components/application/ai-chat/**`、`src/lib/stream*`、`src-tauri/src/engine/{claude*,codex*,agy*,reader*}.rs`
> 总纲：[docs/ui-ux-spec.zh-CN.md](../ui-ux-spec.zh-CN.md)
> 冻结原文：[docs/archive/ui-ux-spec-2026-12/chat-and-streaming.md](../archive/ui-ux-spec-2026-12/chat-and-streaming.md)

## 流式、输入、分屏与边轨

- **并发流式刷新**：当前会话优先合入、后台分批追赶，遮挡由计时器续刷；插工具或终态前须结清较早文字，切会话与恢复禁丢字、乱序或改原文。守卫：`stream.test.ts`
- **斜杠激活胶囊三态**：句首 `/name` 仅命中可用命令/技能/指令点亮；输入跟空白点亮、删空白解纯文本，队列快照仅切引擎重算，已发气泡读快照防改历史；CLI 原文、复制与 `⌘F` 须 1:1 无损对齐。守卫：`slash-activation.test.ts`、`slash-bubble.test.tsx`
- **分屏作用域隔离**：树摊平绝对定位使增删格不重挂，剩一格回单栏清 `splitLayout:v1`；聚焦格同步页签，各格独立发/排/停与审批卡，`/mcp` 全局单例，关页签只移格不关他会话。守卫：`split/SplitLayout.test.tsx`
- **宽屏边轨与输入框**：中栏输入框不跨位重挂，手动高度不跨重启持久化且发/排/切清零，右轨非空避让扩宽；叠加卡收归 `[data-conversation-rail]` 纯 CSS 切右轨（0px 抖动），旁白/交接/审批留底栏。守卫：`conversation-rail.test.tsx`
- **拖放与链接安全**：桌面拖放须订 webview `onDragDropEvent`；`ccgui://chat/...` 归档/歧义报错不恢复；`file:///` 点击解析、单次解码、拒 UNC 与导航；`.html` 唤 Chrome、视频双击只启一次。守卫：`use-composer-file-drop.desktop.test.tsx`、`fileLinks.test.ts`、`Markdown.chat-links.test.tsx`
- **缓存回收与分页**：仅回收可重载消息，禁丢打开/运行/排队/审批/停止意图/失败草稿及未持久化插件讨论，禁截短原文；`ProcessDisclosure` 翻旧页不被抢回，`⌘F` 定位；多选删排草稿/运行/受管任务。守卫：`session-memory-cache.test.ts`

## 旁聊、预览与交互回答

- **旁聊权限与自开发**：仅四主引擎支持 `/btw`（恒只读）与 `/sidechat`；运行中追问中断上轮收敛；「只读/可执行」按主会话隔离、运行禁切，可执行继承主权不升权；自开发旁聊独立登记且阻塞宿主切换。守卫：`sidechat/launch.test.ts`、`host_chat/sidechat_tests.rs`
- **旁聊提升与反馈**：转独立对话须非运行且原生验权建索引后解除隐藏，失败留旁聊；附件按主会话隔离；状态仅采真实事件，60s 静默停动画禁超时判败，`turn_complete` 仅回等待。守卫：`SidechatPanel.test.tsx`
- **图片预览与批注**：桌面经 `read_preview_image_bytes`（≤64MB）走对象 URL 并释放；越界图行内授权且提交复核防改向，预览权与写删隔离，DB 错禁伪缺权；批注导 PNG 附原图（>8MB 仅标图）追草稿不自发。守卫：`image-lightbox.test.tsx`、`image_export.rs`、`image-preview/api.test.ts`
- **交互回答与内嵌图**：仅三引擎 assistant 完整 `ccgui-ui` 挂 `InteractiveAnswer`（托管回执不含协议）；须含 `root` 可达控件且状态影响输出，失败回原文；参数按源哈希存不覆新版；内嵌图限 8MiB/张与 16 张/32MiB，失败优先。守卫：`InteractiveAnswer.test.tsx`

## 缓存窗口、整理与交接

- **缓存窗口与永久策略**：Claude 取写入桶（5m/1h，混取短，纯读不猜续期）；Cursor 5m 仅成功记上下界；AGY 仅参考窗（未命中持中性不触冷交接）；Codex `gpt-*` 永久缓存持中性灰不触成本批，改 effort 非切模型；余 ≤10% 琥珀警示。守卫：`prompt-cache.test.tsx`
- **整理与事务归档**：缺活动时间禁推闲置，置顶/运行/待审/未读/异常/草稿锁定；任务组与过期子树须全后代收尾经 `task_group_archive_checked`/`task_subtree_archive_checked` 事务提交，缺命令禁降级无条件归档；保草稿可撤销。守卫：`session-cleanup-groups.test.ts`
- **交接与跨目录**：`/handoff` 先出可编辑摘要不自发不删原会话；切目录遇非空或任一端有附件/旁聊/未结任务拒绝，跨目录在压缩区外声明路径基准不改命令；发送后归档仅首条获原生启动确认后执行。守卫：`handoff-workspace.test.ts`
- **交接压缩与子任务**：压缩默认关不改全局，交接压缩不设时限（支持显式停止），显式路由失败不替模型/渠道，脱敏日志 ≤128KiB；停压缩调 `cancel_session_handoff` 留摘要，按代次隔离禁覆人工段；协作子任务共享 8MiB 并在 `Verifying` 核源文件未变。守卫：`handoff-compression.test.ts`

## 后台任务、引导、打断与审批

- **Claude 存活直送**：`waiting` 且满 8 项 `liveFollowUpBlocker`（非 CUA、无待答/审卡、有启动记录、未新批目录且未改模型/effort/Ultracode/渠道/权限）直写 `send_follow_up`；运行中 FIFO 每空闲放一条受 10s 保护，写错标 `noLive`。守卫：`native-waiting-queue.test.ts`
- **Claude 打断与停任务**：停止先停靠再发 `interrupt_turn` 不杀进程树，首消息先于打断写入，5s 合并、不升强杀；`stop_native_task` 须原生确认终态才结算，终态不被晚到状态覆；主空闲且任务全清收尾；显式发送解停靠。守卫：`claude_live_input_tests.rs`、`native-tasks.test.ts`
- **AGY 后台任务与续跑**：Claude/AGY 共用目录，非 `ambient` 静默 ≥5m 仅标「疑似停滞」，运行任务与 `requires_action` 免 30m 孤儿回收；AGY 留非 `ambient` 转 `waiting` 借 `transcript.jsonl` 判唤醒（错帧 11m 退），停运发 `killBackgroundTasks: true`，队列立即发取消后自动续发。守卫：`agy_acp_lifecycle_tests.rs`、`native-tasks.test.ts`
- **Codex 引导与长轮次**：引导经 `turn/steer` 须回执核同 `threadId`/`expectedTurnId`，改配置/CUA/审批/Desktop 交接禁直送，待确认不早启新轮、不确定标重试不越过；同连接严隔他会话/旧轮，不设总时限，30m 静默仅核登记不判死。守卫：`codex_app_isolation_tests.rs`
- **Ultracode、计划与急停**：Claude 五档（`ultra`→`max`），`ultracode` 独立布尔，运行中切等结束重启；`plan` 经 `planId+expectedRevision` CAS 且与插件模式互斥；`/ccgui-cua` 禁降级普通对话，Esc 急停仅发送至 `done`/`error` 武装；多选中途禁显提交。守卫：`plan-review.test.tsx`、`computer-use.test.ts`

## 标题、预测、吞吐与诊断

- **标题与重命名锁**：显示 `customTitle || title`；自动命名无会话/工具/渠道回退不覆手动标题；`RenameSessionDialog` 未改不调 IPC、留空清锁、「生成标题」仅填草稿且编辑即弃晚到建议。守卫：`RenameSessionDialog.test.tsx`
- **下一句预测**：收敛无待答/队列经无状态 Codex `effort: low`（≤2 并发）生建议；持久化限 200 会话且核末轮指纹恢复，缺指纹/不符失效；`Tab` 仅填入禁自发；独立预测模型禁非法 ID 回退。守卫：`composer-prediction-persistence.test.ts`
- **小结与 TPS 台账**：按活跃推理（`wall-startup-tool-wait`，重叠去重）算 TPS；入库门禁 `outputTokens>0`、`model_ms>=1000`、`rate<=1000`，排 `subagent_mixed`/中断/缺基线/旧扣时，加权和不改 DDL；Codex 分叉按 `threadId` 独基线、恢复冻旧用量，预估不落库，中断隐效率，部分标「已上报」。守卫：`throughput-stats.test.ts`
- **性能诊断与 react-scan**：关即停采样清预览留盘，预览 5m/60 条，滚动日志 4×2MiB，Windows 卡顿/输入≥1s 采 `stall-*.json`（限 6 份）禁含正文/源码/绝对路径/凭据，摘要 ≤12,000 B；`react-scan` 默认关且于 React 首次导入前在 `main.tsx` 挂钩。守卫：`performance-summary.test.ts`
