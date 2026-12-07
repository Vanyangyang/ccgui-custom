# 引擎接入、模型目录、上下文窗口与订阅额度
> 覆盖范围：`src/features/chat/components/*Quota*`、`src/features/settings/{*Quota*,AgyByok*,ClaudeProfiles*}`、`src-tauri/src/engine/**`、`src-tauri/src/{*_quota,usage,codex_context_window,claude_profiles}.rs`
> 总纲：[docs/ui-ux-spec.zh-CN.md](../ui-ux-spec.zh-CN.md)
> 冻结原文：[docs/archive/ui-ux-spec-2026-12/engines-and-quotas.md](../archive/ui-ux-spec-2026-12/engines-and-quotas.md)

## AGY 运行时、上下文与目录

- **AGY ACP 收尾、取消与切号**：15m 无进展（元数据/静表不重置，等答复暂停）或写超 30s 回收租约；取消淘汰独占 worker 禁回池，远程未确认标未知；仅凭据元数据（禁读令牌）未变复用，切号/失核对启新进程 `session/load` 恢复，失败禁新建。守卫：`agy_acp_cancel_tests.rs`
- **AGY 确认、核查与自更新**：模式/模型/档位须原生确认才发正文，支持 `xhigh` 禁降 `high`；`end_turn` 后只读核库末步，上游错须失败停队列，缺/锁库不造假；常驻 ACP 服务独立持有不因自更新中断，空闲 120s 回收且存活期不删旧目录。守卫：`agy_acp_service_tests.rs`
- **AGY 512K 原生上下文**：占用、工作窗与分项必取自 `gen_metadata` 的 `ContextWindowMetadata`（512K），禁拿 ACP `usage_update` 容量（1M）或请求和充占用；无原生快照暂用 `used` 标未知，有原生读数后暂读失败不退回 ACP，禁手动覆盖。守卫：`agy_acp_context.rs`、`agy-context.test.ts`
- **AGY 目录与 Windows 兼容**：仅计主会话 `step_index` 去重 token，禁用未通压缩与逐条审核；目录限本地可见轮询且后台置 `AGY_CLI_DISABLE_AUTO_UPDATE=true`；`gemini-4-argon` 缺原生/记忆/目录才示 1M 不推别名；配置/Hook 保单 BOM，`.cmd`/`.bat` 交 Rust 转义拒 CR/LF。守卫：`agy_flight_tests.rs`

## Codex 协议、审查与交接

- **Codex 恢复与帧超限**：`thread/resume` 与旁聊 `thread/fork` 必传 `excludeTurns: true` 省历史保元数据，旧版不支持禁回退完整历史；单行 16MiB 超限返 `ENGINE_PROTOCOL_FRAME_TOO_LARGE`，禁误判卡死/窗满或自删历史重发；建/恢/分叉前限时预拉目录。守卫：`codex_app_history_tests.rs`
- **Codex 逐轮归属与 Ultrafast**：历史与用量按各轮 `turn_context` 归属模型/档位，禁以当前选择或恢复旧值重标历史，新轮无输出前不盖上轮；缺证据保未知，Sol/Terra 非同模型；`ultrafast` 仅目录公布可选、互斥 Fast 限原生，协作固定标准档。守卫：`extract_codex_model_tests.rs`
- **默认权限、自动审查与审批**：缺省支持引擎默认 `bypass`，协作运行锁宿主权；支持自动审查标「自动审查」，不兼容报错不放行；`auto_review` 按 `reviewId` 更新只读卡（无覆盖钮），终态不回退；人工审批独立 dock 无永久/扩权，拒非工具 MCP 表单/URL/验证码，迟到不复批。守卫：`auto-review.test.tsx`、`codex_app_auto_review_tests.rs`
- **Codex 交接 Desktop 边界**：`codexDesktopHandoffEnabled` 默认关，关态冲突报错不探测不杀进程；开态核同线程同目录投递，自动审查（`auto`/未指定）、带图、计划、手动权、托管协作及含协作主会话、CUA 与受限消息禁交出；停/30m 超时/2m 未接手/断连/不确定均 Error 停队列；仅摘要匹配还原 `<codex_delegation>`。守卫：`codex_desktop.rs`、`send_path.rs`

## Claude 与 Cursor 接入

- **Claude 缺省、上下文与 Haiku**：缺省 Sonnet/xhigh（不覆配置，开设置不保存）；上下文随主请求原生用量更新、禁文本估算、子代理不覆主会话且与账单分离；压缩窗 100–1000K 只改 `autoCompactWindow`，环境覆盖/关压缩禁编；Haiku 停用新发归一关不注 `--agents`，旧进程排队重启。守卫：`claude_context_tests.rs`
- **模型档位、焦点与 Grok**：编码档位模型合行交原 ID 并隐独立 effort，原生/ACP 禁以旧 effort 覆；`gemini-pro-orchestrator` 无档且忽略旧 effort；`ChannelPicker` 卸载前焦点还同面板渠道钮防切引擎；Cursor 指向 Grok Build 提示迁移并按原引擎归档。守卫：`model-effort.test.tsx`
- **Cursor 上下文、目录与 Bugbot**：双选项以上显 Fast/上下文/推理，占用读 `token_details`，`result.usage` 禁超 100%，发基础 ID 禁显示名覆下次 ID；目录经非交互 ACP 不发 `authenticate`（20s 清进程树，隔离禁回落真 CLI）；发前滤失效目录；Bugbot 双句开场不入侧栏并清旧行。守卫：`cursor-models.test.ts`、`cursor_picker_process_tests.rs`
- **辅助任务侧栏隔离**：Cursor 完整 Bridge CCE/委派包装（`auxiliaryKind`）、AGY 隐藏 `run_workflow`/探针与索引子代理收归折叠「辅助任务」组，禁按正文词猜测，宿主任务树优先完整；手动覆盖存 `sidebarAuxiliaryTasks:v1` 且重扫不覆不删数据。守卫：`auxiliary-tasks.test.tsx`

## 订阅额度、官方账号与赠金

- **底栏与未知数据禁造假**：未知上下文禁画假进度，目录容量非实时占用；Claude/Codex 5h/7d 按剩余比例（`100-usedPercentage`）递减展示，缺示「—」、留真 0%、过重置旧样本禁显倒计时；Codex「重置机会」只读严禁兑换，超 1h/失效隐点数与重置机会。守卫：`status-bar.test.tsx`、`ClaudeQuotaStatus.test.tsx`
- **Claude 本机账号卡与协作**：Windows 代理保护首位只读呈官方配置为「本机账号（默认）」卡，可改名与只读示缓存额度（禁手刷/启 CLI/联网/读凭据），首发送锁账号；设置固定协作与 `session_create` 账号，不可用直拒禁回退；同账号共享按指纹恢复，`claude-quota://changed` 禁含值/身份/凭据，`setup-token` 禁构邮箱/计划。守卫：`ClaudeProfilesSection.test.tsx`、`claude-quota.test.ts`
- **Codex 与 Cursor 额度安全**：Codex 按 `windowDurationMins`（300/10080）认 5h/7d，无项目覆盖共享 120s 冷却，绑定排模型/effort 等 5 项；白名单落盘禁存邮箱/凭据/路径，失效清除写撤销标记防重启恢复，重连不改采集时间；Cursor 仅显 Auto 与他模型（禁显 Included/On-Demand），切号迟到禁入缓存。守卫：`codex_quota/persistence/tests.rs`、`cursor_quota.rs`、`CursorQuotaStatus.test.tsx`
- **AGY 额度熔断、BYOK 与赠金**：AGY 仅调 `/usage`/`/credits`（禁读 OAuth/私有接口），版本门控（拦 `1.4.7` 及 `<1.1.11`）+ 熔断防误消费，`disabled:true` 跳过，Argon 无桶映 Gemini；共享 60s 冷却；BYOK 别名存 `customModelLabels` 发原 ID 禁显密钥；Vertex 赠金独立订阅，超 6h 离屏刷 ≤1 次/时，仅需登录（≥8s）或超时显窗。守卫：`agy-quota.test.ts`、`agy_quota.rs`、`AgyQuotaStatus.test.tsx`

## 上下文编辑与 ccusage 聚合

- **Codex 上下文窄合并**：100–1000K 容量与自动压缩阈值（禁高于容量）经窄命令合并 `config.toml` 两键保注释，不读认证；有渠道/profile/项目覆盖或远程禁编；仅后续进程生效，仪表坚持 CLI 实报不冒充当前容量。守卫：`CodexContextWindowEditor.test.tsx`
- **ccusage 转录与台账聚合**：`usage.rs` 按 `(size, mtime_ms)` 增量扫 Claude/Codex 转录（Claude 按 `message.id`/`requestId` 去重终态输出，Codex 拆非重叠缓存）存 `usage_transcript_events`，删盘保快照并与 `usage_ledger` 按 `(engine, session_id)` 与时间窗并集去重；Claude 缓存读 `$0` 括注参考费，5h/周额度内联不露单价。守卫：`usage-pricing.test.ts`、`src-tauri/src/usage.rs`
