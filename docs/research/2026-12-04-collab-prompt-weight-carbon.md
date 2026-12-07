# CCGUI 协作提示词与工具负载独立复查报告

- **调查日期**：2026-12-04
- **调查视角**：由 Claude 主会话派驻至 `G:\VibeProj\ccgui-custom` 的 AGY 协作会话（模型：Gemini 4 Carbon (High)，会话 ID：`d5115b3d-0245-414c-89b7-b439be20768f`）
- **方法论**：先在零预设立场下完成**自我上下文观察**、**自身 SQLite 会话库只读实测**与**三引擎源码链路独立推演**，锁定结论后再分段对照既有报告 `docs/research/2026-12-04-collab-prompt-weight.md` 并评估候选方案。全程只读，未修改任何业务或测试源码。

---

## 1. 核心结论

**对协作会话而言确实明显过重，且真正的头号负载并非宿主系统提示文本，而是随路全量展开的 MCP 工具定义与跨工作区目录污染。**

以本次正在运行的 AGY 协作会话自身 `gen_metadata` 模型请求快照实测（`d5115b3d-0245-414c-89b7-b439be20768f.db`）：
1. **单轮固定基底开销达 113,494 B**（`system_instruction` **51,436 B** + 44 个顶层工具声明 **62,058 B** protobuf 字节）。
2. **其中可归因于 CCGUI 宿主的固定注入与挂载高达 52,766 B（占基底总量的 46.5%）**，按体量排序依次为：
   - **第一大头：`ccgui` MCP 工具定义 36,224 B**（实测 protobuf；26 个工具全部作为 AGY `Eager` 顶层声明展开，占全部 44 个工具体积的 **58.4%**，外加 `<mcp_servers>` 列表 **453 B**）。
   - **第二大头：宿主追加系统提示 `acp_system_prompt` 10,965 B**（实测；含角色说明 **1,335 B**［当前未激活工作树源码已增至 **1,607 B**］+ 交互卡片与展示说明 **6,775 B** + 工作区路由地图 **2,851 B** + 分隔换行 **4 B**）。
   - **第三大头（隐蔽污染）：全局 `granted_roots` 带入的无关工作区规则 5,029 B**（实测；因 `engine/mod.rs:1427` 将历史授权目录全量混入 `additional_dirs`，触发 AGY 自动加载无关游戏仓库 `VESPERIX-refactor-plan\AGENTS.md`）。
   - **跨会话消息包装头：95 B**（实测；首条委派消息前缀）。
3. **有效载荷比极低**：对于占绝大多数比例的“单工作区代码实现/审查/调研”叶子协作会话，真正用得上的宿主引导与工具不足 **3.5 KiB**，其余 **>48 KiB** 属于不会调用的管理面工具、明确声明跳过报告场景的 `ccgui-ui` 卡片语法，以及跨项目目录污染。

---

## 2. 自我观察与自身会话库实测

### 2.1 模型自我观察（定性盘点，模型自述不作精确字节依据）

在未读取任何外部文件前，直接审视当前协作会话可见的上下文结构，可观察到以下由宿主注入或间接引入的内容：

1. **系统提示末尾追加的三个连续宿主块**（位于 AGY 原生 `</user_information>` 之后、首条 `<USER_REQUEST>` 之前）：
   - **协作会话角色说明**：无 XML 标签包裹的英文段落，以 `"You are the collaboration session for this assignment."` 开头，规定在分配工作区作业、正常输出正文、末尾附带含 `summary`/`artifacts`/`evidence`/`acceptance`/`unresolved` 的 JSON 对象、禁止用 `send_message` 汇报进度，仅真实问题使用 `send_message(intent="question")`。
   - **展示与交互式卡片能力块**：由 `<ccgui-presentation-capabilities>...</ccgui-presentation-capabilities>` 包裹，前大半篇幅为 `ccgui-ui` 交互卡片 DSL 语法、组件签名、允许的 `@Round`/`@Sum` 等函数及两段示例；末尾三段分别为 `Images:`（生成图片用 Markdown 绝对路径内嵌）、`Task labels:`（工具状态栏摘要如 `toolSummary` 使用用户回复语言）和 `Chat links:`（`ccgui://chat/<engine>/<session_id>` 内部跳转链接）。
   - **工作区路由地图块**：以 `[CCGUI Workspace Routing Map (read-only)]` 开头，展开了 `Project: VESPERIX`（11 个子工作区及描述）、`Project: Ego Lite / Colab` 以及 9 个 `Registered local workspaces`，末尾附跨工作区派发提示句。
2. **首条用户请求顶部的来源信封**：`<USER_REQUEST>` 首行带 `[Message from CC GUI {"engine":"claude","session_id":"1d0edc79-..."}]` 前缀。
3. **MCP 工具挂载差异（关键观察）**：
   - 在 `<mcp_servers>` 索引中，`context-mode`（11 个）、`cua-driver`（53 个）、`cursor-bridge`（7 个）、`fastctx`（4 个）共 4 个全局 MCP server 的工具**全部标为 `Lazy:`**，未在顶层函数声明区展开 JSON Schema，仅通过 `call_mcp_tool` 按需调用；
   - **唯独 `# ccgui` 下的全部 26 个工具均标为 `Eager:`**，并在顶层函数声明区完整展开了 `mcp_ccgui_*` 的描述与参数 Schema（包括 `session_create`、`install_plugin`、`reload_plugin`、`prepare_self_update`、`save_workspace_project`、`assign_session_sidebar_workspaces` 等管理面工具），且每个工具都被额外塞入了一个必填的 `toolSummary` 字符串参数。
   - 同时观察到：**`ccgui` MCP Server 的 `ServerConfig.instructions`（`Contact saved chats only...`）并未内联出现在可见的系统提示词正文中**。
4. **意外的跨工作区污染观察**：
   - `<user_information>` 的 `Active Workspaces` 除当前 `G:\VibeProj\ccgui-custom` 外，还列出了 `VESPERIX-refactor-plan`、`spellcast`、`vesperix-workbench` 等共 8 个目录；
   - `<user_rules>` 中除全局规则和本仓库 `AGENTS.md` 外，**赫然混入了整份 `<RULE[G:\u2dProject\u6project\VESPERIX-refactor-plan\AGENTS.md]>`**，`<skills>` 中也混入了 `vesperix-memory`。

### 2.2 自身会话 SQLite 库只读实测

使用 `node:sqlite` 的 `new DatabaseSync(dbPath, { readOnly: true })` 并执行 `PRAGMA query_only=ON`，原位读取本会话数据库 `%USERPROFILE%\.gemini\antigravity-cli\conversations\d5115b3d-0245-414c-89b7-b439be20768f.db` 及 AGY 本机 MCP 缓存目录 `%USERPROFILE%\.gemini\antigravity-cli\mcp\ccgui\`。

#### 表 2-1：本会话 SQLite 宿主相关文本与系统提示词分段实测

| 测量项 | 实测来源（表 / protobuf 路径） | UTF-8 字节数 | 说明 |
|---|---|---:|---|
| `acp_system_prompt` 总长 | `trajectory_metadata_blob` 键值对 `"acp_system_prompt"` & `gen_metadata` `f1.1` 末尾 | **10,965 B** | 10,275 字符，与系统提示末尾追加区逐字节一致 |
| ├ 协作角色说明（线上运行版） | `acp_system_prompt` 第 1 段 | **1,335 B** | 派生本会话的宿主进程采用略早编译版本；当前工作树源码 `leader.rs:2534` 为 **1,607 B**（+272 B） |
| ├ 卡片与展示说明块 | `acp_system_prompt` 第 2 段（同磁盘 `capability-instructions.txt`） | **6,775 B** | 闭标签内 6,773 B + 文件尾 `\r\n` 2 B（纯 LF 为 6,749 B）；其中第 1–22 行卡片 DSL 占 **5,323 B**，第 23–26 行图片/任务标签/链接占 **1,452 B** |
| ├ 工作区路由地图 | `acp_system_prompt` 第 3 段 | **2,851 B** | 动态生成（源码预算上限 `MAX_ROUTING_BYTES = 4,096 B`） |
| └ 块间双换行分隔符 | 2 处 `\n\n` | **4 B** | `1,335 + 2 + 6,775 + 2 + 2,851 = 10,965 B` |
| 首条委派消息来源头 | `steps[idx=0].step_payload` | **95 B** | 单行头 93 B + `\n\n` 2 B |
| **模型请求 `system_instruction` 全长** | `gen_metadata` `f1.1` | **51,436 B** | 含 AGY 原生提示、技能索引、用户规则与 `acp_system_prompt` |
| ├ AGY 原生固定各节（10 节合计） | `<identity>` 至 `<cli_overrides>`（不含 `<mcp_servers>`/`<skills>`/`<user_rules>`/`<user_information>`） | **10,553 B** | `<artifacts>` 3,529 B、`<subagents>` 1,792 B、`<slash_commands>` 1,528 B 等 |
| ├ `<mcp_servers>` 节（含 `# ccgui` 列表） | `gen_metadata` `f1.1` | **2,095 B** | 其中 `# ccgui\nEager:\n...` 26 个工具名列表实测 **453 B** |
| ├ `<skills>` 索引节 | `gen_metadata` `f1.1` | **6,579 B** | 仅名称、路径与一句话描述（渐进式披露），含混入的 `vesperix-memory` |
| ├ `<user_rules>` 节 | `gen_metadata` `f1.1` | **20,288 B** | `user_global` 7,662 B + `ccgui-custom\AGENTS.md` 7,329 B + **跨区污染 `VESPERIX-refactor-plan\AGENTS.md` 5,029 B** + 外层标签 |
| ├ `<user_information>` 节 | `gen_metadata` `f1.1` | **943 B** | 含 8 个 `Active Workspaces` 路径列表 |
| └ 末尾追加 `acp_system_prompt` | `gen_metadata` `f1.1` 尾部 | **10,965 B** | 占整个 `system_instruction` 的 **21.3%** |
| 磁盘缓存 `mcp/ccgui/instructions.md` | `~/.gemini/antigravity-cli/mcp/ccgui/instructions.md` | **1,870 B** | **实测未进入 `gen_metadata` `f1.1` 系统提示词**，仅落盘供手动查阅 |

#### 表 2-2：本会话模型请求中全部 26 个 `ccgui` 工具声明实测明细

在 `gen_metadata` `f1.8`（repeated `FunctionDeclaration`）中，共实测到 **44 个顶层工具声明，合计 62,058 B**（不含外层 tag 字节）：其中 18 个 AGY 原生工具共 **25,834 B（41.6%）**，**26 个 `mcp_ccgui_*` 工具共 36,224 B（58.4%）**。对比磁盘缓存目录 `~/.gemini/antigravity-cli/mcp/ccgui/` 下 26 个 `<tool>.json` 的 **29,203 B**，进入模型请求时**净膨胀了 +7,021 B（+24.0%）**。

根因核查：AGY 将 MCP 工具编译为顶层 `FunctionDeclaration` 时，对每个工具自动执行了两项改写：
1. 在 `description` 头部固定前置 `"This is a tool from the ccgui MCP server.\n"`（**42 B × 26 = 1,092 B**）；
2. 在 `parameters.properties` 与 `required` 中强制注入必填字段 `toolSummary`（含约 194 B 的英文说明，26 个工具重复注入，**仅此一项即膨胀约 5,900 B**）。

| 序号 | 工具名（`mcp_ccgui_*`） | 分类 | 磁盘 `.json` 实测 | 请求内描述实测 (`f1.8.2`) | 请求内总声明实测 (`f1.8`) | 协作会话常见度 |
|---:|---|---|---:|---:|---:|---|
| 1 | `send_message` | 跨会话通信 | 4,342 B | 1,303 B | **4,605 B** | 低频（仅向主会话提真问题） |
| 2 | `task_spawn` | 子任务管理 | 3,044 B | 918 B | **3,308 B** | 低频（仅跨原子区嵌套派发；含动态模型提示） |
| 3 | `coordinate_self_update` | 宿主自更新 | 1,889 B | 280 B | **2,158 B** | 仅 `ccgui-custom` 源码改动验证后 `ready` |
| 4 | `read_chat` | 历史会话只读 | 1,773 B | 470 B | **2,017 B** | 极低频（仅明确授权或群组互查） |
| 5 | `session_create` | 独立根会话创建 | 1,594 B | 257 B | **1,863 B** | **0%（服务端对协作会话 100% 硬拒绝）** |
| 6 | `task_wait` | 子任务管理 | 1,402 B | 617 B | **1,679 B** | 低频（仅派出嵌套子任务后等待） |
| 7 | `save_workspace_project` | 工作区项目编排 | 1,325 B | 315 B | **1,594 B** | **几近 0%（宿主全局编排写操作）** |
| 8 | `search_chats` | 历史会话检索 | 1,296 B | 414 B | **1,535 B** | 极低频（仅明确授权查历史） |
| 9 | `task_send` | 子任务管理 | 1,243 B | 398 B | **1,512 B** | 低频（仅嵌套子任务追发） |
| 10 | `acknowledge_message` | 关联收件箱 | 1,146 B | 407 B | **1,415 B** | 低频条件必需（收到中途约束/修正时） |
| 11 | `assign_session_sidebar_workspaces` | 侧边栏分组编排 | 1,054 B | 379 B | **1,323 B** | **几近 0%（GUI 侧栏整理操作）** |
| 12 | `get_message_status` | 跨会话通信 | 1,005 B | 426 B | **1,272 B** | 低频（`send_message` 状态核对） |
| 13 | `read_messages` | 关联收件箱 | 974 B | 329 B | **1,243 B** | 低频条件必需（收件箱非空时） |
| 14 | `prepare_self_update` | 宿主自更新 | 896 B | 234 B | **1,165 B** | **几近 0%（主对话受用户指令才打包提交）** |
| 15 | `task_list` | 子任务管理 | 827 B | 330 B | **1,109 B** | 低频（仅嵌套子任务查看） |
| 16 | `list_chats` | 历史会话列表 | 815 B | 412 B | **1,062 B** | 极低频 |
| 17 | `install_plugin` | 插件管理 | 689 B | 233 B | **958 B** | 极低频（仅插件开发安装专门任务） |
| 18 | `task_answer_question` | 子任务管理 | 603 B | 216 B | **872 B** | 低频（仅回答嵌套子任务提问） |
| 19 | `get_self_update_status` | 宿主自更新 | 553 B | 215 B | **835 B** | 极低频 |
| 20 | `get_plugin_status` | 插件管理 | 561 B | 192 B | **830 B** | 极低频 |
| 21 | `reload_plugin` | 插件管理 | 485 B | 182 B | **754 B** | 极低频 |
| 22 | `task_renew` | 子任务管理 | 421 B | 161 B | **690 B** | 极低频 |
| 23 | `task_stop` | 子任务管理 | 382 B | 200 B | **651 B** | 极低频 |
| 24 | `get_session_sidebar_workspaces` | 侧边栏分组编排 | 341 B | 208 B | **638 B** | **几近 0%** |
| 25 | `get_workspace_organization` | 工作区项目只读 | 315 B | 186 B | **612 B** | 低频（地图截断或跨区核对时） |
| 26 | `list_plugins` | 插件管理 | 228 B | 113 B | **524 B** | 极低频 |
| **合计** | **26 个工具（另有 4 个 `workspace_*` 默认移除）** | — | **29,203 B** | **9,395 B** | **36,224 B** | — |

---

## 3. 全量注入块清单：主会话 vs 协作会话 × 三引擎（问题 1）

宿主指令统一在 `src-tauri/src/engine/mod.rs:1466-1540` 组装，按 **`role` → `CHAT_PRESENTATION` → `workspace_routing` → `plugin_instructions` → `group_roster` → `role_policy`** 顺序以 `\n\n` 连接（辅助函数见 `src-tauri/src/engine/host_instructions.rs:17-47`）：

| 注入块 / 载荷 | 源码入口 | 主会话（Main） | 协作会话（Collab） | Claude 通道 | Codex 通道 | AGY 通道 |
|---|---|---|---|---|---|---|
| **1. 会话角色说明 (`role`)** | `leader.rs:2528-2550, 3224`；`host_chat.rs:112-122` | 无活跃未回收分支时 **762 B**（`role(false)`）；保有未回收直接分支时前置 99 B 变为 **861 B**（`owned_task_instructions`）（源码计算） | 当前工作树源码 **1,607 B**（`role(true)`；隔离态 **1,343 B**）；线上二进制实测 **1,335 B** | 写入临时文件，经 `--append-system-prompt-file` 追加（`host_instructions.rs:102-111`） | 经 `config/read` 读取用户 `developer_instructions` 后拼接，随 `thread/start` 或 `thread/resume` 的 `developerInstructions` 发送（`codex_app.rs:2561-2579, 2651-2653`） | ACP 支持 append 时随 `session/new` 或 `session/load` 的 `_meta.antigravity.systemPrompt.append` 注入；旧 ACP 或 `--print` 回退至临时插件 `rules/AGENTS.md`（`agy_acp_driver.rs:809-835`、`agy.rs:133-229`） |
| **2. 交互卡片与展示能力 (`CHAT_PRESENTATION`)** | `src/features/interactive-answer/capability-instructions.txt`；`host_instructions.rs:8-15, 41-47` | **6,775 B**（磁盘 CRLF 实测；LF 为 6,749 B） | **6,775 B**（与主会话完全相同；`ordinary_local_chat == true` 即无差别注入） | 同上（同文件拼接） | 普通路径同上；**但批准计划恢复分支 `codex_app.rs:3257-3261` 未调 `with_chat_presentation`，此处为 0 B** | 同上 |
| **3. 工作区路由地图 (`workspace_routing`)** | `workspace_projects.rs:461, 479-820` | 视注册表动态生成，本机实测 **2,851 B**，硬上限 **4,096 B**，单工作区无项目时 **0 B** | **2,851 B**（上限 **4,096 B**；与主会话完全相同） | 同上（按 `"claude"` 过滤禁用工作区） | 普通路径按 `"codex"` 过滤；`codex_app.rs:3251` 调无引擎过滤版 `routing_instructions` | 同上（按 `"agy"` 过滤） |
| **4. 插件固定指令 (`plugin_instructions`)** | `engine/plugin_instructions.rs:51-77` | 默认 **0 B**；命中绑定时上限 16,000 UTF-16 码元（UTF-8 最高约 **48 KiB** + 标签） | 默认 **0 B**；命中绑定时同左 | 同上 | 普通路径同上；`codex_app.rs:3257` 恢复分支未拼 | 同上 |
| **5. 协作群组名册 (`group_roster`)** | `chat_groups.rs:22-23, 1296-1454`；`engine/mod.rs:1500` | 上限 **1,536 B**（最多 16 成员）；**注意：`engine/mod.rs:1500` 限定 `!detached_worker`，而常规本机聊天默认走 `--task-worker`（`detached_worker == true`），故常规路径实为 0 B** | 同左：因受管分支若走 worker 同样 `detached_worker == true`（本会话实测 **0 B**）；仅非 worker 路径或 `codex_app.rs:3254` 注入 | 仅非 detached worker 时拼入 | `codex_app.rs:3254` 会拼入；普通 worker 路径跳过 | 仅非 detached worker 时拼入 |
| **6. 原生角色隔离 (`<ccgui-role>`)** | `collaboration_policy.rs:17`；`role_policy.rs:44-56` | 生产环境 `AUTO_NATIVE_ROLE_ISOLATION = false`，恒为 **0 B**（测试开启时 **560 B**） | 生产环境恒为 **0 B**（测试开启时 **537–571 B**） | 测试隔离态追加 | 测试隔离态追加 | 测试隔离态追加 |
| **7. MCP `ServerConfig.instructions`** | `host_chat.rs:3348-3368` | 普通工作区 **1,643 B**；`ccgui-custom` 工作区 **1,870 B**（源码计算 & 磁盘实测） | **与主会话完全相同**（1,643 B / 1,870 B） | 经 `--mcp-config` 连接 stdio MCP 后由 Claude Code 处理 | 经 `-c mcp_servers.ccgui.*` 连接后由 Codex 编入 developer MCP 指令段 | 写入 `~/.gemini/antigravity-cli/mcp/ccgui/instructions.md`（1,870 B），**实测不进 `system_instruction`** |
| **8. MCP 工具定义 (`tools/list`)** | `host_chat.rs:876-905, 3022-3344` | 普通工作区 **23 个**（原始描述+schema 约 25.6 KiB）；`ccgui-custom` **26 个**（磁盘 `.json` 实测 **29,203 B**） | **与主会话完全相同**（23 个或 26 个；`get_host_capabilities` 未按 `is_managed_child` 区分工具集） | `--mcp-config` 暴露全集；`claude.rs:198-202` 仅预批 6 个 `mcp__ccgui__task_*` | `-c mcp_servers.ccgui.*` 暴露全集（仅在未启用的 `role_policy` 分支才传 `enabled_tools` 收窄为 11 个） | `session/new` / `session/load` 的 `mcpServers` 暴露全集；**AGY 全部按 `Eager` 展开，实测 26 工具占 36,224 B** + `<mcp_servers>` 列表 **453 B** |
| **9. 全局授权目录 (`granted_roots`)** | `engine/mod.rs:1427`；`agy_acp_driver.rs:789-813` | 最多 32 个历史授权目录传给 `--add-dir` / `additionalDirectories` | **与主会话相同**（未限制为子任务所属工作区） | 仅作 CLI `--add-dir` 权限白名单，不自动拼外部规则 | 仅作配置透传 | URI 字典序大于当前 cwd 的目录进入 ACP `additionalDirectories`，**触发 AGY 自动加载外部目录的 `AGENTS.md` 与 skills（本会话实测污染 +5,029 B）** |
| **10. 跨会话消息头 / 父唤醒提示** | `leader.rs:4280, 5673`；`parent_wakeup.rs` | 收到完成/问题唤醒时注入单条约 **357–449 B**（源码计算）的用户侧提示 | 初始委派与 `task_send` 追发消息前加 `[Message from CC GUI {...}]\n\n`，本会话实测 **95 B** | 位于对应轮次 user 消息头部 | 位于对应轮次 user 消息头部 | 位于对应轮次 `<USER_REQUEST>` 头部 |

---

## 4. AGY 专项机制深挖（问题 2）

### 4.1 AGY 通过什么通道收到宿主文本？
源码（`src-tauri/src/engine/agy.rs:58-75, 133-229`、`agy_acp.rs:909-958`、`agy_acp_driver.rs:802-836, 1644-1709`）共有**主备两条通道**，按运行条件自动选择：

1. **主流常驻 ACP 通道（`_meta.antigravity.systemPrompt.append`）**：
   - 本地个人订阅对话默认走 `agy acp --stdio` 池化进程（`acp_turn_requested == true`）。
   - Worker 启动握手 `initialize` 时检查响应 `/agentCapabilities/_meta/antigravity/systemPrompt/append`（`agy_acp.rs:909-912`）。当前本机 AGY CLI 支持该能力（返回 `true`）。
   - 当 `supports_system_prompt_append == true` 时，`session_params()`（`agy_acp_driver.rs:809-835`）将 `host_instructions` 放入 `session/new`（新建）或 `session/load`（恢复）RPC 参数的 `_meta.antigravity.systemPrompt.append` 字段，**并且故意不把 `slot_plugin_root` 加入 `additionalDirectories`**，防止重复加载。
   - 本会话 SQLite 实测完全证实了这一路径：`trajectory_metadata_blob` 记录了键 `"acp_system_prompt"`（10,965 B），`gen_metadata` 中该文本直接拼接在 `system_instruction` 的 `</user_information>` 之后，而未出现在 `<user_rules>` 的 `<RULE[...]>` 标签内。
2. **回退规则文件通道（`.agents/plugins/ccgui-host/rules/AGENTS.md`）**：
   - 仅在两类场景触发：① 旧版 ACP 未声明 `systemPrompt.append` 能力时，`session_params()` 将 `slot_plugin_root` 加入 `additionalDirectories`，由 AGY 扫描 worker 槽位下的 `rules/AGENTS.md`（每次归还池时 `scrub_worker_slot` 会将该文件清空为 0 B）；② Vertex 桥接模型、WSL 远程工作区或环境变量 `CCGUI_AGY_DISABLE_ACP=1` 走传统 `--print` CLI 时，`agy.rs:109, 187-228` 创建单次临时目录写入 `.agents/plugins/ccgui-host/rules/AGENTS.md` 与 `mcp_config.json`，通过 `--add-dir` 挂载并在运行结束后清理。

### 4.2 `ccgui` 的 MCP 工具定义是否全部进入 AGY 的模型输入？
**是，100% 全部进入每次模型请求的顶层工具声明，没有任何按需折叠。**
- 自我观察与 `gen_metadata` `f1.8` 实测双重确认：`HostChatServer` 对当前会话暴露的全部 **26 个工具**均被 AGY 标记为 `Eager`，完整展开为 26 条顶层 `FunctionDeclaration`（实测 **36,224 B**），外加 `system_instruction` `<mcp_servers>` 节中的 `# ccgui\nEager:` 名称清单（**453 B**）。
- 相反，`HostChatServer::get_info()` 返回的 `ServerConfig.instructions`（**1,870 B**）被 AGY 转存为本地文件 `~/.gemini/antigravity-cli/mcp/ccgui/instructions.md`，**没有**放入每次请求的 `system_instruction`。因此缩减 `host_chat.rs:3355-3366` 的 `instructions` 对 Claude/Codex 有效，但对 AGY 常驻上下文的改善为 **0 B**；对 AGY 真正立竿见影的是**减少暴露的工具个数或精简工具参数 Schema**。

### 4.3 AGY 有没有按需加载工具或按会话过滤工具的能力或配置？
1. **AGY 客户端侧无公开配置开关可控**：
   - 核查本机 `~/.gemini/config/mcp_config.json`、内置文档 `agy-customizations/docs/mcp_servers.md` 以及 `agy acp --help` / `agy mcp add --help`：全局 `mcp_config.json` 中的 `context-mode`、`cua-driver`、`cursor-bridge`、`fastctx` 并未配置任何特殊字段（仅有 `command`、`args`、`env`、`disabled`），AGY 内部自动将全局 `mcp_config.json` 的外部工具归入 `Lazy`（仅通过 `call_mcp_tool` 延迟读取磁盘 `<tool>.json`）；但对于通过 ACP `session/new` / `session/load` 参数 `mcpServers: [...]` 传入的会话级 MCP Server（如 `ccgui`），AGY 一律按 `Eager` 全量注入顶层声明。
   - AGY 的 `mcp_config.json` Schema 与 CLI 参数均**不提供**类似 Codex `-c mcp_servers.ccgui.enabled_tools=[...]` 的工具白名单字段，也无强制将 ACP 会话级 MCP 设为 `Lazy` 的公开参数。
2. **CCGUI 服务端侧已具备零成本按会话过滤的完整架构**：
   - 尽管 AGY 客户端侧不能配过滤，但每个会话连接的 `ccgui --host-chat-mcp` 子进程在启动时都会先调用内部认证接口 `get_host_capabilities`（`host_chat.rs:876-905, 3408`），拿到专属于当前 `run_id` 的能力位，再由 `HostChatServer::build_visible_tools`（`host_chat.rs:3022-3074`）动态调用 `router.remove_route(name)` 裁剪 `tools/list` 结果。
   - 目前之所以主会话和协作会话拿到完全一样的 23/26 个工具，仅因为 `get_host_capabilities` 尚未把 `crate::leader::is_managed_child(&run_id)` 作为过滤维度传给 `build_visible_tools`。只要在服务端补上这一布尔位，**无需依赖 AGY/Claude/Codex 任何客户端侧实验特性，三引擎协作会话即可同步、确定性地卸掉无关工具**。

---

## 5. 会话中途变化项与提示词缓存影响（问题 3）

按模型供应商的前缀缓存（Prefix Caching）机制，**工具声明列表**与**系统/开发者提示词**位于对话历史之前；这两处发生任何 1 字节改动，都会使后续整段系统提示与全部历史对话轮次的缓存前缀在当轮失效：

| 变化源 | 代码位置 | 触发时机与字节变动 | 缓存影响等级 |
|---|---|---|---|
| **1. 主会话首次拥有受管分支时的角色前缀插入** | `leader.rs:2544-2548, 3224`；`host_chat.rs:116-121` | 主会话首轮无分支时用 `role(false)`（762 B）；一旦调用 `task_spawn` 创建首个协作分支，下一轮（如完成唤醒轮）立即切换为 `owned_task_instructions()`（861 B），**在全部宿主提示词最开头插入 99 B 前缀**；直到所有直接分支均被 `reclaimed` 才退回 | **高（必破缓存）**：因插入位置在最头部，导致其后紧跟的 6,775 B 卡片说明与 2,851 B 路由地图在主会话进入协作态的关键轮次全部无法复用前缀 |
| **2. `task_spawn` 动态可用模型描述拼接** | `host_chat.rs:3064-3071`；`leader/model_policy.rs:54-94` | 每次 MCP 启动时实时读取 `settings` 与 `list_engines()`，将 `Available engines now: ...` 拼入 `task_spawn` 工具描述尾部（本会话实测追加约 210 B） | **中**：同会话内不改设置则稳定；但用户在设置中调整默认模型、允许模型列表或引擎启停后，下一轮 `tools/list` 描述即变，击穿工具层及后续全部缓存 |
| **3. 工作区路由地图实时查询重建** | `workspace_projects.rs:479-820` | 每次普通提交实时查 `workspaces`、`plugin_kv` 与 `settings` | **中**：对话期间若新增/重命名/归档工作区、调整项目成员或引擎访问开关，路由块即变（因其位于卡片说明之后，不会破坏前面的角色与卡片前缀，但会破坏其后的对话历史缓存） |
| **4. 全局 `granted_roots` 新增授权目录（AGY 特有放大）** | `engine/mod.rs:1427`；`agy_acp_driver.rs:789` | 用户在**任意**聊天中点击授权新目录写入 `granted_roots` | **中–高（AGY）**：下一轮 `additionalDirectories` 改变；若新目录排在 cwd 之后且含 `AGENTS.md`/skills，AGY 会直接改写 `system_instruction` 中部的 `<skills>`、`<user_rules>` 与 `<user_information>` |
| **5. 群组名册成员状态与标题变化** | `chat_groups.rs:1336-1454` | 包含各成员实时 `status=active\|idle` 与会话标题（自动起标题完成后也会变） | **潜在高，当前低**：设计上每当子任务启停或自动命名都会变，但因 `engine/mod.rs:1500` 有 `!detached_worker` 守卫，常规 worker 路径下当前未注入；仅在非 worker 路径或 `codex_app.rs:3254` 生效 |
| **6. 插件固定政策变更** | `engine/plugin_instructions.rs:51-77` | 绑定插件更新 `version` 或 `text` | **低**：仅在使用固定指令插件且中途换版时变化 |

> **正面设计核实**：跨会话收件箱状态（`host_chat.rs:2773-2796` `call_with_inbox` 仅在收件箱非空时向 MCP 工具返回 JSON 附加 `"inbox"` 字段）、`[Message from CC GUI ...]` 来源头以及主会话完成唤醒文本，均只追加在最新一轮工具输出或用户消息处，**不会污染系统提示词前缀，对历史前缀缓存友好**。

---

## 6. 协作会话常见任务的实用性甄别（问题 4）

协作会话的核心职责是**在指定单一工作区内独立完成编码、测试、调研或素材生产，并向直接父会话交付结构化回执**。按实际使用频率拆解现有载荷：

1. **高频真正用得上的部分（合计仅约 1.8–2.8 KiB）**：
   - **协作角色核心契约**（约 1.0–1.3 KiB）：明确受管子会话身份、工作区写入边界、正常输出报告 + 末尾结构化 JSON 回执字段定义、禁止用 `send_message` 交差、仅遇前提冲突或需主会话拍板时用 `send_message(intent="question")` 并停手。
   - **简短展示约定**（来自 `capability-instructions.txt` 第 23–25 行，原长约 1.45 KiB，可压至 ~350 B）：特别是 **`Task labels`**（指导协作会话将 `run_command` 的 `toolSummary` / Bash description 写成与回复同语言的自然短摘要，直接决定用户在 CCGUI 状态栏看到的子任务实时进度体验）和 **`Images`**（生成视觉产物时内嵌路径）。
2. **低频条件性用得上的部分（仅特定类型子任务需要）**：
   - **提问与中途修正工具（4 个，AGY 实测共 5,345 B）**：`send_message`、`get_message_status`、`read_messages`、`acknowledge_message`——虽然多数顺畅子任务 0 次调用，但一旦主会话中途发来 `constraint`/`correction` 或子任务发现前提错误需提问，这 4 个工具是唯一合规安全通道，**应当保留**（其中 `send_message` 4,605 B 的超长描述可大幅瘦身）。
   - **嵌套子任务工具（7 个 `task_*` 共 9,821 B）+ 工作区路由地图（2,851 B）+ `get_workspace_organization`（612 B）**：仅当协作会话自身充当二级协调者、需要跨原子工作区再派孙会话时才用得上；对于 **90% 以上的叶子执行子会话**完全闲置。
   - **`coordinate_self_update`（2,158 B）**：仅当协作会话工作区恰好是 `ccgui-custom` 且修改了宿主源码通过验证后登记 `action="ready"` 时使用（宿主已按 `workspace_allows_self_update` 在非本仓工作区自动隐藏了全部 3 个自更新工具，这一点现有过滤是合理的）。
3. **基本或彻底用不上的常驻噪音（在 `ccgui-custom` AGY 协作会话中实测合计逾 28 KiB！）**：
   - **`ccgui-ui` 交互式卡片 DSL 说明与示例（5,323 B；整文件 6,775 B）**：`capability-instructions.txt` 第 5 行自己已写明 `"Skip the card for ... status/completion reports, source reviews, implementation plans, and acceptance checklists"`——而这四类恰恰覆盖了协作会话 99% 的产出形态；更有甚者，主会话通过 `task_wait` 读取的是 `return_budget::receipt()` 提取的纯文本回执（`safe_text` 会直接剥离代码块结构与尖括号），卡片根本无法跨回执传给主会话模型。
   - **`session_create`（AGY 实测 1,863 B / 磁盘 1,594 B）**：`session_spawn.rs:257-259` 硬编码检查 `branch_parent(...)?.is_some()`，协作会话一旦调用必定报错 `SPAWN_CALLER_NOT_ROOT`，100% 是死工具。
   - **宿主编排与管理面工具（8 个，AGY 实测共 8,619 B）**：`save_workspace_project`（1,594 B）、`assign_session_sidebar_workspaces`（1,323 B）、`get_session_sidebar_workspaces`（638 B）、`prepare_self_update`（1,165 B）、`get_self_update_status`（835 B）、`install_plugin`（958 B）、`get_plugin_status`（830 B）、`reload_plugin`（754 B）、`list_plugins`（524 B）。除了极罕见的“专门委派子会话去安装调试某个本地 CCGUI 插件”（此时也可用命令或专项开关），普通协作会话绝不该改写用户的侧边栏分组、项目编排或执行自更新封包。
   - **跨会话历史检索工具（3 个，AGY 实测共 4,614 B）**：`read_chat`（2,017 B）、`search_chats`（1,535 B）、`list_chats`（1,062 B）。除非任务属于显式协作群组互查或用户授权考古历史对话，普通子任务只读当前工作区文件即可。
   - **全局 `granted_roots` 污染进来的外部项目规则（本会话实测 5,029 B）**：100% 无关噪音，甚至可能因外区规则冲突干扰本区判断。

---

## 7. 与既有报告（`2026-12-04-collab-prompt-weight.md`）的独立对照（问题 5）

完成上述全部独立实测与代码推演后，按行分段读取了另一位研究员撰写的 `docs/research/2026-12-04-collab-prompt-weight.md`（共 165 行）。对比结果如下：

### 7.1 双方一致的核心结论与互证证据

1. **宿主显式组合提示词字节数逐字节吻合（10,965 B）**：
   - 既有报告测量历史样本 Codex `01a23cdf...` 与 AGY `623a50e5...` 均为 `1,335 B（旧版协作角色） + 6,775 B（卡片说明） + 2,851 B（路由地图） + 4 B（两个 \n\n） = 10,965 B`；
   - 本报告在全新的当前运行会话 `d5115b3d...` 的 `trajectory_metadata_blob`（`"acp_system_prompt"`）与 `gen_metadata` 中独立测得完全相同的 **10,965 B**，并同样识别出运行中宿主二进制（1,335 B）尚未包含当前工作树 `leader.rs:2534` 未提交/未激活的新增文案（源码为 **1,607 B**，+272 B）。
2. **卡片说明占比过高且场景错配**：双方均确认 `capability-instructions.txt` 原样占 **6,775 B**（占显式宿主文本 **61.8%**），且其自身第 5 行明确排除了完成报告与代码审查等协作会话主场景，同时末尾第 23–25 行的图片、任务标签、聊天链接具有独立通用价值。
3. **AGY 的 `ccgui` MCP 工具全量进入模型输入，而 MCP `ServerConfig.instructions` 未进入系统提示**：
   - 既有报告在 `623a50e5...` 的 `gen_metadata[idx=18]` 测得 26 个 `mcp_ccgui_*` 工具且系统文本不含 `Contact saved chats only`；
   - 本报告在 `d5115b3d...` 独立测得 26 个 `mcp_ccgui_*` 工具（占顶层 44 个工具声明总字节的 58.4%），并进一步定位到 1,870 B 的 `instructions` 落盘在 `~/.gemini/antigravity-cli/mcp/ccgui/instructions.md` 而未编入 `f1.1` `system_instruction`。
4. **Codex Plan 审批恢复分支的不一致**：双方均独立发现 `codex_app.rs:3251-3261` 漏拼了卡片与插件指令，且调用了未按引擎过滤的 `routing_instructions`。
5. **主会话 99 B 状态前缀是最早的宿主缓存失效点**：双方均指出 `leader.rs:2546` `owned_task_instructions()` 在静态卡片块之前插入 99 B，会破坏后续大块静态文本的逐字节前缀匹配。

### 7.2 不一致结论与既有报告遗漏的重要盲区

| 分歧 / 盲区维度 | 既有报告（`2026-12-04-collab-prompt-weight.md`）的结论 | 本报告的独立结论与修正证据 |
|---|---|---|
| **1. 跨工作区规则污染（重大遗漏：+5,029 B）** | **完全未发现。** 既有报告仅检索了宿主自身拼接标记与 `mcp_ccgui_*` 字段，未拆解 `gen_metadata` `f1.1` 的 `<user_rules>` 内部构成。 | **实测本会话 `<user_rules>` 被注入了 5,029 B 的无关游戏项目 `VESPERIX-refactor-plan\AGENTS.md`。** 代码根因：`engine/mod.rs:1427` 将全局 `state.db.granted_roots()` 传入 `prepare_launch`，`agy_acp_driver.rs:789` 将 URI 字典序大于当前 cwd 的 7 个历史目录放进 ACP `additionalDirectories`，导致 AGY 将它们当作当前会话的 Active Workspaces 全量扫描规则与技能。这一项单独就接近整块卡片说明的体积。 |
| **2. 按角色裁剪 MCP 工具的可行性与风险评级（核心判断分歧）** | 在第 156 行将精简 MCP 工具统称为“按需公开”，评定为**“引擎兼容风险高，尤其是按需发现无法在 Claude/AGY 工作”**。 | **混淆了“客户端动态延迟发现（Lazy Search）”与“服务端按角色静态裁剪（Role Scoping）”。** 诚然 AGY 对 ACP 会话级 MCP 强制 `Eager`（无客户端按需开关），但对协作会话而言，`session_create`、`save_workspace_project`、`assign_session_sidebar_workspaces`、`prepare_self_update` 等工具本来就**不该在协作会话中被发现或调用**。直接在 `HostChatServer::build_visible_tools`（`host_chat.rs:3022`）按 `is_managed_child` 静态移除，三引擎 100% 原生兼容（与现有 `self_update_only` / `!workspace_organization` 裁剪完全同构），**兼容风险极低而非“高”**。 |
| **3. AGY 工具体积膨胀 7 KiB 的成因与 `Eager`/`Lazy` 边界** | 第 16、25、79 行仅观察到“样本实际 schema 比原始 MCP schema 多数更长（含每条 42 B 客户端描述前缀）”，总计 `36,222 B`。 | 本会话实测 26 工具共 **36,224 B**（差 2 B 系当前 `task_spawn` 动态模型列表比旧样本长 2 B：918 B vs 916 B）。进一步查明：除 42 B×26=1,092 B 描述前缀外，**膨胀主因是 AGY 为每个 Eager MCP 工具强行注入了约 194 B 的必填 `toolSummary` 参数 Schema（26 次重复占 ~5.9 KiB）**；且通过对比 `~/.gemini/config/mcp_config.json` 证实：AGY 对全局配置文件中的 4 个 MCP server 自动启用 `Lazy`，仅对 ACP `mcpServers` 参数传入的会话级 server 强制 `Eager`——这意味着**每删减 1 个 `ccgui` 工具，在 AGY 侧节省的不仅是原始 JSON，还额外省掉 ~270 B 的 AGY 包装税**。 |
| **4. 群组名册（`roster_instructions`）在常规路径的实际生效状态** | 第 36–41 行表格将“已有群组”列为三引擎主/协作会话常规本机 GUI 块；第 58 行虽提“detached worker 不取”，未指出其对默认架构的实际后果。 | 追踪 `engine/mod.rs:1189-1203` 与 `1500-1505` 可见：生产默认 `worker_host::enabled() == true`，常规本地主会话及受支持子会话均转发至 `--task-worker` 子进程执行（进程内 `DETACHED_WORKER_REQUEST == true`），导致 `if ordinary_local_chat && !detached_worker` **在常规对话中恒走 `None` 分支**。本会话虽处于活跃父子组件中，实测群组名册仍为 **0 B** 正是此因。 |
| **5. 角色说明与 `return_budget::receipt()` 的围栏协议错配** | 仅在第 65、161 行讨论回执预算上限与唤醒通知去重，未检查 `receipt()` 的解析条件与角色提示词是否匹配。 | `leader.rs:2534` 仅写 `"End with a JSON object..."` 未要求 `` ```json `` 围栏，而 `leader/return_budget.rs:157` 仅识别最后一个 `` ```json `` 围栏或整篇纯 JSON。当子会话按指示先写正文再附裸 JSON 时，结构化回执解析必败并退化为 `bounded_excerpt`，迫使主会话二次调用 `read_chat` 额外消耗数千 token。 |

---

## 8. 候选改动评估与高性价比补充建议（问题 6）

### 8.1 指定候选改动 a / b / c 逐项评估

#### 候选 a：协作会话不再注入交互卡片说明（`6,775 B`）
- **精确节省量**：
  - 每次协作会话请求的系统/开发者提示词直接减少 **6,777 B**（`capability-instructions.txt` **6,775 B** CRLF + 前导 `\n\n` **2 B**；按純 LF 计为 6,751 B），按 `UTF-8 B ÷ 4` 约省 **1,694 token/轮**（占当前协作显式宿主提示词 10,965 B 的 **61.8%**）。
- **潜在风险与副作用**：
  1. **误伤末尾 3 条非卡片通用规范（中风险，易规避）**：`capability-instructions.txt` 的第 23–25 行（共约 1,450 B）并非卡片语法，而是 `Images`（生成图片用绝对路径 Markdown 内嵌）、`Task labels`（要求将 `run_command` 的 `toolSummary`、Bash description 等写成与回复语言一致的简洁摘要，如中文状态栏提示）和 `Chat links`（`ccgui://chat/...`）。若整块一刀切删除，协作会话执行命令时状态栏标签会退回英文 schema 示例风格，且画图/截图类子会话在自身标签页展示图片时可能只贴裸路径。
  2. **极少数用户在协作会话标签页直接手动追问并期望交互卡片（极低风险）**：协作会话的核心消费方是主会话（经 `task_wait` 读取纯文本回执，本就不渲染卡片）。
  3. **`requires_local_host` 判定影响（零风险，但需核对）**：`host_instructions.rs:68-78` 中 `managed_child_instructions()` 本就返回 `true`（受管子会话必须留在本地宿主），不带 `CHAT_PRESENTATION` 仍返回 `true`。
- **断言相关字符串的测试清单**：
  - `src-tauri/src/engine/host_instructions.rs:118-132`（`plugin_policy_preserves_role_presentation_and_staging_cleanup`：第 120 行传入 `Some("managed-child role".into())` 断言 `combined.matches(CHAT_PRESENTATION).count() == 1`——注意该函数目前只接收 `(engine, ordinary_chat: bool, role)`，若改为增加 `include_presentation: bool` 或 `!is_managed_child` 参数，需同步调整调用签名或单测参数）。
  - `src-tauri/src/engine/host_instructions.rs:135-157, 160-178`（测试 `with_chat_presentation` 与 `requires_local_host` 的组合逻辑）。
  - `src-tauri/src/engine/agy.rs:848-851, 880-889`（直接调用 `with_chat_presentation("agy", true, Some("managed role".into()))` 断言包含 `<ccgui-presentation-capabilities>`）。
  - `src-tauri/tests/send_path.rs:1454-1457, 1496-1497`（`first_root_live_case` 仅断言**主会话** `main_role_instructions()` 包含 `capability-instructions.txt`，**未**断言协作子会话包含该块，故对子会话关闭不会破坏此集成测试）。
  - `src/features/interactive-answer/protocol.test.ts:89` 与 `src/features/interactive-answer/components.test.tsx`（仅校验 `capability-instructions.txt` 内的示例代码块可解析渲染，不涉及协作会话注入）。

#### 候选 b：回执解析支持末尾无围栏裸 JSON 对象 + 在完成说明中写明使用 ` ```json ` 围栏
- **精确节省量**：
  - **常驻提示词直接变化**：在 `leader.rs:2532, 2534` 中将 `"End with a JSON object"` 改为 `"End with a ```json fenced JSON object"` 仅增加 **约 12–16 B**（几乎为零）；
  - **间接动态节省（高杠杆）**：消除子会话按文字面意思输出“正文 + 裸 JSON”导致的 `sourceFormat: "bounded_excerpt"` 解析降级。一旦避免主会话因拿不到 `artifacts`/`acceptance`/`summary` 而被迫补调一次 `read_chat(session_id=...)`，**单次即可为主会话省下 2,000–16,000 B（约 500–4,000 token）的额外工具往返上下文**，同时恢复 `declared_missing` 对缺失交付物的自动校验。
- **潜在风险与实现边界（务必注意的解析陷阱）**：
  1. **前文含示例 `` ```json `` 围栏时的误匹配风险**：现有 `return_budget.rs:157` 使用 `raw.rsplit_once("```json")`。若子会话在报告正文中部写了一段示例 `` ```json ``（如展示某配置文件片段），而在报告最末尾输出了真正的裸 `{ "summary": ... }`，若先无脑优先匹配全文任意位置的 `` ```json ``，会误把正文里的配置示例当成回执！
     - **安全解析策略建议**：优先检查 `raw.trim_end()` 是否以 `` ``` `` 结尾——若是，提取最后一个闭合代码围栏（兼容 `` ```json `` 与无语言标签的 `` ``` ``）；若 `raw.trim_end()` 以 `}` 结尾，则从末尾向前按括号/字符串平衡扫描最后一个顶层 `{ ... }` 对象并验证 `serde_json::from_str::<Value>()` 为 JSON Object（且至少命中 `summary`/`artifacts`/`evidence`/`acceptance`/`unresolved` 任一预期回执键，防止把正文末尾无关花括号当回执）；最后才回退到旧的 `rsplit_once("```json")`。
  2. **历史持久化预算一致性**：`return_budget_tests.rs:21-51` 验证的是整段 `raw` 本身就是纯 JSON 字符串，新解析器对整段纯 JSON 依然 100% 兼容，不会改变既有测试的字节计费。
- **断言相关字符串的测试清单**：
  - `src-tauri/src/leader/parent_message_tests.rs:140-145`（`parent_message_child_instructions_explain_the_existing_result_channel`：断言 `managed_child_instructions()` 包含 `"normal assistant output"`, `"task_list/task_wait"`, `"Do not call send_message"`, `"intent=\"question\""`, `"task_send goes from the main session to its assigned collaboration session"`, `"artifacts and evidence"`——**未**锁死 `"End with a JSON object"` 原句，加 `` ```json `` 围栏说明不会破坏它）。
  - `src-tauri/src/leader/return_budget_tests.rs:21-51, 247-273`（测试纯 JSON 输入下的 `receipt()`、`artifacts` missing 标记及预算扣减，兼容通过；建议新增“正文 + `` ```json ``”、“正文 + 裸末尾 JSON”、“正文含示例 `` ```json `` + 末尾真裸 JSON”三条单测）。
  - `src-tauri/tests/send_path.rs:1445-1452`（仅锁死主会话 `ORDINARY_TASK_GUIDANCE`，未锁死子会话 `role(true)`）。

#### 候选 c：对协作会话隐藏 `session_create`（协作会话调用它一定会被拒绝）
- **精确节省量**：
  - **MCP 紧凑协议口径**：省 **1,594 B**（本机 `~/.gemini/antigravity-cli/mcp/ccgui/session_create.json` 实测；纯描述+schema 为 1,538 B）。
  - **AGY 实际模型输入口径**：省 **1,878 B**（顶层 `FunctionDeclaration` 实测 **1,863 B** + `<mcp_servers>` 列表 `"session_create\n"` **15 B**），约 **470 token/轮**。
- **潜在风险**：
  - **零业务风险，纯正收益**。核查 `src-tauri/src/session_spawn.rs:8-11, 257-259`：但凡 `branch_parent(conn, &caller.engine, &caller.session_id)?.is_some()`，服务端 100% 硬拒绝并返回 `"SPAWN_CALLER_NOT_ROOT: managed task chats cannot create independent chats; report back to the parent instead"`；甚至连 `session_create` 创建出来的未获人类发言接管的会话及其子孙会话也会被 `restricted_origin` 拒绝（第 260-262 行）。把一个必然报错的工具暴露给协作会话，除了浪费近 1.9 KiB 上下文并诱发误调外毫无正面作用。
  - **实现注意点**：在 `host_chat.rs:876-905` `get_host_capabilities` 中计算 `let managed_child = crate::leader::is_managed_child(&run_id);`（同时检查 `run.tasks` 中携带的子分支注册身份，确保 `--task-worker` 托管的子会话同样准确识别！），返回 `"managedChild": managed_child`（或直接返回 `"sessionCreate": !managed_child && !workspace_role && !self_update_only && settings.session_create_enabled != Some(false)`——顺便把用户在设置里关闭了 `session_create_enabled` 时的主会话也一起省掉！）。
- **断言相关字符串的测试清单**：
  - `src-tauri/src/host_chat/tests.rs:221-248`（`startup_capabilities_are_authenticated_internal_and_need_no_saved_session`：**精确 `assert_eq!` 了 `get_host_capabilities` 返回的完整 JSON 对象字面量**！若向 `get_host_capabilities` 新增字段如 `"managedChild"` 或 `"sessionCreate"`，**必须同步更新第 231、233 行的期望 JSON**，以及 `host_chat/sidechat_tests.rs:17-20` 的精确 `assert_eq!`！这是最容易踩红的测试点）。
  - `src-tauri/src/host_chat/tests.rs:292-309`（`session_create_is_published_and_strictly_validated`：调用 `HostChatServer::new` 测试默认可见、sidechat 隐藏；若给 `HostChatServer::new` 增加参数或通过 `server_with_capabilities` 控制，需同步更新 `HostChatServer::new` 在 `host_chat/tests.rs` 第 58、254、294、296、342、414、1322 行的调用签名）。
  - `src-tauri/src/host_chat/workspace_tools.rs:347, 376`（断言 `roleRestricted: true` 时已隐藏 `session_create`，方向一致）。
  - `src-tauri/src/session_spawn.rs:551`（直接测试后端 `admit_with` 返回 `SPAWN_CALLER_NOT_ROOT`，服务端隐藏 MCP 路由完全不影响该安全兜底单测）。

---

### 8.2 补充的更高性价比方案（按投入产出比排序）

如果只做 a + b + c，协作会话在 AGY 上大约能省 `6,777 + 1,878 = 8,655 B`，仍留下约 **44 KiB** 的宿主挂载开销。基于本次实测证据，补充以下 4 项更划算的改进：

#### 补充方案 S1（头号推荐）：借候选 c 的同一能力位，对协作会话一并静态隐藏宿主管理面 MCP 工具（并为叶子协作会话提供无嵌套 `task_*` 模式）
- **做法**：
  - **第一层（无条件对所有协作会话隐藏，零副作用）**：除 `session_create`（1,863 B）外，对 `managedChild == true` 默认一并隐藏协作会话不该触碰的 **7 个宿主全局编排/自更新封包工具**：`save_workspace_project`（1,594 B）、`assign_session_sidebar_workspaces`（1,323 B）、`get_session_sidebar_workspaces`（638 B）、`prepare_self_update`（1,165 B）、`get_self_update_status`（835 B），以及非插件目录时的插件管理 4 工具 `install_plugin`/`reload_plugin`/`get_plugin_status`/`list_plugins`（合计 3,066 B）；若非显式群组会话，还可隐藏 `list_chats`/`read_chat`/`search_chats`（合计 4,614 B）。
  - **第二层（可选高收益扩展）**：`task_spawn` 参数新增可选布尔值 `leaf: Option<bool>`（或当目标工作区无嵌套子工作区且主会话未开启子派发时），对纯叶子执行子会话隐藏全部 7 个 `task_*` 工具并省略工作区路由地图。
- **精确节省量**：
  - 仅做**第一层**（连同 `session_create` 隐藏 9–12 个管理/历史工具）：AGY 模型输入每轮立省 **10,484 B – 15,098 B（约 2,620 – 3,775 token）**，MCP 协议层省 **8,100 – 11,800 B**；
  - 若叠加**第二层**（叶子协作会话省去 7 个 `task_*` 工具 9,821 B + 路由地图 2,851 B）：单会话再省 **12,672 B（约 3,168 token）**，合计将 `ccgui` 工具体积压缩 **60%–75%**。
- **风险与受影响测试**：
  - 第一层对常规研发/调研协作会话几近零风险（保留了 `send_message`/`get_message_status`/`read_messages`/`acknowledge_message`/`coordinate_self_update`/`get_workspace_organization` 及 `task_*`）。若极少数场景需委派子会话专门调试安装 CCGUI 插件，保留 CLI 方式或仅隐藏写工具即可。
  - 受影响测试与候选 c 完全重合：`host_chat/tests.rs:230-233, 250-298, 1346-1383` 及 `host_chat/sidechat_tests.rs:17-35`。

#### 补充方案 S2（意外大奖）：停止向协作会话透传全局 `state.db.granted_roots()`
- **做法**：在 `src-tauri/src/engine/mod.rs:1424-1427`（及 `codex_app.rs:3179`）组装 `additional_dirs` 时，若当前运行是受管协作会话（`leader::is_managed_child(&run_id)`），**不再把全局历史授权目录表 `state.db.granted_roots()` 全量塞进 `additional_dirs`**，仅保留粘贴图片沙盒按需目录（`agy_acp_driver.rs:695-706` 已有独立处理）。
- **精确节省量**：
  - 在本机实测立省 **5,029 B（约 1,257 token/轮）** 的无关仓库 `VESPERIX-refactor-plan\AGENTS.md` 规则及技能目录污染，同时收紧子会话的目录隔离边界，并消除用户在其他会话新增授权目录时击穿本会话缓存的隐患。
- **风险与受影响测试**：
  - 风险极低：项目约定本就要求跨工作区通过 `task_spawn(workspace_path=...)` 派发或将只读参考工作区在路由地图中声明，协作会话不应静默继承用户在毫不相干历史聊天里点过的目录授权。
  - 受影响测试：核查全仓 `granted_roots` 测试（`tests/ask_live.rs:563`、`history/discovery.rs:1229`、`image_preview/tests.rs`、`workspace_projects/tests.rs`），**没有任何测试断言受管协作子会话必须继承全局 `granted_roots`**。

#### 补充方案 S3（对候选 a 的无损改良）：“拆卡保尾”——分离 `ccgui-ui` 卡片语法与三项基础展示提示
- **做法**：代替候选 a 粗暴移除整份 `capability-instructions.txt`（6,775 B），在 `host_instructions.rs` 中把第 1–22 行的交互卡片语法与示例（**5,323 B**）和第 23–25 行的 `Images` + `Task labels`（可精简掉协作会话不常用的 `Chat links`，压缩至 **约 450 B**）拆开：主会话注入完整块，协作会话仅注入精简后的 `Images` + `Task labels` 提示。
- **精确节省量**：每轮净省 **约 6,325 B（约 1,581 token，达候选 a 收益的 93.3%）**，同时 **100% 保住协作会话中文 `toolSummary` 状态栏体验与产图内嵌行为**。
- **受影响测试**：同候选 a（`host_instructions.rs:118-178`、`agy.rs:848-889`）。

#### 补充方案 S4（稳住主会话前缀缓存）：后置或移除主会话 `owned_task_instructions` 的 99 B 头部前缀
- **做法**：`leader.rs:2546-2548` 目前将 `"This main session has active collaboration responsibilities and retains its CC GUI task controls.\n\n"` 拼在 `role(false)` **最前面**，纯粹是为了让 `host_instructions::requires_local_host()`（`host_instructions.rs:68-78`）与 `codex_desktop.rs:791` 识别出该会话保有未回收分支而禁止外部接管。只需将该标记句移至 `with_chat_presentation` **之后**（或由宿主直接查询 `leader::run_owns_tasks` / 数据库 `leader_branches` 判断是否允许外部接管，完全不在系统提示文本里加这 99 B），即可让主会话在派出首个子任务前后的前 **7,539 B**（`role(false)` + 卡片说明）逐字节恒定不变。
- **精确节省量**：字节减少 **0–99 B**，但**消除了主会话首轮派发子任务后必破 7.5 KiB+ 系统提示前缀缓存的头号抖动源**。
- **受影响测试**：`src-tauri/src/engine/host_instructions.rs:141-156`（断言 `requires_local_host(Some(&owned_task_instructions())) == true`）与 `src-tauri/src/engine/codex_desktop.rs:791`（断言保有任务的主会话不可由外部 Codex Desktop 接管）。若改为尾部追加，这两处测试无需改语义即可通过。

---

### 8.3 组合瘦身收益汇总（以本机 AGY 协作会话实测基准）

| 方案组合 | 实施复杂度 | 单轮立省字节（AGY 实测口径） | 折合估算 Token（÷4） | 备注 |
|---|---|---:|---:|---|
| 仅做候选 **a + b + c** | 低 | **8,655 B**（另间接收敛 `read_chat` 重试） | ~2,164 token | 若 a 直接全砍，会损失子任务中文状态栏标签提示 |
| **S3（拆卡保尾）+ b + S1 第一层（精简管理面工具）+ S2（隔离 `granted_roots`）** | 低–中 | **21,838 B – 26,452 B** | **~5,460 – 6,613 token** | **最稳健甜点组合**：不改任何协作工作流，零损状态栏体验，砍掉约一半宿主相关总开销 |
| 上述组合 + **S1 第二层（叶子子任务免挂 `task_*` 与路由地图）** | 中 | **34,510 B – 39,124 B** | **~8,628 – 9,781 token** | 对 90%+ 纯执行型叶子子任务，宿主相关常驻开销从 **52.8 KiB 骤降至 ~13.6 KiB（降幅达 74%）** |
