# UI/UX 规格冻结归档（2026-12）

> **只读快照 · 禁止修改**：本目录完整保存 2026-12 三层解绑拆分前的 8 份历史规格原文，仅作排障追源与历史行为检索使用。日常开发与评审请阅读现行活跃总纲 [docs/ui-ux-spec.zh-CN.md](../../ui-ux-spec.zh-CN.md) 与 [docs/specs/](../../specs/) 中的薄契约文档。

## 快照基线

- **冻结日期**：`2026-12-07`
- **Git 基线**：`HEAD` = `4e7976078` + `2026-12-07` 工作区未提交规格（完整收录拆分前 `docs/specs/*.md` 的全部最新未提交规格条目，以及从 `docs/ui-ux-spec.zh-CN.md` 抽出的壳层/主题/面板段落）
- **整理边界**：除统一冻结头、修正相对路径/失效本地产物链接与清理行尾空白外，全部实质规格正文 **100% 零删减** 保留。

## 8 份归档文件清单

| 归档文件（只读原文） | 原始来源 | 对应现行活跃契约 | 行数 | 字节数 | 历史覆盖摘要 |
|---|---|---|---:|---:|---|
| [app-shell-and-themes.md](./app-shell-and-themes.md) | `docs/ui-ux-spec.zh-CN.md`（§1.1 第 34–40 行、§2 第 67 行与第 73–76 行） | [docs/specs/app-shell-and-themes.md](../../specs/app-shell-and-themes.md) | 23 | 12,794 | 多预设主题、`black-red` 两层架构与 chrome/焦点细节、`ConversationBackdrop`、⌘K/⌘L/⌘P 键盘模型、主窗口导航、Windows 标题栏、`focus-composer`、中心面互斥 |
| [assistant-and-desktop.md](./assistant-and-desktop.md) | 原 `docs/specs/assistant-and-desktop.md` | [docs/specs/assistant-and-desktop.md](../../specs/assistant-and-desktop.md) | 51 | 35,382 | 内置助手提醒与独立/对抗旁白、桌面宠物、功能引导、设置页行级搜索与缩放字体、⌘L 检索统计、远程 Web 协作与代理 |
| [chat-and-streaming.md](./chat-and-streaming.md) | 原 `docs/specs/chat-and-streaming.md` | [docs/specs/chat-and-streaming.md](../../specs/chat-and-streaming.md) | 110 | 104,280 | 流式刷新与缓存回收、内链跳转、旁聊（`/btw` / `/sidechat`）、每轮小结与 TPS、Intelligence UI、图片预览与批注、缓存热力与 `/handoff`、排队/引导/中断与电脑操控 |
| [collaboration-and-tasks.md](./collaboration-and-tasks.md) | 原 `docs/specs/collaboration-and-tasks.md` | [docs/specs/collaboration-and-tasks.md](../../specs/collaboration-and-tasks.md) | 93 | 61,641 | 主协任务树、受管交接与独立宿主确认窗、异常恢复、角色拒绝与派发卡、累计回流预算、侧栏群组收敛、跨会话通信与收件箱、自动续接与 `session_create` |
| [engines-and-quotas.md](./engines-and-quotas.md) | 原 `docs/specs/engines-and-quotas.md` | [docs/specs/engines-and-quotas.md](../../specs/engines-and-quotas.md) | 79 | 57,787 | Claude / Codex / AGY / Cursor / Grok 模型目录与推理档位、AGY ACP / Vertex & BYOK、5h/7d 订阅额度与本机账号卡片、Codex 自动审查 / 长会话恢复 / Desktop 交接、ccusage 本地聚合 |
| [plugins-and-workbench.md](./plugins-and-workbench.md) | 原 `docs/specs/plugins-and-workbench.md` | [docs/specs/plugins-and-windows.md](../../specs/plugins-and-windows.md) | 156 | 103,397 | 插件生态与市场/详情页契约、独立窗口与操作恢复、`host:chat` / `host:tasks` / 持久图片附件、内置事件日历、接力插件，以及历史混编的外仓 `vesperix-workbench` 游戏工作台与项目记忆规格 |
| [updates-and-lifecycle.md](./updates-and-lifecycle.md) | 原 `docs/specs/updates-and-lifecycle.md` | [docs/specs/updates-and-lifecycle.md](../../specs/updates-and-lifecycle.md) | 39 | 23,297 | 运行中自更新与产物复用、暂存等待与阻塞诊断、聊天内自更新与状态栏入口、版本说明与首启宣布、Windows 单实例与快捷方式修复、代理与防火墙启动保护、任务后关机 |
| [workspace-git-and-tools.md](./workspace-git-and-tools.md) | 原 `docs/specs/workspace-git-and-tools.md` | [docs/specs/workspace-git-and-tools.md](../../specs/workspace-git-and-tools.md) | 39 | 27,817 | 侧栏归属与多目录项目组织、Git 分支胶囊与 Worktree 子工作区/进度行/分级删除、Markdown 预览、终端、CLI 插件/钩子、Skills、MCP 检测与 `/mcp`、自开发目录标识 |

## 冻结不可修改规则

1. **禁止编辑归档正文**：任何新需求、行为变更、缺陷修复或规格勘误都必须更新现行活跃契约（`docs/specs/*.md` 或 `docs/ui-ux-spec.zh-CN.md`）与对应代码/测试，**严禁回写或修补本目录下的 8 份归档文件**。
2. **完整性校验**：8 份归档文件（不含本 `README.md`）的精确 LF 字节数与小写 64 位 SHA-256 哈希已登记在 [SHA256SUMS.json](./SHA256SUMS.json)。CI 或本地可通过校验脚本确认归档未被意外改写。
3. **默认不预加载**：日常任务不要整篇加载本目录文档；仅在遇到历史行为疑问、边界回溯或排障追源时，按关键词定向检索命中段落。

## 冲突裁决顺序

当文档之间或文档与实现出现分歧时，严格按以下优先级裁决：

1. **源码与自动化测试**（最高权威：`src/**`、`src-tauri/**`、`tests/**` 及实际通过的回归门禁）
2. **现行活跃契约**（`docs/specs/*.md` 与 `docs/ui-ux-spec.zh-CN.md`）
3. **本冻结归档**（`docs/archive/ui-ux-spec-2026-12/*.md`，仅作历史上下文参考，不具现行约束力）

## 推荐检索示例

```bash
# 1. 按关键词快速定位历史行为条款（输出文件名与行号）
rg -n "parent-wakeup|focus-composer|black-red" docs/archive/ui-ux-spec-2026-12/

# 2. 按引擎或机制限定单文件检索
rg -n "excludeTurns|codexDesktopHandoffEnabled|auto_review" docs/archive/ui-ux-spec-2026-12/engines-and-quotas.md

# 3. 追查历史 SDK / 外仓工作台版本演进
rg -n "SDK \`0\.3\.\d+\`|插件 \`?0\.(13|16)\.\d+" docs/archive/ui-ux-spec-2026-12/plugins-and-workbench.md

# 4. 查找某个历史回归测试名对应的规格上下文
rg -n "SidechatPanel\.test\.tsx|session-cleanup-groups" docs/archive/ui-ux-spec-2026-12/

# 5. 无 ripgrep 环境使用 grep 替代
grep -rnE "SHA256|firewall|task_shutdown" docs/archive/ui-ux-spec-2026-12/
```
