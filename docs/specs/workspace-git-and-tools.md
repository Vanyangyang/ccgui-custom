# 工作区组织、Git / Worktree、终端与能力扩展契约
> 覆盖范围：`src/features/{projects,files,git,worktree,terminal,skills,mcp,cli-plugins,cli-hooks}/**`、`src/features/settings/WorkspaceEngineAccessCard.tsx`、`src-tauri/src/{workspace_*,session_sidebar*,git*,terminal*,mcp,skills_hub,cli_*}/**`
> 总纲：[docs/ui-ux-spec.zh-CN.md](../ui-ux-spec.zh-CN.md)
> 冻结原文：[docs/archive/ui-ux-spec-2026-12/workspace-git-and-tools.md](../archive/ui-ux-spec-2026-12/workspace-git-and-tools.md)

## 项目组织、会话归属与访问隔离

- **会话侧栏归属**：仅改侧栏，禁改 cwd/历史/所有权/权限；主会话与托管子树只在目标组显一次；禁独立归类协作会话；目标区移除回原归属禁删原区；失败留窗报会话 ID 与冲突。守卫：`session-sidebar-workspace-dialog.test.tsx`、`session_sidebar/tests.rs`
- **批量归类事务**：`get/assign_session_sidebar_workspaces`（1–100 项）仅宿主支持公布；校验原目录与预期归属单事务落盘，冲突整批零写入返 `SESSION_SIDEBAR_ASSIGNMENT_CONFLICT`；请求 ID 防重入、异载荷拒；比对仅规范 Win 盘符/分隔符/尾斜杠。守卫：`session_sidebar_tests.rs`
- **多目录项目组织**：项目嵌侧栏折叠组，无顶栏筛选/身份标；多未归档区新建先开共用选择器，取消不切、不可用禁选；默认成员不可用报错不换根，未登记子目录登记失败禁启；移除仅解绑不删目录/会话/记忆也不扩权；插件 `workspaces.publishProject` 由来源维护。守卫：`NewSessionWorkspaceDialog.test.tsx`、`workspace_projects/tests.rs`
- **跨根文件与仓隔离**：文件树与 `@` 合并成员根，祖先覆盖子目录不重扫，不可用留状态行禁操作；相对链优先当前目录，跨根仅唯一匹配、同名禁选首；Git 变更与底栏分支随选中文件真仓，确认/草稿/晚到按仓隔离；晚到禁恢复已移根。守卫：`project-roots.test.ts`、`repositorySelection.test.ts`
- **AI 与人工整理**：改名、设置与 AI 共用显示名，旧别名禁遮；AI 经 `get_workspace_organization` 读后以 `save_workspace_project` 全量存（禁删/登记/授权/建会话），核指纹防覆并由请求 ID 去重；人工改名遇已移成员报错不重建；工具仅宿主支持公布。守卫：`ProjectMemberNameDialog.test.tsx`、`management/tests.rs`
- **侧栏路径匹配**：Win 盘符路径正/反斜杠与重复分隔符按同路径匹配，留原串大小写/尾斜杠/点段/链接语义；POSIX/远程 URI/UNC 原样比对。守卫：`leader/workspace-path.test.ts`
- **工作区引擎访问限制（静默隔离）**：禁某引擎后宿主拒其运行（主聊/旁聊/托管任务/`session_create`/侧调），MCP 工具与上下文过滤该区及关联会话返同形空结果，禁暴露隔离；覆盖子目录、继承 worktree、侧栏移入及多跳协作后代；设置仅配顶层区，选择器回落允许引擎。守卫：`workspace-engine-access.test.ts`、`workspace_engine_access.rs`

## Git 分支与 Worktree 生命周期

- **分支胶囊与远程检出**：胶囊常驻底栏（展开重读）与变更头，不挂聊天右上；`git_branches` `isCurrent` 在 `git_status` 前兜底；未跟踪限 `128` 且受限目录降非递归；选远程分支物化同名本地跟踪分支（已存在直切、禁覆本地提交或 detached HEAD），排 `origin/HEAD`。守卫：`git.rs`、`ChatPanelHeader.test.tsx`
- **Worktree 子区与默认 Base**：`kind="worktree"`+`parentId` 挂父「WORKTREES」组，父移/归档子行降顶层；折叠呼吸点与展开线程点互斥；默认 base 唯一取 `defaultBaseRef()`（随父实时分支，main/master 转远程同名，手选禁晚到覆写）。守卫：`WorktreeCreateDialog.test.tsx`、`pr-input.test.ts`
- **丢失锁定与创建进度行**：`prunable` 标「目录已丢失」，`locked` 在菜单与删除框复检禁删；`worktree://create-progress` 驱等高三态行（进行中可取消杀进程组清半成品留分支；成功清场按勾开聊；失败/取消留 `role="alert"` 按 `errorKind` 分类重试）。守卫：`git_worktree.rs`、`git_worktree_process_tests.rs`
- **分级删除与父级联提示**：删除预检未提交/未推送/合入态（注 squash 误报）及活会话/终端；「删本地分支」默认不勾，仅勾允许 `-D`，孤儿回 `prune`、残留走横幅，删后移登记；父移/归档列受影响分支确认，父移除只删登记绝不级联删磁盘。守卫：`DeleteWorktreeDialog.test.tsx`

## 文件预览与内置终端

- **文件 Markdown 预览**：`MarkdownPreview` 用 Streamdown 静态模式渲染 GFM/代码/数学/Mermaid，token 经 `globals.css` 桥接随 `.dark` 翻；外链 `openExternal`（关二次弹层），本地图按文件旁解析；Mermaid 懒渲染，编辑用 deferred 草稿。守卫：无
- **终端页签收敛**：同 ID 并发打开合并，检查/创建/登记串行，关/退等在途创建完成后回收；已删页签晚到即关，旧输入与启动脚本禁重建/写；收起/切区/重挂载保活；PTY 失败禁留 shell，32 上限含创建中。守卫：`terminal/sessions.test.ts`、`terminal/tests.rs`
- **终端路径链接修饰键**：绝对路径单击禁唤文件管理器，须 macOS `⌥`+点 / Win·Linux `Ctrl`+点 reveal；macOS 关 `altClickMovesCursor` 防挪光标，右键菜单不受限。守卫：`terminal/links.test.ts`

## CLI 插件、钩子、Skills 与 MCP

- **CLI 插件与 AGY 组织策略**：区分未接入/未安装/未知，卸载前确认且操作/重读禁改，失败留旧清单禁写；插件 MCP 只读示来源不冒充运行也不直启；AGY 组织禁用仅传稳定错误码示本地化提示，严禁泄 stdout/stderr/令牌/请求头/载荷。守卫：`CliPluginsSection.test.tsx`、`cli_plugins/agy.rs`
- **CLI 钩子快照与版本写核**：按引擎与区示配置快照，分启停与 Codex 历史信任（停用可见、历史信任不冒充启用、快照非运行态），禁泄参数/环境变量/载荷；Codex 非受管与 AGY 命名钩子启停核版本并写后复核，启用不授信，失败禁假成功。守卫：`CliHooksSection.test.tsx`、`cli_hooks_tests.rs`
- **Skills 行内精简与发现对齐**：行内只画有副本（含丢失红点）引擎，未纳管副本禁删不降透明；只读来源详情禁用示原因禁隐，移除分已删与 `kept`；同步表限高滚动底动作常驻；发现页禁预取 `SKILL.md`，详情与安装同目录对齐，失配报 `not_found`。守卫：`SkillsSection.test.tsx`、`DiscoverPane.test.tsx`
- **MCP 分层与 `/mcp` 同源**：配置启用与运行连接（带来源会话与采集时间）分离，按 `support`（`native`/`plugin`/`none`）分不支持与未配，不可写挂锁标；Claude 写 `~/.claude.json` `disabledMcpServers`（无区降只读）；`/mcp` 与设置共 `useMcpInventory`，用户同名命令优先。守卫：`McpSection.test.tsx`、`McpCommandPanel.test.tsx`
- **MCP 显式探测与清理**：自动/手动/全检共队列，按条目+配置哈希+区去重，并发限 `4`、TTL `3min`，旧结果禁覆新；`initialize`+`tools/list` 后整组杀进程不留孤儿，Win 隐控制台，回环绕代理，缺字段禁判已连接。守卫：`probe-store.test.ts`、`mcp/probe/tests.rs`

## 自开发工程目录保护

- **自开发目录徽章与知情移除**：按 `live_update` `sourceRoot`、`selfDevWorkspacePath:v1` 与顶层 `ccgui-custom` 识别，移除留路径；侧栏与归档显紫标 `自开发` 徽章；移除经 `RemoveSelfDevWorkspaceConfirm` 勾选知情同意（不删磁盘）；设置→工作区与更新页提供重开及一键「构建并热更新」（无 `ready` 也可直建 `self-dev-manual-build`）。守卫：`self-dev-workspace.test.tsx`
