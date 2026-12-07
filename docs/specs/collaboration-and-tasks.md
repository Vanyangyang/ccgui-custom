# 主协任务树、跨会话通信与确认边界

> 总纲：[docs/ui-ux-spec.zh-CN.md](../ui-ux-spec.zh-CN.md)
> 覆盖范围：`src/features/{leader,host-confirmation}/**`、`src/features/chat/{cross-session,peer-*,managed-parent,session-create}*`、`src-tauri/src/{leader,host_chat,collaboration_policy,host_confirmation,peer_reply_outbox,session_spawn,worker_host}*`
> 冻结原文：[docs/archive/ui-ux-spec-2026-12/collaboration-and-tasks.md](../archive/ui-ux-spec-2026-12/collaboration-and-tasks.md)

## 任务生命周期与异常恢复

- **工具范围与首发**：本地与已登记 worker 用 `task_*`（移除 `leader_*`/`leaderMode`/`leaderOnStart`）；能力不代授权，外部 CLI 禁冒充受管任务；首发验来源，失败禁丢草稿或重放。守卫：`task-facade.test.ts`
- **worker 权限与退出**：权限登记冻结，Interrupt 撤权，恢复仅认检查点 token；退出核 PID 与创建身份，先回放完整记录再为缺终态写失败，禁覆后续轮。守卫：`worker_continuity.rs`
- **异常恢复不阻主窗**：单任务恢复失败禁阻主窗，留进程/日志/占用、拒未验重放与续发；协调根全退落盘才归档不建权；未知送达证终态不重发，异常检查点禁推游标。守卫：`WorkerRecoveryNotice.test.tsx`、`worker-event-transport.test.ts`
- **委派与续聊分离**：通信卡绑最近 `delegation`，终态后子页签续聊禁重开或覆结果，仅父 `task_send` 建新委派；停分支不级联；重连重读快照。守卫：`delegation-comms.test.tsx`
- **结果体积与路径**：`task_list` 返 ≤500 字预览，须 `task_wait`/`include_result` 交付才消通知；AGY 保完整 ID 仅用 `current_context`；Windows 仅盘符大小写与斜杠等价。守卫：`leader/workspace-path.test.ts`、`leader/task_lifecycle_tests.rs`

## 角色边界、派发卡与回流预算

- **角色拒绝与派发卡**：`workspace_read/write/dispatch/execute` 经宿主校验，越区写与执行进桌面派发卡（Web 禁本地授权）；`dispatch-changed` 仅失效缓存；确认前禁建会话，禁永久授权。守卫：`CollaborationDispatchCards.test.tsx`
- **一次性跨区写不扩权**：仅宿主允精确写例外提供「仅此一次允许跨区写」，严绑原路径正文不扩权，改选工作区仅派发；中断未知仅核对关闭禁重放；乱序禁覆手改。守卫：`collaboration_policy/tests.rs`、`CollaborationDispatchCards.test.tsx`
- **回流预算 UTF-8 记账**：单任务累计限文本 32 KiB、8 图、32 证据，单次回执 ≤4 KiB；回执与唤醒按 UTF-8 字节记账禁字数冒充，交接恢复不重置；未 claim 不入输入；仅 `exhausted` 报耗尽，`unavailable` 非 0。守卫：`CollaborationReturnBudget.test.tsx`
- **跨工作区派发**：4 引擎准向已登记可用未归档本地工作区派发，无逐对授权；未登记/缺失/归档/远程/WSL 必拒，仍核归属、run 预留及权限/模型/成本门控。守卫：`task_workspace_access/tests.rs`、`leader/cross_workspace_tests.rs`

## 跨会话通信、收件箱与自动续接

- **完成续接（`parent-wakeup`）**：正式委派首确完成同事务登记通知（Handoff 仅接任者完成触发）；父忙等待不打断/steer，已读消费；发前持久领取，ACK 失或身份不明保未知禁重放；冷启不追补。守卫：`parent-wakeup.test.ts`
- **回报分流与受管回传**：进度走 assistant 与 `task_list/wait`；子向父 `send_message` 未设 `intent: "question"` 返 `TASK_REPORT_REQUIRES_TASK_CHANNEL`；受管问题不进 FIFO 不 kill 父，须 `acknowledge_message` 非空 `response` 结算。守卫：`chat-managed-parent.test.ts`
- **跨会话授权与幂等**：`list_chats/send_message/get_message_status` 须授权，来信不授自动回复；ID 完整或 ≥8 字唯一前缀，歧义/归档/远程/自身必拒；请求 ID 按发送方隔离，异内容禁复用、未知禁重发；退运行禁重插。守卫：`cross-session.test.ts`
- **收件箱、回传与插队**：取回即收浮层，人工 `disposition` 禁伪造 `handled`/重发；终态回复写 `$ccgui-peer-reply-outbox`（重启 `starting` 转 `unknown` 不重放）空闲续作；受 `$ccgui-peer-threads` 锁，插队守无审批/非 Stop/无冷缓存，漏 ACK 记 `delivered_unconfirmed`。守卫：`peer-reply-wakeup.test.ts`
- **待办审批禁代答**：直属协作问答/审批挂起聚合于 `ChildPendingQuestionsBar`；问答可就地提交，权限审批（`isApproval=true`）严禁代答，仅跳协作会话确认。守卫：`ChildPendingQuestionsBar.test.tsx`
- **`session_create` 仅人工根会话**：每次读 `sessionCreateEnabled`（关返 `SESSION_CREATE_DISABLED`）；新建普通根会话不进任务组但记来源，用户亲发前该会话及子树禁再建会话或联系他会话。守卫：`session-create.test.ts`

## 成本批准与受管交接确认

- **成本批准不绕过**：非豁免模型缓存过期/未知/≤10s 或换模型（咨询 <50k 同模型免审，日常 ≥50k 检，Codex `gpt-` 免时间仍检换模型）停在 `awaiting_cost_approval` 不启模型；重试/轮询/优先/关浮层/插件禁绕过，未知禁 200k 兜底。守卫：`cross-session-cost.test.ts`
- **`task_send` 成本门控**：未豁免协作按自身缓存与上下文（同模型 <50k 直行）判定，超限/未知/≤10s 待批；读历史不持锁读后重核；页签禁替执行模型，忙拒追加，重启不自动执行。守卫：`task-session-cost.test.ts`、`leader/task_lifecycle_tests.rs`
- **受管续接与接班模型**：选型预览不发任务，接班模型按渠道解析核名单并持久化；确认后同主任务原子建接任发摘要+原文+耐久图片副本（缺损报错）；提交前变更失效，未知不重发，旧会话收「已交接历史」。守卫：`ManagedChildHandoff.test.tsx`
- **独立确认窗与启动信号**：确认走内置独立 WebView 置来源窗上方不切主窗，静态 Markdown 禁远程图/外链，默认焦暂不处理且单次消费；`host-confirmation/bootstrap.tsx` 须 DOM 提交后设 `data-app-mounted="1"` 再显窗（阻 `boot-watchdog.js` 8s 覆盖）。守卫：`HostConfirmation.test.tsx`、`host-confirmation/bootstrap.test.tsx`

## 模型准入、群组树与归档删除

- **模型准入与校验**：Claude/Codex/AGY `leaderAllowedModels` 缺/`null` 不限、`[]` 禁建、非空精确 ID；Cursor 缺/`null`/`[]` 皆空，仅勾选保存具体模型（排 `auto`/`default`）可启；仅创建/启动校验，禁在提示词或 `task_list` 泄露。守卫：`LeaderSection.test.tsx`
- **Codex 独立档位**：托管 Codex 协作无预设用 `service_tier="default"` 不继承全局；切换与派发预设隔离存 `$ccgui-codex-session-service-tier`，`ultrafast` 仅原生且 `supportsUltrafast` 生效。守卫：`db/codex_session_service_tier.rs`
- **薄元数据群组与名册**：显式群组存 `$ccgui-chat-groups`/`$ccgui-chat-group-archives`（零 DDL 保热更新兼容），禁改 `parent_session_id`；有活动委派或父唤醒禁切 Anchor；归档禁单拆；≥2 成员追加 ≤16 项/1536 B 名册。守卫：`chat-groups.test.tsx`
- **侧栏与通信去重**：全部会话与工作区共稳树标识，成员仅现一次，无原生 ID 分支点击不清中心面；通信角标仅活跃期去重，终态不留角标，预览匹配轮次，旧快照禁覆终态；侧栏工作区不改 `cwd`。守卫：`CrossSessionCommsPanel.test.tsx`
- **TTL 与归档删除**：TTL 默认 Claude 60m / Codex & AGY 30m，到期仅提示、50% 仅建议不自动停删压；子分支禁单归档，仅本地主窗删子树/整组（模型无永删，Web 禁整组删）；有活动成员拒归档删，写墓碑防复活。守卫：`branch-delete.test.tsx`
