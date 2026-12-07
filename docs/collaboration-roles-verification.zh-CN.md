# 主协角色权限升级验收记录

本次验收使用 Windows 本机、临时注册工作区、独立构建目录和合成会话。需求单只读。四个引擎分别验证本机 CLI、宿主适配器和角色策略。在线模型表现、实际立绘生成质量和安装版桌面视觉体验另需验收。

## 行为

- 主会话按已登记的本地目录工作。宿主根据认证的运行、会话、执行目录和协作登记确定角色。已连接宿主的本地主会话如果没有登记执行目录，会在启动前提示登记。指定原生工具白名单的本地主会话仍可使用协作控制工具。插件运行、独立任务节点、Sidechat 和远程连接沿用各自的准入边界。
- 主会话可读取登记区内的有界文本及栅格图像证据，可在自己的责任区写入 Markdown、TXT、reStructuredText 和 AsciiDoc。每轮读取最多 64 次、1 MiB 返回数据和 6 张缩略图。协作会话的目标执行许可独立校验，原生权限随目标区建立，已有会话的执行目录保持绑定。
- 路径按目录组件和真实文件系统归属匹配。最深的登记区负责该路径。归档、无效、不可用的嵌套登记仍从上层权限扣除。同深歧义保留给用户选择。宿主对文本使用临时文件替换，并检查文件修订，避免原地修改其他硬链接。
- 主会话发起生产命令、跨区写入或超过读取预算时，宿主保存派发卡。主窗口显示被拒动作和确切路径，用户可修改目标区、目标和验收说明后派发。请求复用协作会话原有的可见启动账本，并以卡片 ID 去重。完成派发不需要提出该卡的引擎轮次继续运行。
- 用户可对符合条件的跨区小型文本写入点击「仅此一次允许跨区写」。可展开审核的正文最多 64 KiB。宿主只执行这张卡中的文件替换，重新检查文件修订和当前工作区归属。中途修改文件会使确认失败。进程退出留下的未知写入保留人工核对，无法再次消费旧卡。
- 每个逻辑协作任务累计返回最多 32 KiB 任务文本、8 个图片引用、32 个产物或证据引用。一次结构化回执最多 4 KiB。回传包括宿主状态、摘要、产物和版本、验收结论、未决项。原始图片和日志留在协作记录。完整历史仍可人工查看。列表、等待、问答、自动唤醒、交接和恢复共用持久计数。
- 派发卡和读取配额使用数据库旁的独立 SQLite 文件。回流账本使用既有宿主键值存储。旧会话和协作关系继续按原磁盘键读取，界面、工具和新接口使用主协称谓。

## 引擎保障层级

| 引擎 | 主会话 | 协作会话与边界 |
|---|---|---|
| Claude | 收紧工具集，使用独立 MCP 配置、原生权限模式和宿主受控工具 | 叶工作区可用原生文件工具，嵌套区转为宿主文件工具。通用 Bash 关闭。原生文件操作依赖 Claude 的目录权限，受控进程可走已验证的 Windows 沙箱。 |
| Codex | 使用只读沙箱并显式关闭 Shell、读图和其他执行入口。启动前读取实际生效配置，核验外部 MCP 已停用 | 叶工作区可用原生 workspace-write，取消附加写根。含嵌套登记时收紧原生写权限，使用宿主工具。原生进程遵循当前 Codex 安装提供的沙箱实现。 |
| AGY | 本地 ACP 以私有配置运行，采用严格权限回调和受控 MCP | 宿主在 ACP 文件操作和授权回调校验路径。已知无法提供对应回调的 print、停用 ACP 和 Vertex 路径会拒绝角色运行。 |
| Cursor | 在每轮私有主目录与配置目录中运行，保留会话存储映射，使用原生模式和权限限制 | 文件写入和生产命令通过宿主工具。仅切换配置目录仍会发现原生主目录的 MCP，实际隔离同时覆盖主目录。 |

四引擎的宿主执行工具使用独立的本机沙箱进程。当前验证的后端是 Windows 上签名有效的 OpenAI Codex CLI 0.167.2 的 MXC，调用不涉及 Codex 模型。执行目录固定，策略禁网并扣除嵌套区。运行上限为 15 秒，输出上限为 64 KiB。版本、平台、路径别名或目录规模超出已验证的保障范围时会拒绝执行。引擎自身的权限参数不构成对所有外部进程的通用操作系统保证。

## 实测

| 样本 | 实测结果 |
|---|---|
| 4 个引擎身份，各读一次已存在的立绘、修改一次本区验收文档 | 8/8 放行。误拦 0/8。读取返回可显示的 JPEG 缩略图 |
| 同一批身份，各发起一次生成命令和一次跨区文件写入 | 8/8 生成卡并命中 `creative/images`。漏派 0/8，错派 0/8。8 次请求中跨区写入成功数为 0 |
| 关闭并重新打开数据库、修改文件后确认、同卡重用、下一次写入 | 重开后仍可审核。修订冲突保留磁盘内容。原卡仅应用一次，新操作重新要求审核 |
| 一份结构化回执，随后读取 40 次 | 首次 1,068 字节、1 个图片引用。41 次交付累计 32,246 字节、8 个图片引用，额度耗尽，原记录完整。样本包含被滤除的内嵌数据，因此 41 次交付均记录裁剪 |
| 操作系统执行 | 本区写入成功，嵌套区及外区写入、外区读取、回环 TCP 和跨区硬链接均被拒。另覆盖 64 KiB 输出限制、15 秒超时、取消、后代进程退出、配置和环境隔离 |

路由分母是确定的离线动作，回流字节数是实际投递的 UTF-8 任务载荷。回执外壳、计数遥测和耗尽通知另计。上述比例不能外推为在线模型行为的漏派率或真实项目吞吐量。

在 Claude 的本机回环请求中，主会话只出现 3 个合成宿主工具，叶协作另出现 5 个原生文件工具。Codex 0.167.2 的实际 `config/read` 与发送工具清单证实主会话的 Shell、原生读图、文件修改和继承的外部 MCP 已停用。AGY 1.5.17 完成真实 ACP 初始化，以合成 ACP 服务验证主协配置协商和文件写回调。Cursor 2026.11.22-e9042b2 在独立主目录下只发现 `ccgui`，列出预期的 3 个合成工具。原生权限在启动时投影，宿主文件操作按调用重查归属。

## 命令与计数

从仓库根目录执行。主验收使用 `.artifacts/collaboration-roles-offline/target` 作为 `CARGO_TARGET_DIR`，`CARGO_PROFILE_DEV_DEBUG=0`、`CARGO_PROFILE_TEST_DEBUG=0`、`CARGO_INCREMENTAL=0`。部分 Rust 定向回归复用了仓库标准测试缓存。测试进程固定当前 stable MSVC 工具链及原 Rustup 安装目录，以便合成 HOME 下的编译测试仍能定位工具链。前端实际使用 Corepack 调用仓库锁定的 pnpm 11.19.0。

| 验证命令 | 最终结果 |
|---|---|
| `cargo check --offline --locked --manifest-path src-tauri/Cargo.toml --all-targets` | 通过，包含库、测试与示例的类型检查 |
| 在 `src-tauri` 运行 `cargo check --examples` | 通过，普通引擎请求示例使用公开构造入口，角色由宿主赋予 |
| `cargo test --offline --locked --no-fail-fast --manifest-path src-tauri/Cargo.toml -- --test-threads=4` | 库 3,045、Codex 协议 3、计划审核 5，共 3,053 通过，0 失败，53 个库用例按声明忽略。其中 `leader::` 299 项、`engine::role_policy::tests::` 7 项全过 |
| `cargo test --offline --locked --manifest-path src-tauri/Cargo.toml --features test-harness --test send_path -- --test-threads=2` | 45 通过，0 失败，0 忽略。真实宿主转发、原始 token、未登记目录拒绝、假引擎协议和真实临时文件 |
| `cargo test --offline --locked --manifest-path src-tauri/Cargo.toml --features test-harness --test worker_continuity -- --test-threads=1` | 3 通过。另有 1 个仅供测试内部启动的 helper 标记为忽略。新构建的独立 worker 与假 CLI 在隔离 profile 验证启动器退出、重连和原回执恢复 |
| `cargo test --offline --locked --manifest-path src-tauri/Cargo.toml --lib collaboration_policy:: -- --include-ignored --nocapture --test-threads=1` | 13 通过，含 4 个默认忽略的本机 MXC 测试 |
| `cargo test --lib host_chat:: -- --test-threads=1` | 98 通过，含 12 个工作区工具发现、认证、失效和重试用例 |
| `cargo test --lib return_budget --no-default-features -- --test-threads=4 --nocapture` | 14 通过 |
| `corepack pnpm exec tsc --noEmit` | 通过 |
| `corepack pnpm test --maxWorkers=6 --reporter=dot` | 459 个文件，5,981 项通过，0 失败 |
| `corepack pnpm build --outDir G:/VibeProj/ccgui-custom/.artifacts/collaboration-roles-offline/frontend` | TypeScript 和 Vite 生产构建通过，输出位于独立目录 |
| `node --experimental-strip-types --test tests/*.test.ts` | 55 通过，0 失败，0 跳过 |
| `corepack pnpm plugin-skill:docs` | 内置 SDK 说明完成再生成，Vitest 检查与源契约一致 |
| `corepack pnpm exec vitest run src/features/chat/handoff` | 9 个文件，169 通过。另单跑受影响的交接生命周期用例 23 项通过 |
| `corepack pnpm exec vitest run src/features/chat/grant.test.tsx src/features/chat/components/ProcessDisclosure.test.tsx src/features/leader/CollaborationDispatchCards.test.tsx --reporter=dot` | 3 个文件，39 项通过 |
| 清单路径检查、限定清单的 `git diff --check` 和新增文本行尾检查 | 118 个文件存在，差异检查通过，新增文件没有行尾空白 |

两套本机 CLI 探针还执行了以下命令，均以本地合成服务为目标。各定向测试与全量测试有重叠。

```powershell
python src-tauri/src/engine/role_policy_probe.py --bin (Get-Command codex.exe).Source
$cursorVersion = Join-Path $env:LOCALAPPDATA 'cursor-agent/versions/2026.11.22-e9042b2'
python src-tauri/src/engine/role_policy_transport_probe.py --claude-bin (Get-Command claude.exe).Source --agy-bin (Get-Command agy.exe).Source --cursor-node (Join-Path $cursorVersion 'node.exe') --cursor-entry (Join-Path $cursorVersion 'index.js')
```

回归期间曾检出旧称断言、旧版 Codex exec 模拟器、集成测试缺失的 AppState 字段和工作区 verbatim 路径比较问题。共享库指纹失败时将桌面数据移出共享数据库，保留原 v4 哈希断言。发送夹具改用真实的认证转发，区分成功的 HTTP 投递与响应内的权限拒绝，并核对磁盘副作用。构建日志仍有 Rust 未使用项及 Vite 大分块等告警。[Rust 全量日志](../.artifacts/collaboration-roles-offline/role-admission-rust.log) · [发送链路](../.artifacts/collaboration-roles-offline/send-path-release-check.log) · [worker 恢复](../.artifacts/collaboration-roles-offline/worker-verified.log) · [角色与 MXC](../.artifacts/collaboration-roles-offline/native-policy-verified.log) · [Vitest](../.artifacts/collaboration-roles-offline/vitest-accepted.log) · [前端构建](../.artifacts/collaboration-roles-offline/frontend-verified.log)

## 后续启用

本任务没有调用更新请求、构建安装包、覆盖安装程序、终止或重启宿主。只读进程观察到，2026-11-30 05:01（本机时间）从另一版本目录启动了带 `--live-update-resume` 的进程。原任务 worker 当时仍在运行。触发来源以及这个版本是否包含本次最终源码均未核实。当前宿主以角色范围为由拒绝了 `get_self_update_status`。自更新 skill 说明已有更新请求可在登记就绪后自动开始构建切换，因此本轮保持离线交付。

后续需要启用时，先保存工作，核对将进入构建的完整工作树。打开「设置 → 工作区 → CC GUI 自开发工程目录」，确认目录为 `G:\VibeProj\ccgui-custom`。在可以切换的时间由用户点击「构建并热更新」。协调器固定源码快照、构建候选并等待安全切换。检查 `Committed` 和活动版本哈希匹配，再开一轮本地会话测试 `plan` 与 `creative/images`。状态为 Failed 或 RolledBack 时保留当前版本并查看原生诊断。

一次早期 Cursor 探针的临时空目录清理被自动审批拒绝，工具返回 `blocked by policy`。已核对该目录为空。Windows 测试夹具曾刷新仓库里已有的 `src-tauri/codex-args.json`，其 18 字节内容与 11 月 24 日工作区快照的 SHA-256 完全一致。夹具现在将参数记录写入自有临时工作区。

## 文件清单

下表列出本次涉及的源文件、规范和测试。文件中在任务开始前已有的其他变更继续保留。`src-tauri/tests/send_path_managed_images.rs` 迁至 `src-tauri/tests/send_path/managed_images.rs`，使 Cargo 只通过 `send_path` 运行该模块。

| 目录 | 文件 |
|---|---|
| 仓库根目录 | `README.md`、`README.zh-CN.md` |
| `docs` | `collaboration-roles-verification.zh-CN.md`、`custom-maintenance.zh-CN.md`、`ui-ux-spec.zh-CN.md` |
| `packages/plugin-sdk` | `plugin.d.ts` |
| `packages/plugin-sdk/src` | `handoff.ts`、`memory-extraction.ts`、`task-conversations.ts`、`tasks.ts` |
| `src-tauri` | `Cargo.lock`、`Cargo.toml` |
| `src-tauri/examples` | `engine_smoke.rs` |
| `src-tauri/resources/skills/ccgui-collab` | `SKILL.md` |
| `src-tauri/resources/skills/ccgui-plugin-creator/references` | `sdk-api.md` |
| `src-tauri/src` | `app_cache.rs`、`collaboration_policy.rs`、`host_chat.rs`、`leader.rs`、`lib.rs`、`paths.rs`、`task_workspace_access.rs`、`test_harness.rs`、`workspace_projects.rs` |
| `src-tauri/src/app_cache` | `handoff_selected_children.rs` |
| `src-tauri/src/collaboration_policy` | `cards.rs`、`execution.rs`、`file_access.rs`、`local_file.rs`、`tests.rs` |
| `src-tauri/src/engine` | `agy.rs`、`agy_acp.rs`、`agy_acp_driver.rs`、`agy_acp_tests.rs`、`claude.rs`、`claude_channel.rs`、`claude_lifecycle_tests.rs`、`codex.rs`、`codex_app.rs`、`codex_app_auto_review_tests.rs`、`codex_auto_review_tests.rs`、`codex_desktop.rs`、`cursor.rs`、`dsh_session.rs`、`grok.rs`、`kimi.rs`、`mod.rs`、`omp_acp.rs`、`opencode_session.rs`、`pi_family.rs`、`role_policy.rs`、`role_policy_junction.rs`、`role_policy_probe.py`、`role_policy_transport_probe.py` |
| `src-tauri/src/engine/side_call` | `codex.rs` |
| `src-tauri/src/history` | `reader.rs` |
| `src-tauri/src/host_chat` | `sidechat_tests.rs`、`tests.rs`、`workspace_tools.rs` |
| `src-tauri/src/leader` | `archive.rs`、`branch_delete.rs`、`collaboration_dispatch.rs`、`cost_approval.rs`、`cross_workspace_tests.rs`、`model_policy.rs`、`parent_message_tests.rs`、`parent_messages.rs`、`parent_wakeup.rs`、`parent_wakeup_tests.rs`、`return_budget.rs`、`return_budget_tests.rs`、`tests.rs`、`worker_handoff.rs` |
| `src-tauri/tests` | `ask_live.rs`、`codex_probe.rs`、`plan_review.rs`、`send_path.rs`、`terminal.rs`、`worker_continuity.rs` |
| `src-tauri/tests/fixtures` | `codex_probe.cjs`、`offline_profile.rs` |
| `src-tauri/tests/send_path` | `managed_images.rs` |
| `src/features/chat/components` | `ConversationFooter.tsx`、`ProcessDisclosure.test.tsx`、`conversation-rail.test.tsx`、`use-composer-actions.ts` |
| `src/features/chat` | `cross-session.test.ts`、`cross-session.ts`、`grant.test.tsx`、`handoff-children-lifecycle.test.tsx`、`handoff-children.test.ts`、`handoff-children.ts`、`managed-parent-delivery.ts`、`session-cleanup.ts` |
| `src/features/chat/store` | `engine-events.ts` |
| `src/features/leader` | `CollaborationDispatchCards.test.tsx`、`CollaborationDispatchCards.tsx`、`CollaborationReturnBudget.test.tsx`、`CollaborationReturnBudget.tsx`、`LeaderManagementHost.tsx`、`cost-approval.ts`、`parent-wakeup.test.ts`、`parent-wakeup.ts`、`store.ts`、`types.ts` |
| `src/features/plugins/runtime` | `chat-bridge.ts`、`chat-inbox.ts`、`chat-managed-parent.test.ts`、`task-bridge.test.ts`、`task-conversation-bridge.test.ts`、`task-conversation-bridge.ts`、`task-facade.ts` |
| `src/features/plugins/skill` | `creator-skill-docs.ts` |
| `src/features/settings` | `ArchivedSessionsSection.test.tsx`、`TaskWorkspaceAccess.test.tsx` |
| `src/i18n` | `en.ts`、`zh.ts` |
| `tests/fixtures` | `collaboration-dispatch.json` |
