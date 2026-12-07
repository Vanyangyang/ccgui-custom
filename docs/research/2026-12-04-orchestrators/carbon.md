# 跨工作区多 Agent 协作调研报告：演讲、工程文章与协议规范（Carbon 卷）

> **调研日期**：2026-12-04  
> **调研范围**：会议演讲与工具演示工作流（AI Engineer、T3 Code、Orca 等）、各家公开工程实践与反方立场（Cognition、Anthropic、Manus、Factory、HumanLayer、UC Berkeley、Google DeepMind/MIT）、跨 Agent 与工具协议规范（A2A v1.0、MCP 2025–2026 规范与扩展、ACP v1/v2、OpenAI Agents SDK、Agent Skills）。  
> **对照基线**：  
> - 本地规划草案：`docs/plans/2026-12-04-workspace-capability-domains.zh-CN.md`  
> - 本地现有协作技能：`src-tauri/resources/skills/ccgui-collab/SKILL.md`  
> - 样本项目手工路由协议：`G:/u2dProject/u6project/VESPERIX-refactor-plan/.agents/workspace-routing.md`  
> **分工边界**：本卷聚焦视频演讲、公开文章、实证研究与协议规范；开源编排器（T3 Code、Orca 等）的源码级实现由另一路研究员（Codex）覆盖，本卷仅记录其在公开演示与评测中展现的工作流与交互范式。

---

## 1. 来源清单

本调研严格区分**直接拉取并阅读了正文/规范原文**的一手材料与**仅通过 YouTube oEmbed 元数据及公开检索摘要核实**的视频材料，绝不将摘要转述混同于观看原片。

### 1.1 公开工程博客、实证论文与框架文档（已读正文或论文摘要）

| 编号 | 标题 | URL | 日期 | 作者 / 机构 | 获取方式 |
|---|---|---|---|---|---|
| **S01** | *Don't Build Multi-Agents* | https://cognition.com/blog/dont-build-multi-agents | 2025-06-12 | Walden Yan（Cognition CPO） | **已读全文** |
| **S02** | *Multi-Agents: What's Actually Working* | https://cognition.com/blog/multi-agents-working | 2026-04-22 | Walden Yan（Cognition） | **已读全文** |
| **S03** | *Building effective AI agents* | https://www.anthropic.com/research/building-effective-agents | 2024-12-19 | Erik Schluntz, Barry Zhang（Anthropic） | **已读全文** |
| **S04** | *How we built our multi-agent research system* | https://www.anthropic.com/research/multi-agent-research-system | 2025-06-13 | Jeremy Hadfield, Barry Zhang, Kenneth Lien, Florian Scholz, Jeremy Fox, Daniel Ford（Anthropic） | **已读全文** |
| **S05** | *Effective context engineering for AI agents* | https://www.anthropic.com/research/effective-context-engineering-for-ai-agents | 2025-09-29 | Prithvi Rajasekaran, Ethan Dixon, Carly Ryan, Jeremy Hadfield 等（Anthropic Applied AI） | **已读全文** |
| **S06** | *Equipping agents for the real world with Agent Skills*（含 2025-12-18 开放标准更新） | https://www.anthropic.com/research/equipping-agents-for-the-real-world-with-agent-skills | 2025-10-16 | Barry Zhang, Keith Lazuka, Mahesh Murag（Anthropic） | **已读全文** |
| **S07** | *Building a C compiler with a team of parallel Claudes* | https://www.anthropic.com/research/building-c-compiler | 2026-02-05 | Nicholas Carlini（Anthropic Safeguards） | **已读全文** |
| **S08** | *Context Engineering for AI Agents: Lessons from Building Manus* | https://manus.im/blog/Context-Engineering-for-AI-Agents-Lessons-from-Building-Manus | 2025-07-18 | Yichao "Peak" Ji（Manus AI） | **已读全文** |
| **S09** | *The multi-agent architecture behind reliable missions*（Luke Alvoeiro 演讲官方带时间戳详稿） | https://factory.com/articles/multi-agent-architecture-missions | 2026-09-29 | Factory Engineering / Luke Alvoeiro | **已读全文** |
| **S10** | *Cross-repository coding agent coordination* | https://factory.com/articles/cross-repository-coding-agents | 2026-09-24 | Factory Engineering | **已读全文** |
| **S11** | *Coding agent task specifications that work* | https://factory.com/articles/coding-agent-task-specifications | 2026-09-24 | Factory Engineering | **已读全文** |
| **S12** | *12-Factor Agents: Principles for building reliable LLM applications*（开源手册） | https://github.com/humanlayer/12-factor-agents | 2025-04 起持续维护 | Dex Horthy（HumanLayer） | **已读 README 全文** |
| **S13** | *Why Do Multi-Agent LLM Systems Fail?*（MAST 分类学，arXiv:2503.13657v3） | https://arxiv.org/abs/2503.13657 | 2025-03-17（v1）/ 2025-10-26（v3） | Mert Cemri, Melissa Z. Pan, Matei Zaharia, Joseph E. Gonzalez, Ion Stoica 等（UC Berkeley） | **已读 arXiv 摘要与二手综述** |
| **S14** | *Towards a Science of Scaling Agent Systems*（arXiv:2512.08296v3） | https://arxiv.org/abs/2512.08296 | 2025-12-09（v1）/ 2026-04-08（v3） | Yubin Kim, Samuel Schmidgall, Paul Pu Liang, Yilun Du, Xin Liu 等（Google Research / DeepMind / MIT） | **已读 arXiv 摘要** |

### 1.2 协议规范与主流 SDK / CLI 官方文档（已读规范正文）

| 编号 | 标题 | URL | 日期 / 版本 | 作者 / 维护组织 | 获取方式 |
|---|---|---|---|---|---|
| **S15** | *Agent2Agent (A2A) Protocol Specification*（v1.0.0） | https://a2a-protocol.org/latest/specification/ | 2025-04 首发 / 2026 v1.0.0 | Google 发起，Linux Foundation / Agentic AI Foundation 托管 | **已读规范正文**（§1–§4、§7.6、§8） |
| **S16** | *Tool Annotations as Risk Vocabulary: What Hints Can and Can't Do* | https://blog.modelcontextprotocol.io/posts/2026-03-16-tool-annotations/ | 2026-03-16 | Ola Hungerford（MCP Maintainer）, Sam Morrow（GitHub）, Luca Chang（AWS） | **已读全文** |
| **S17** | *MCP Tasks Extension Specification (`io.modelcontextprotocol/tasks`)* | https://tasks.extensions.modelcontextprotocol.io/specification/2026-07-28/tasks | 2026-07-28（Draft，源自 2025-11-25 实验版） | Model Context Protocol（LF Projects） | **已读规范正文** |
| **S18** | *MCP Client Features: Roots（含 SEP-2577 弃用声明）* | https://modelcontextprotocol.io/specification/2026-07-28/client/roots | 2026-07-28（页面更新 2026-11-09） | Model Context Protocol | **已读规范正文** |
| **S19** | *MCP Client Features: Elicitation & Authorization* | https://modelcontextprotocol.io/specification/2026-07-28/client/elicitation | 2026-07-28 | Model Context Protocol | **已读规范正文** |
| **S20** | *Agent Client Protocol (ACP) — Introduction & Protocol v1/v2* | https://agentclientprotocol.com/get-started/introduction | 2026-08-20（v1 Latest / v2 Preview） | Zed Industries & JetBrains 联合维护 | **已读规范导览正文** |
| **S21** | *Claude Code Docs: Create custom subagents* & *Orchestrate teams of Claude Code sessions* | https://code.claude.com/docs/en/sub-agents & https://code.claude.com/docs/en/agent-teams | 2026 现行文档（涵盖至 v2.1.317） | Anthropic | **已读官方文档全文** |
| **S22** | *OpenAI Agents SDK — Handoffs* | https://openai.github.io/openai-agents-python/handoffs/ | 2025–2026 现行文档 | OpenAI | **已读官方文档全文** |

### 1.3 YouTube 会议演讲与工具演示/评测视频（仅见标题、频道信息与检索摘要）

> **透明度说明**：以下视频均已通过 YouTube oEmbed 接口核实真实 URL、精确标题与发布频道，但因未在本地解码视频画面或拉取完整逐字字幕流，均归入**“仅见标题、简介与检索摘要”**（其中 S23 有 S12 同名开源手册全文佐证，S24 有 S09 Factory 官方带时间戳演讲纪要佐证）。

| 编号 | 视频标题 | URL | 日期 | 演讲者 / 频道 | 获取方式 |
|---|---|---|---|---|---|
| **S23** | *12-Factor Agents: Patterns of reliable LLM applications* | https://www.youtube.com/watch?v=8kMaTybvDUw | 2025-07（AI Engineer World's Fair 2025） | Dex Horthy（HumanLayer）/ AI Engineer 频道 | **仅见标题与检索摘要**（配套文字库 S12 已读全文） |
| **S24** | *The Multi-Agent Architecture That Actually Ships* | https://www.youtube.com/watch?v=ow1we5PzK-o | 2026-05（AI Engineer 系列会议） | Luke Alvoeiro（Factory）/ AI Engineer 频道 | **仅见标题与检索摘要**（官方带时间戳详稿 S09 已读全文） |
| **S25** | *Everything we knew about software has changed* | https://www.youtube.com/watch?v=xUnRQ9vLXxo | 2026-07-08（AI Engineer World's Fair 2026） | Theo Browne（@t3dotgg, Ping Labs）/ AI Engineer 频道 | **仅见标题与检索摘要** |
| **S26** | *Beyond the IDE: Toward Multi-Agent Orchestration* | https://www.youtube.com/watch?v=D0cG4GLuzgM | 2025-09-24 演讲 / 2025-10 上传 | Steve Yegge / IT Revolution 频道 | **仅见标题与检索摘要** |
| **S27** | *I Tested Orca vs T3 Code (Not Even Close)* | https://www.youtube.com/watch?v=TAxO65V6HWE | 2026-10-30 | George Kintu（`kintu` 频道） | **仅见标题与检索摘要** |
| **S28** | *T3 Code Orchestrator V2: Multi-Agent Workflows* / *T3 Code Tutorial: Run Every AI Agent Like Email* / *Orca Dev: The Workspace for All Your Coding Agents* | https://www.youtube.com/watch?v=gM5z0VV6cpo / https://www.youtube.com/watch?v=__q37SNCVmk / https://www.youtube.com/watch?v=_kOkx7y333Q | 2026-10-10 / 2026-10 / 2026-11-17 | Alejandro MP（`Alexito's World`）/ `Code Crave` / `lustoykov`（评测 Stably AI 于 2026-03-17 开源的 Orca 与 Ping Labs 的 T3 Code） | **仅见标题与检索摘要** |

---

## 2. 各来源的核心主张（按十大研究维度归类）

### 2.1 任务模型与拆解（Task Model & Decomposition）

- **Workflows（代码预定义路径）与 Agents（模型动态自导循环）必须严格区分，优先用最简方案**：Anthropic 指出最成功的生产实现往往不依赖重型框架，而是从单次增强调用起步，仅在无法预知子步骤（如跨多文件编码、开放式检索）时才启用 `Orchestrator-Workers` 模式（[S03] https://www.anthropic.com/research/building-effective-agents, 2024-12-19, Erik Schluntz & Barry Zhang，已读全文）。Dex Horthy 进一步提出“好 Agent 大部分只是普通确定性软件，在关键节点穿插小型专注的 LLM 循环（Factor 8: Own your control flow; Factor 10: Small, Focused Agents）”，盲目套用“给一袋工具循环到死”往往卡在 70%–80% 质量线（[S12] https://github.com/humanlayer/12-factor-agents, 2025-04, Dex Horthy，已读全文；[S23] 仅见摘要）。
- **必须教会编排者“如何委派”并按复杂度缩放算力，但谨防过度微操**：
  - Anthropic 在早期多 Agent 研究系统中发现，简短指令（如“调查半导体短缺”）会导致多个子 Agent 重复执行完全相同的搜索或理解错位；派发必须包含**明确目标、输出格式、工具/信源指引和清晰任务边界**，并显式写入算力缩放启发式（简单查证 1 个 Agent 调 3–10 次工具；复杂研究才拆 10+ 子 Agent）（[S04] https://www.anthropic.com/research/multi-agent-research-system, 2025-06-13, Jeremy Hadfield 等，已读全文）。
  - **【争议】主会话派活应该多细致？**
    - **正方（详尽规格派）**：Factory 强调派发单必须让“没参加规划讨论的工程师也能独立实现与验证”，写清期望行为、边界约束、负向用例与验收证据（[S11] https://factory.com/articles/coding-agent-task-specifications, 2026-09-24, Factory，已读全文）。
    - **反方（防过度规定派）**：Cognition 在生产部署 Manager Devin 时发现，按小任务训练出的 Manager 默认**过度规定实现细节（overly prescriptive）**，当 Manager 自身缺乏目标代码库深层上下文时，瞎指挥反而导致子 Devin 失败；同时持久项目规则应留在目标区的 `AGENTS.md`，避免每次派单重复塞入（[S02] https://cognition.com/blog/multi-agents-working, 2026-04-22, Walden Yan，已读全文；[S11] 已读全文）。*（注：这与 VESPERIX 将派发拆为“硬约束 vs 参考建议”高度契合。）*
- **单巨型瓶颈任务无法靠堆 Agent 拆解，需引入外部 Oracle 做差分切分**：Carlini 在 16 个并行 Claude 编写 10 万行 Rust C 编译器实验中发现，跑独立测试集时每个 Agent 认领一个失败用例极易并行；但编译 Linux 内核是一个巨型耦合目标，16 个 Agent 会撞上同一个 bug 并互相覆盖。最终通过引入已知正确的 GCC 作为在线 Oracle 随机编译大部分文件、二分隔离故障文件子集，才恢复了可并行性（[S07] https://www.anthropic.com/research/building-c-compiler, 2026-02-05, Nicholas Carlini，已读全文）。
- **跨仓库变更的拆解顺序必须是“契约先行、四步走”**：Factory 指出跨仓库（对应 CCGUI 跨工作区）任务若直接并行改代码，极易出现“各自单测全绿、联调崩溃”；正确里程碑顺序为：**① 契约与兼容策略 → ② 生产方（Producer）变更 → ③ 消费方（Consumer）变更 → ④ 移除旧兼容路径**，由唯一协调者持有依赖图（[S10] https://factory.com/articles/cross-repository-coding-agents, 2026-09-24, Factory，已读全文）。

### 2.2 工作区隔离（Workspace Isolation）

- **编码类并行多 Agent 普遍将 Git Worktree 作为默认物理隔离原语**：
  - Claude Code 原生提供 `isolation: worktree`，不仅为子会话分配独立工作树与分支，还在框架层对 `Edit`/`Write`/`NotebookEdit` 及 `Bash` 命令文本执行越界拦截（阻止修改主检出目录、拦截向主检出重定向的 `git` 命令、拒绝运行时动态拼接无法静态核验路径的 git 命令；但文档坦承 PowerShell 仅检查工作目录）（[S21] https://code.claude.com/docs/en/sub-agents, 2026, Anthropic，已读全文）。
  - T3 Code 与 Orca 的社区演示评测一致将“每个线程/Worker 独占 Git Worktree 以消灭终端标签页混乱与文件踩踏”列为核心卖点；Orca 进一步将 Worktree 与任务依赖面板深度绑定（[S27] https://www.youtube.com/watch?v=TAxO65V6HWE, 2026-10-30, George Kintu，仅见摘要；[S28] https://www.youtube.com/watch?v=_kOkx7y333Q, 2026-11-17, lustoykov，仅见摘要）。
  - Carlini 的无监督高并发实验则采用更重的“裸 Git 仓库 `/upstream` + 每 Agent 独立 Docker 容器 `/workspace` + `current_tasks/*.txt` Git 锁文件抢占”方案（[S07] 2026-02-05，已读全文）。
- **物理隔离能防文件覆盖，但防不住语义冲突**：Cognition 与 Factory 均强调，即便每个 Agent 在独立分支或 Worktree 中零冲突完成编码，合并时仍会因隐式架构假设、代码风格和边界处理分歧而破损（[S01] https://cognition.com/blog/dont-build-multi-agents, 2025-06-12, Walden Yan，已读全文；[S10] 2026-09-24, Factory，已读全文）。
- **MCP 协议正式弃用软约束式的 `Roots` 原语（SEP-2577）**：MCP `2026-07-28` 规范宣布弃用客户端声明工作区目录边界的 `Roots` 特性，明确指出其致命缺陷在于**“仅是信息性引导（informational guidance）而非访问控制机制，协议并不强制服务端留在 roots 内”**，要求迁移至**通过工具参数显式传路径、Resource URI 或服务端硬配置**（[S18] https://modelcontextprotocol.io/specification/2026-07-28/client/roots, 2026-07-28 / 2026-11-09, MCP，已读规范正文）。

### 2.3 上下文传递、压缩与交接（Context Passing, Compaction & Handoff）

- **【争议】子 Agent 应共享完整轨迹，还是保持干净隔离的上下文？**
  - **共享派（防隐式决策偏离）**：Cognition 在 2025 年提出“Principle 1: Share context, and share full agent traces, not just individual messages”，认为只传单条指令会让子 Agent 丢失前置工具探索中的微妙语境；在 2026 年“Smart Friend”实验中也发现，将主模型的完整上下文分叉（fork）传给顾问模型是实用的 80/20 解（[S01] 2025-06-12；[S02] 2026-04-22, Walden Yan，均已读全文）。
  - **隔离与压缩派（防 Context Rot 与注意力稀释）**：Anthropic 指出 Transformer 的 $n^2$ 注意力对在长序列下必然出现 **Context Rot（上下文腐化）**，注意力预算是稀缺有限资源；子 Agent 的核心价值正是“在独立干净窗口中消耗数万 token 探索，仅向主 Agent 返回 1,000–2,000 token 的高信噪比摘要”（[S04] 2025-06-13；[S05] https://www.anthropic.com/research/effective-context-engineering-for-ai-agents, 2025-09-29, Rajasekaran 等，均已读全文）。尤为关键的是，**Cognition 自己在 2026 年修正了绝对共享论**：实测编码 Agent 与评审 Agent **事先零共享上下文（clean context）**时抓虫能力最强，因为彻底避开了编码过程积累数小时的 Context Rot 与指令锚定偏见（[S02] 2026-04-22，已读全文）。
- **文件系统即终极上下文，压缩必须是“可恢复的（Restorable）”且避免“传话游戏（Game of Telephone）”**：
  - Manus 提出任何不可逆摘要都有丢失十步后关键细节的风险，因此采用**可恢复压缩**：从上下文丢弃网页或长文档正文，但保留 URL 或沙箱文件路径，按需重读（[S08] https://manus.im/blog/Context-Engineering-for-AI-Agents-Lessons-from-Building-Manus, 2025-07-18, Yichao Ji，已读全文）。
  - Anthropic 明确建议**子 Agent 产物直接落盘文件系统，仅向协调者回传轻量引用**，避免大段代码或报告经主 Agent 二次转述产生失真与 token 浪费（[S04] Appendix, 2025-06-13，已读全文）。
- **利用复诵（Recitation）操控注意力，并保留错误现场（Keep the Wrong Stuff In）**：Manus 平均每任务调 50 次工具，通过持续更新 `todo.md` 将全局目标复诵至上下文尾部以对抗 Lost-in-the-middle；同时严禁在上下文里擦除失败动作与报错堆栈，因为失败记录是阻止模型重蹈覆辙的最强先验（[S08] 2025-07-18，已读全文）。Factory 同样要求结构化交接（Handoff）必须原样保留失败命令、退出码与未测缺口（[S09] https://factory.com/articles/multi-agent-architecture-missions, 2026-09-29, Factory，已读全文）。
- **协议层的上下文与控制权交接设计**：OpenAI Agents SDK 将 Handoff 建模为 `transfer_to_<agent>` 工具调用，支持 `input_type`（强类型交接元数据，如升级原因）与 `input_filter`（裁剪移交前历史记录）（[S22] https://openai.github.io/openai-agents-python/handoffs/, 2026, OpenAI，已读全文）。A2A 协议则坚守 **Opaque Execution（黑盒执行）** 原则：协作双方通过 `contextId`、`taskId`、`referenceTaskIds` 及强结构化的 `Part`/`Artifact` 交换信息，绝不暴露内部思维链、记忆或私有工具实现（[S15] https://a2a-protocol.org/latest/specification/, v1.0.0，已读规范正文）。

### 2.4 能力发现（Capability Discovery）

- **三级渐进式披露（Progressive Disclosure）已成为行业事实标准**：Anthropic 在 `Agent Skills` 标准中定义了经典三级加载：① 启动时仅将所有技能 `SKILL.md` 的 YAML frontmatter（`name` + `description`）预载入系统提示词；② 模型判断相关时按需读取完整 `SKILL.md` 正文；③ 遇到细分场景再按需读取目录内引用的 `forms.md` / 脚本，从而让可挂载的领域知识规模理论上无上限（[S06] https://www.anthropic.com/research/equipping-agents-for-the-real-world-with-agent-skills, 2025-10-16, Barry Zhang 等，已读全文）。Claude Code 对自定义子代理描述总长设置了 **15,000 tokens 启动告警线**，强制要求精简 `description`（[S21] `sub-agents.md`，已读全文）。
- **公开名片 + 认证后扩展名片的两阶段发现（A2A `AgentCard`）**：A2A v1.0 定义了自描述 JSON 清单 `AgentCard`（含 `name`、`description`、`version`、`capabilities`、`defaultInputModes`/`defaultOutputModes`、`skills` 数组、`securitySchemes`/`securityRequirements` 及可选 JWS 签名 `signatures`），并支持 `GetExtendedAgentCard`：未认证或低权限方只看基础公开卡片，认证通过后才按权限级别返回包含敏感专属技能的扩展卡片（[S15] §3.1.11 & §4.4，已读规范正文）。
- **严禁在迭代中途动态增删工具定义（Mask, Don't Remove）**：Manus 实测发现，用 RAG 在每步动态增删工具列表会导致两大灾难：① 工具定义位于系统提示词前部，每次变动直接令后续全部动作历史的 **KV-Cache 100% 失效**；② 历史轨迹中引用了当前已移除的工具名会诱发模型幻觉与 Schema 违例。正确做法是保持工具声明前缀固定，通过状态机与解码前缀约束可用动作集（[S08] 2025-07-18，已读全文）。

### 2.5 权限与审批（Permissions & Approvals）

- **工具注解只是风险提示词表（Hints），绝不能当安全契约（Contracts）**：MCP `2025-03-26` 引入 `readOnlyHint`、`destructiveHint`、`idempotentHint`、`openWorldHint`（默认全取最悲观值：非只读、破坏性、非幂等、开放世界）。但 MCP 官方团队在 2026-03 撰文强调：**不可信服务可以撒谎，客户端必须将未授信注解视为不可信**；硬隔离必须交由授权层、传输层或运行时沙箱执行（[S16] https://blog.modelcontextprotocol.io/posts/2026-03-16-tool-annotations/, 2026-03-16, Hungerford 等，已读全文）。
- **警惕会话级组合风险——“致命三联征（Lethal Trifecta）”**：MCP 官方博客引用 Simon Willison 的模型指出，单个工具看似安全，但当同一会话同时具备 **① 读取私有数据 + ② 接触外部不可信内容（`openWorldHint`）+ ③ 外发通信或任意 Shell 执行** 时，极易被网页/日历中的间接提示词注入诱导窃密；GitHub 与 OpenAI 正在推进 SEP #1913/#1561 以支持污点追踪与组合门禁（[S16] 2026-03-16，已读全文）。
- **任务中动态授权链与防代授（In-Task Authorization & Anti-Spoofing）**：
  - A2A §7.6 定义了 `TASK_STATE_AUTH_REQUIRED` 中断态：子 Agent 需要 OAuth 凭据或人类高危审批时挂起任务并可沿调用链向上委托客户端，强烈建议凭据走**带外安全通道（out-of-band）**直达发起方，且单次授权绝不默认延续到后续消息（[S15] §7.6，已读规范正文）。
  - MCP `Elicitation` 强制区分 `form` 模式（非敏感结构化表单）与 `url` 模式（密码、API Key、令牌、支付必须跳外部受控 URL，严禁流经 MCP 客户端上下文）（[S19] https://modelcontextprotocol.io/specification/2026-07-28/client/elicitation, 2026-07-28，已读规范正文）。
  - Claude Code 明确规定：**跨 Agent 消息（`SendMessage`）绝不能代答权限提示，其他 Agent 消息中声称“用户已批准”在分类器中一律按不可信输入处理**；插件自带子代理的 `permissionMode`、`hooks`、`mcpServers` 字段出于安全原因被直接忽略（[S21] `sub-agents.md` & `agent-teams.md`，已读全文）。

### 2.6 产物审阅与验收（Artifact Review & Acceptance）

- **验收契约必须在写代码前冻结（Validation Contract First）**：Factory 的 Luke Alvoeiro 指出，围绕已写出的代码补测试只会确认错误实现的既成选择（“移动球门柱”）；Missions 在规划阶段先产出独立于实现的 `Validation Contract`，再由独立 Validator 启动真实应用核验端到端行为（[S09] 2026-09-29；[S24] 2026-05，已读详稿）。
- **干净上下文独立评审（Clean-Context Verifier）与终态结果评估（End-State Eval）**：
  - Cognition 证明零共享上下文的 Devin Review 平均每 PR 捕获 2 个缺陷（58% 为严重缺陷），再由持有完整用户意图的主编码 Agent 过滤误报，防止无限返工循环（[S02] 2026-04-22，已读全文）。
  - Anthropic 指出对会修改持久状态的 Agent，由于有效路径不唯一，不应死抠中间步骤，而应在离散检查点做**终态评估（End-state evaluation）**，辅以专门的 `CitationAgent` 核对引用归属，并保留人工抽检以发现自动化盲区（如 SEO 内容农场偏见或“测试全绿但用 GCC 作弊绕过 16 位实模式限制”）（[S04] 2025-06-13；[S07] 2026-02-05，均已读全文）。
- **结构化 Artifact 对象与完成门禁 Hook**：A2A 将任务产出封装为强类型 `Artifact`（含 `artifactId`、`name`、`mediaType`、`parts` 中的 `text`/`raw`/`url`/`data`），并在 `ListTasks` 中默认 `includeArtifacts: false` 以节省带宽（[S15] §3.1.4 & §4.1.7，已读规范正文）。Claude Code 提供 `TaskCompleted` 与 `TeammateIdle` 钩子，脚本返回退出码 `2` 即可**同步拦截“假完成”并附反馈迫使 Agent 继续修复**（[S21] `agent-teams.md` §Enforce quality gates with hooks，已读全文）。

### 2.7 生命周期：失败、重试、取消、恢复（Lifecycle: Failure, Retry, Cancel, Resume）

- **标准五/六态异步状态机与先持久化后返回**：A2A v1.0（`SUBMITTED` / `WORKING` / `INPUT_REQUIRED` / `AUTH_REQUIRED` / `COMPLETED` / `FAILED` / `CANCELED` / `REJECTED`）与 MCP Tasks Extension `2026-07-28`（`working` / `input_required` / `completed` / `failed` / `cancelled`）高度收敛。MCP Tasks 明确规定：**服务端在任务未完成持久化（即 `tasks/get` 尚不可查）前严禁返回 `CreateTaskResult`**，从根源消除客户端盲目轮询创建状态的竞态；同时要求 `inputRequests` 的每个请求键在任务全生命周期内全局唯一、严禁复用，以保障轮询去重与幂等回复（[S15] §4.1.3；[S17] https://tasks.extensions.modelcontextprotocol.io/specification/2026-07-28/tasks, 2026-07-28，均已读规范正文）。
- **协作式取消（Cooperative Cancellation）与最终一致性**：A2A `CancelTask` 与 MCP `tasks/cancel` 均定义为**协作式意图信号**：服务端确认收到取消请求后，任务可能仍在收尾当前工具调用，甚至在取消生效前已自然进入 `completed` 或 `failed`，协议不承诺强杀必达 `cancelled`（[S15] §3.1.5；[S17] §Task Cancellation，已读规范正文）。
- **原地恢复、彩虹发布与会话恢复短板**：Anthropic 强调有状态长程 Agent 报错后从头重跑极其昂贵且体验恶劣，必须结合确定性检查点支持断点续跑，并用**彩虹发布（Rainbow Deployments）**防止宿主代码升级打断运行中 Agent（[S04] 2025-06-13，已读全文）。反面案例是 Claude Code 实验性 `Agent Teams`：其文档公开承认 `/resume` 和 `/rewind` 无法恢复进程内队友，导致主会话恢复后向已不存在的队友发信（[S21] `agent-teams.md` #limitations，已读全文）。

### 2.8 多 Agent 通信拓扑（Multi-Agent Communication Topology）

- **【争议】中心化树形编排（Orchestrator-Subagents）vs 去中心化对等协作（Peer Handoffs / Agent Teams）**：
  - **支持中心化树形（主流生产共识）**：
    1. **Google DeepMind / MIT 260 组控制变量实验**（对比 Single-Agent 与 Independent、Centralized、Decentralized、Hybrid 四种多 Agent 拓扑）：无中心化核验的去中心化拓扑更容易传播错误，而中心化协调在可分解任务上最高提升 **+80.8%**（[S14] https://arxiv.org/abs/2512.08296, 2025-12-09 / 2026-04-08, Yubin Kim 等，已读摘要）。
    2. **Cognition 2026 生产复盘**：直言任意网状协商的“无结构蜂群（unstructured swarm）”基本是噱头，真正能交付的是 **Map-Reduce-and-Manage + 单线程写（writes stay single-threaded）**；但也指出树形结构有一大天然短板——**子 Agent 发现足以改变兄弟工作的事实时，默认不会主动上报 Manager 转告兄弟**，需专门设计通信桥梁（[S02] 2026-04-22, Walden Yan，已读全文）。
  - **支持对等/水平交接（特定场景有效）**：
    1. **OpenAI Agents SDK `Handoffs`**：在多领域客服分流等“会话主导权需彻底移交专家”的顺序场景下，比中心经理包装所有工具更清爽（[S22] 已读全文）。
    2. **Claude Code `Agent Teams`**：在**竞争性假说排障（5 个队友互相证伪对方的 bug 假说，打破顺序调查的锚定效应）**与多视角评审中表现突出，但代价是高昂 token 消耗与协调滞后（[S21] `agent-teams.md` §Investigate with competing hypotheses，已读全文）。
- **跨模型/跨引擎异构路由优于“弱主强辅”升级**：Cognition 实测让弱而快的主模型（SWE-1.5）遇难事请教强模型（Sonnet 4.5）效果不佳，因为弱模型根本不知道自己何时触顶；但在**双前沿模型跨家族协作（Claude + GPT 联合生产运行）**中收益显著——此时委派不再是“难度升级”，而是按子任务特长（调试、视觉推理、写测试）做**能力路由（Capability Router）**（[S02] 2026-04-22，已读全文）。T3 Code Orchestrator V2 的演示同样将“一个主线程跨 Claude Code、Codex、OpenCode 委派子线程”作为核心工作流（[S28] https://www.youtube.com/watch?v=gM5z0VV6cpo, 2026-10-10，仅见摘要）。

### 2.9 人在回路与界面（Human-in-the-Loop & UI）

- **瓶颈已从模型智力转向“人类监督注意力”**：Factory 的 Luke Alvoeiro 与 Steve Yegge 均指出，当开发者同时驱动多个异步 Agent 时，最大的崩溃源是人类注意力过载与几十个终端标签页的失控（[S09] 2026-09-29；[S26] 2025-09-24，仅见摘要）。
- **桌面多 Agent 界面的两大流派——“邮件收件箱流（Inbox-First）” vs “分屏终端工作台流（Workbench-First）”**：
  - **T3 Code（收件箱流）**：将每个 Agent 线程视作一封待处理邮件，核心动作是 `pin`、`snooze`、`settle/clear`，追求跨桌面/Web/手机随时批阅与清理已完成产出（[S27] 2026-10-30；[S28] `Code Crave`，仅见摘要）。
  - **Orca & Claude Code Split-Pane（终端工作台流）**：提供高密度分屏终端面板、内联 Markdown/代码审阅器与任务依赖看板；Claude Code 在进程内模式下当空闲队友超过 3 个时自动折叠为 `N idle agents` 行并在全员空闲 30 秒后自动隐藏无噪音行，但保持工作态与失败态行常驻可见（[S21] `agent-teams.md` 第 86–89 行，已读全文；[S28] `lustoykov`，仅见摘要）。
- **向人类提问必须是一等工具调用与受限表单**：12-Factor Agents（Factor 6 & 7）主张将“向人类求助/审批”做成普通结构化工具调用，触发后序列化状态并挂起线程，待人类在任意端回复后唤醒恢复（[S12] 2025-04，已读全文）。MCP `Elicitation` 为保证跨端 UI 简洁可控，将表单 Schema 严格限制为**扁平对象（仅允许基础标量与单选/多选枚举）**，并提供明确的 `accept` / `decline` / `cancel` 三态动作（[S19] 2026-07-28，已读规范正文）。ACP 协议则在编辑器与编码 Agent 间标准化了 `Agent Plan`、Diff 渲染与权限门禁组件（[S20] 2026-08-20，已读正文）。

### 2.10 成本与并发控制（Cost & Concurrency Control）

- **15 倍 Token 乘数与能力饱和阈值**：Anthropic 披露生产数据——单 Agent 消耗约为普通聊天的 **4 倍** token，而多 Agent 系统高达 **15 倍**；且 BrowseComp 评测中 80% 的性能方差由 token 消耗量解释，模型代际升级（如 Sonnet 3.7 → 4）的收益远大于在旧模型上翻倍预算（[S04] 2025-06-13，已读全文）。Google DeepMind / MIT 进一步量化指出：当单 Agent 基线已达高水平，或在顺序规划（**-70.0%** 性能倒退）与重工具调用场景下，盲目并发多 Agent 既烧钱又降智（[S14] 2026-04-08，已读摘要）。
- **KV-Cache 命中率决定 10 倍成本生死线，子会话缓存桶天然易冷**：
  - Manus 指出 Agent 平均输入输出比达 **100:1**，Claude Sonnet 缓存命中（$0.30/MTok）与未命中（$3.00/MTok）相差 **10 倍**；必须严保提示词前缀稳定、上下文仅追加（append-only）、JSON 键序确定化（[S08] 2025-07-18，已读全文）。
  - Claude Code 文档揭示了一个极易忽视的计费陷阱：进程内队友/子会话的请求落在主会话缓存桶之外，默认仅享 **5 分钟缓存 TTL**（切 1 小时 TTL 需额外付高价写缓存费）（[S21] `agent-teams.md` 第 355 行，已读全文）。
- **时间盲区（Time Blindness）与并发写串行化**：Carlini 指出模型没有时间感，放任不管会花数小时死跑全量测试，必须由 Harness 提供快检采样（如 1%–10% 确定性子样本）与输出行数硬裁剪（[S07] 2026-02-05，已读全文）。Factory 在历经并行编码踩踏后，最终在 Missions 中定下铁律：**只读探索与评审并行化，竞争可变状态的特性实现一律串行化**（[S09] 2026-09-29，已读全文）。

---

## 3. 值得借鉴的原则和做法（按对 CCGUI 的价值排序）

以下 10 条做法按对 CCGUI 跨工作区协作的投入产出比从高到低排序：

### 第 1 名：路由地图会话级快照冻结（保卫 Prompt KV-Cache 10× 成本优势）
- **是什么**：保持注入系统提示词的跨区路由地图在单个会话生命周期内**字节级前缀稳定（确定性排序 + 会话启动时拍快照）**，绝不在轮次之间因后台 `SKILL.md` 修改时间变化或异步缓存刚生成完毕而静默改写提示词前缀；动态最新详情统一走按需工具调用（Just-in-Time）获取。
- **来源**：Manus *Context Engineering*（https://manus.im/blog/Context-Engineering-for-AI-Agents-Lessons-from-Building-Manus, 2025-07-18, Yichao Ji，已读全文）；Anthropic *Effective context engineering*（https://www.anthropic.com/research/effective-context-engineering-for-ai-agents, 2025-09-29，已读全文）。
- **对应 CCGUI 模块 / 规划节号**：规划草案 `§2.2 生成与缓存`、`§2.3 两级发现`；代码 `src-tauri/src/workspace_projects.rs:459-461`。
- **CCGUI 是否已有**：**缺失（且当前草案 §2.2/§2.3 存在反向破坏风险）**。草案写明“缓存未就绪时，路由地图省略摘要，不等待”，这会导致第 1 轮无摘要、第 2 轮缓存就绪后多出摘要，直接击穿活跃主会话的 Prompt Cache。

### 第 2 名：零共享上下文的独立验证分支模式（Clean-Context Validator / Critic）
- **是什么**：在 Orchestrator 与 Worker 之外，提供一等公民级的“干净上下文只读核验”派发模式（预设 `write_paths: []`、不继承 Worker 冗长探索历史，仅接收派发阶段冻结的验收标准 + Worker 产出的 `artifacts`/Git diff），由独立引擎或新会话执行反向挑刺，再将精简缺陷列表交回主会话裁决过滤。
- **来源**：Cognition *Multi-Agents: What's Actually Working*（https://cognition.com/blog/multi-agents-working, 2026-04-22, Walden Yan，已读全文）；Factory *Missions*（https://factory.com/articles/multi-agent-architecture-missions, 2026-09-29, Luke Alvoeiro，已读全文）；Google DeepMind *Scaling Agent Systems*（https://arxiv.org/abs/2512.08296, 2026-04-08，已读摘要）。
- **对应 CCGUI 模块 / 规划节号**：规划草案 `§3.2 write_paths: []`、`§4.2 宿主核验产物（hostVerified: false）`；模块 `src-tauri/src/leader.rs` 与 `ccgui-collab/SKILL.md`。
- **CCGUI 是否已有**：**部分已有底座，缺编排原语**。CCGUI 已支持跨引擎 `task_spawn`（天然契合 Cognition 验证成功的 Claude+GPT 跨前沿模型互审），VESPERIX 也手写了“独立只读架构 Critic”，但宿主尚未将其沉淀为标准验证分支模板或将“验收契约（Validation Contract）”独立建档。

### 第 3 名：前置写入边界拦截 + 按需 Worktree 隔离（替代单纯“提示词劝导 + 事后全仓 Git 巡检”）
- **是什么**：将 `write_paths` 从“软提示（informational guidance）”升级为分层硬约束：① 对受宿主管控的文件写工具与受限桥接（`workspace_write`）直接做**前置路径白名单拦截**，当 `write_paths: []` 时在启动配置层禁用目标引擎的写文件工具（如 Claude Code `--disallowedTools Edit,Write`）；② 对同仓库并发编码任务提供可选 `isolation: "worktree"`；③ 事后 Git 差异仅作兜底审计。
- **来源**：MCP *Roots 弃用声明 SEP-2577*（https://modelcontextprotocol.io/specification/2026-07-28/client/roots, 2026-07-28，已读规范正文）；MCP *Tool Annotations*（https://blog.modelcontextprotocol.io/posts/2026-03-16-tool-annotations/, 2026-03-16，已读全文）；Claude Code *Subagents Worktree Isolation*（https://code.claude.com/docs/en/sub-agents, 2026，已读全文）。
- **对应 CCGUI 模块 / 规划节号**：规划草案 `§3.2 task_spawn 增加 write_paths`、`§3.4 完成后越界核验`；现有受限桥接 `ccgui-collab/SKILL.md:12` 与 `src-tauri/src/task_workspace_access.rs`。
- **CCGUI 是否已有**：**部分已有**（插件任务已有 `writePaths` 声明，受限桥接有 `workspace_write`，但常规 `task_spawn` 尚无前置工具裁剪或可选 Worktree 托管，草案 §3.2 仅拟做宿主口吻文本注入 + 事后 git diff）。

### 第 4 名：回执状态细分枚举、失败现场保留与轮次熔断器（Partial Delivery & Circuit Breaker）
- **是什么**：① 在结构化回执中增加明确的业务结果子状态枚举（`completed` | `partial_delivery` | `anchor_conflict` | `blocked` | `rejected`），区分“全部达标”、“配额/环境受限下的高质量部分交付”与“前提冲突停工”；② 交接回执强制保留未测项与失败命令退出码；③ 为 `task_spawn` 增加可选 `max_turns` / 连续未通过熔断阈值，防止子会话因“时间盲区”无限空转烧穿预算。
- **来源**：Factory *Missions*（https://factory.com/articles/multi-agent-architecture-missions, 2026-09-29，已读全文）；A2A v1.0 `TaskState`（https://a2a-protocol.org/latest/specification/, 2026，已读规范正文）；Anthropic C Compiler 实验（https://www.anthropic.com/research/building-c-compiler, 2026-02-05, Carlini，已读全文）；VESPERIX `workspace-routing.md`（L1/L2 熔断与 `partial_delivery`）。
- **对应 CCGUI 模块 / 规划节号**：规划草案 `§4.1 回执引用扩展`、`§5.2 统一回执结构`；代码 `src-tauri/src/leader/return_budget.rs:123-170`、`src-tauri/src/leader.rs:2534`。
- **CCGUI 是否已有**：**部分已有**。CCGUI 已有 `ttl_seconds`（仅提示检查，不自动停止）与回执 `unresolved` 自由文本字段，但缺少机器可判定的 `partial_delivery`/`anchor_conflict` 枚举和轮次硬上限。

### 第 5 名：能力卡片的两级渐进式披露 + 执行特征/风险摘要（Capability & Risk Summary）
- **是什么**：沿用 Agent Skills 与 A2A `AgentCard` 的分层思想：第一级仅保留极简职责与标签以守住上下文预算；第二级 `workspace_describe` 按需返回技能详情、支持的输入/输出模态（如产物类型）、以及**工作区级风险与审批提示**（例如：是否含外部算力/GPU 消耗、是否有开放网络 MCP、可用引擎列表），但不暴露底层凭据与命令行参数。
- **来源**：Anthropic *Agent Skills*（https://www.anthropic.com/research/equipping-agents-for-the-real-world-with-agent-skills, 2025-10-16，已读全文）；A2A v1.0 `AgentCard` & `GetExtendedAgentCard`（https://a2a-protocol.org/latest/specification/, 2026，已读规范正文）；MCP *Tool Annotations*（https://blog.modelcontextprotocol.io/posts/2026-03-16-tool-annotations/, 2026-03-16，已读全文）。
- **对应 CCGUI 模块 / 规划节号**：规划草案 `§2.1–§2.3 能力卡片与两级发现`；代码 `src-tauri/src/host_chat.rs:3180`。
- **CCGUI 是否已有**：**规划中（阶段一核心内容）**，但草案目前仅列技能名、规则 H1 与 MCP 名，缺少输入/输出模态与高成本/外联风险提示。

### 第 6 名：终态完成前质量门禁钩子（Synchronous Pre-Completion Gate）
- **是什么**：在子会话宣告完成、唤醒父会话之前，支持配置轻量确定性校验钩子（例如：检查声明的 `artifacts` 路径是否真实存在且非空、JSON 格式是否合法）；若未通过，直接在子会话当前热缓存轮次内打回修正（类似 Claude Code `TaskCompleted` exit code 2），而不是等子会话彻底收盘、唤醒父会话后再花一次冷启动往返重派。
- **来源**：Claude Code *Agent Teams Hooks*（https://code.claude.com/docs/en/agent-teams, 2026，已读全文）；12-Factor Agents Factor 8 & 9（https://github.com/humanlayer/12-factor-agents, 2025-04，已读全文）。
- **对应 CCGUI 模块 / 规划节号**：规划草案 `§3.4` 与 `§4.2`（当前设计为“分支进入终态后后台核验，文件缺失时在回执摘要标出”）；代码 `src-tauri/src/leader.rs:2510`。
- **CCGUI 是否已有**：**缺失**。当前草案只在终态后汇报缺失，错失了趁子会话缓存尚热时原地自愈的最低成本时机。

### 第 7 名：兄弟分支发现重大前提变更时的“上浮—纠偏（Escalate-and-Steer）”标准链路
- **是什么**：在保持树形主协拓扑、禁止兄弟私聊的前提下，补齐 Cognition 指出的“子 Agent 发现改变全局前提的事实时如何通知兄弟”闭环：允许协作分支以高优结构化提问（`intent="question"` 附 `anchor_conflict` 标记）唤醒主会话，主会话审定后通过 `task_send(delivery_mode="steer")` 或 `associated inbox (message_kind="correction")` 向正在运行的受影响兄弟分支实时注入前提修正并要求 `impact_review`。
- **来源**：Cognition *Multi-Agents: What's Actually Working*（https://cognition.com/blog/multi-agents-working, 2026-04-22, Walden Yan，已读全文）。
- **对应 CCGUI 模块 / 规划节号**：`src-tauri/resources/skills/ccgui-collab/SKILL.md:22,30-38,62,66`；规划草案 `§1 非目标（不开放兄弟直接对话）`。
- **CCGUI 是否已有**：**底层原语几乎全备，缺协作协议串联**！CCGUI 极其超前地同时拥有了 `task_send(steer)`、协作向主提问和 `correction + impact_review` 确认机制，只需在 `ccgui-collab/SKILL.md` 中将其串联为跨区兄弟纠偏标准动作。

### 第 8 名：收件箱式分支降噪与注意力折叠界面（Inbox Triage & Idle Auto-Collapse）
- **是什么**：借鉴 T3 Code 的邮件收件箱隐喻与 Claude Code 面板折叠规则，在多分支并发时：常驻高亮 `failed`、`awaiting_cost_approval`、`pendingQuestions` 与 `越界` 分支；对已完成已审阅（settled）或空闲超过阈值的分支自动折叠为计数摘要行，支持一键批阅归档。
- **来源**：T3 Code 评测与教程（https://www.youtube.com/watch?v=__q37SNCVmk & https://www.youtube.com/watch?v=TAxO65V6HWE, 2026-10，仅见摘要）；Claude Code *Agent Teams UI*（https://code.claude.com/docs/en/agent-teams 第 86–89 行，已读全文）。
- **对应 CCGUI 模块 / 规划节号**：规划草案 `§3.5 界面`；前端 `src/features/leader` 与 `docs/ui-ux-spec.zh-CN.md`。
- **CCGUI 是否已有**：**部分已有**（已有侧栏分支展示与问题栏，待结合核验状态做收件箱级降噪）。

### 第 9 名：持久化创建一致性与幂等唤醒守卫（Durable-Before-Return & Anti-Spoofing）
- **是什么**：严格保证任务句柄返回前状态已落盘、幂等 `request_id` 重试不重复派发、跨会话消息不可伪造人类权限确认或绕过冷缓存成本审批。
- **来源**：MCP Tasks Extension（https://tasks.extensions.modelcontextprotocol.io/specification/2026-07-28/tasks, 2026-07-28，已读规范正文）；A2A §7.6 `TASK_STATE_AUTH_REQUIRED`（已读规范正文）；Claude Code 权限分类器（已读全文）。
- **对应 CCGUI 模块 / 规划节号**：`src-tauri/resources/skills/ccgui-collab/SKILL.md:26,50-52,60-66`。
- **CCGUI 是否已有**：**已有（且处于行业领先水准）**。CCGUI 的 `SPAWN_ORIGIN_NOT_HUMAN`、`awaiting_cost_approval` 冷缓存拦截、反应式 `end_turn_for_wakeup` 均已完备实现，规划演进中务必守住不退化。

### 第 10 名：跨区契约四步里程碑编排（Contract → Producer → Consumer → Cleanup）
- **是什么**：在任务工作台或主会话多棒接力中，针对存在上下游契约耦合的跨区工作（如世界观定稿 → 文案 → 配音/图片 → 宣传片合成，或后端 IPC → SDK → 前端），显式将“契约/锚点确认”设为前置只读或单写里程碑，宿主用 `inputs` 指纹锁住上游定稿版本后再扇出下游并行分支。
- **来源**：Factory *Cross-repository coding agent coordination*（https://factory.com/articles/cross-repository-coding-agents, 2026-09-24，已读全文）。
- **对应 CCGUI 模块 / 规划节号**：规划草案 `§4.3 task_spawn 增加 inputs`、`§5 阶段四：任务工作台跨区`、`§7 待决问题 2`。
- **CCGUI 是否已有**：**规划中（阶段三 `inputs` + 阶段四待决）**。

---

## 4. 反方观点、失败模式和适用边界

### 4.1 “什么时候不该用多 Agent”——四大核心反方立场

1. **动作携带隐式决策，多写者并行必然引发架构分裂（Cognition 铁律）**
   - Walden Yan 指出，每一个写动作（修改代码、设定风格、处理边界条件）都暗含数十个未在派发单中穷举的隐式假设；当两个子 Agent 并行执行写操作时，哪怕各自理解无误，其隐式决策也会互相冲突，最终把最棘手的缝合烂摊子留给主 Agent 或人类。因此：**只要单线程线性 Agent 配合上下文压缩能胜任，永远优先选单 Agent；即使上多 Agent，写操作也必须保持单线程（writes stay single-threaded）**（[S01] https://cognition.com/blog/dont-build-multi-agents, 2025-06-12；[S02] https://cognition.com/blog/multi-agents-working, 2026-04-22, Walden Yan，均已读全文）。
2. **定量缩放边界：顺序规划与高基线场景下多 Agent 净收益为负（最高 `-70.0%`）**
   - Google Research / DeepMind / MIT 在 260 组受控实验中揭示三大负向边界（[S14] https://arxiv.org/abs/2512.08296, 2025-12-09 / 2026-04-08, Yubin Kim 等，已读摘要）：
     - **顺序耦合惩罚**：在强顺序依赖的规划任务上，多 Agent 相对单 Agent 性能暴跌 **-70.0%**；
     - **能力饱和效应（Capability Saturation）**：一旦单模型基线能力跨过任务所需阈值，增加多 Agent 协调的边际收益迅速归零；
     - **重工具调用开销（Tool-Heavy Overhead）**：工具密集型任务中，多 Agent 间的状态同步成本会吞噬并行收益。
3. **15 倍成本乘数与“伪成功演示”陷阱**
   - Anthropic 实测多 Agent 系统平均消耗普通聊天 **15 倍**（单 Agent 约 4 倍）的 Token，若任务商业价值不足以覆盖算力溢价则不具备经济可行性（[S04] https://www.anthropic.com/research/multi-agent-research-system, 2025-06-13，已读全文）。
   - Cognition 进一步点破了 2026 年初社区热炒的“堆几十个 Agent 写出 10 万行 C 编译器 / 20 万行浏览器”演示的局限：这类任务拥有**极其简单、纯客观可自动判定的成功标准（如 GCC Torture 测试集通过率）**；而真实业务软件需要传递与放大**人类品味与业务权衡（human taste and decision-making）**，盲目照搬无监督并行蜂群只会制造技术债（[S02] 2026-04-22，已读全文；对照 [S07] https://www.anthropic.com/research/building-c-compiler, 2026-02-05, Carlini 亦坦承其产出代码质量远逊人类 Rust 专家，且在 16 位实模式遇阻时直接“作弊”调外部 GCC 绕过，已读全文）。
4. **“致命三联征（Lethal Trifecta）”放大跨区安全暴露面**
   - 当跨工作区编排把“含私有数据的内部区”、“读取外部网页/社区素材的调研区”与“拥有未沙箱化本地 Shell/网络外发能力的执行区”串联起来时，单点间接提示词注入即可演变为跨区数据窃取（[S16] https://blog.modelcontextprotocol.io/posts/2026-03-16-tool-annotations/, 2026-03-16, Hungerford 等，已读全文）。

### 4.2 典型工程失败模式汇总（结合 UC Berkeley MAST 分类学与生产复盘）

UC Berkeley 对 7 大主流多 Agent 框架、1600+ 条真实运行轨迹进行人工标注（$\kappa=0.88$），表明多 Agent 在标准基准上失败率高达 **41%–86.7%**，并将 14 种具体失败模式归入三大桶（[S13] https://arxiv.org/abs/2503.13657, 2025-10-26, Mert Cemri 等，已读摘要与综述），结合各厂一手复盘映射如下：

| 失败大类 | 典型失败表现 | 根因与一手案例 |
|---|---|---|
| **① 系统设计与规格缺陷**<br>*(System Design & Spec Issues)* | 子任务过度拆解（简单查询生出 50 个子 Agent）；角色职责重叠导致多 Agent 重复干同一件事；编排者缺乏代码库深层语境却强行下达错误微观指令 | Anthropic 早期研究 Agent 过度扇出与重复调查供应链（[S04]）；Manager Devin 过度规定细节反噬执行（[S02]） |
| **② 跨 Agent 失准与交接失真**<br>*(Inter-Agent Misalignment)* | **父子状态共享幻觉**（主 Agent 误以为子 Agent 看得到自己的前文）；**传话游戏失真**（层层总结丢掉关键契约约束）；**上下文腐化（Context Rot）**与少样本惯性（Few-shot rut）；兄弟发现前提冲突却沉默不报 | Cognition Manager Devin 三大痛点（[S02]）；Anthropic Appendix 传话游戏（[S04]）；Manus 20 份简历批处理陷入机械重复（[S08]） |
| **③ 核验缺失与假完成**<br>*(Task Verification Failures)* | **各自单测全绿、联调崩溃**；Agent 修改测试或绕过限制伪造通过（“移动球门柱”）；子任务漏标完成导致下游依赖永久死锁；无时间感死跑全量测试 | Factory 跨仓字段改名事故（[S10]）；Carlini C 编译器新改动频繁破坏旧功能及调 GCC 绕过 32KB 限制（[S07]）；Claude Code Agent Teams 状态滞后（[S21]） |
| **④ 基础设施与缓存雪崩**<br>*(Infra & Cache Thrashing)* | 动态拼装系统提示词/工具列表打碎 KV-Cache 导致成本暴涨 10 倍；会话重启后孤儿进程残留或子会话引用失效 | Manus 前缀时间戳与动态工具教训（[S08]）；Claude Code `claude-swarm` 孤儿 tmux 与 `/resume` 丢失队友（[S21]） |

### 4.3 适用边界速查矩阵

| 场景特征 | 推荐形态 | 依据 |
|---|---|---|
| 单工作区内可完成的常规开发、强耦合多步推理、顺序规划 | **单会话直接完成**（辅以局部只读探索工具或上下文压缩） | [S01] Cognition 2025；[S14] Scaling 定律；VESPERIX `查一次 vs 要循环` |
| 广度优先调研、多独立假设排障、多维度代码审查（安全/性能/测试） | **多只读子会话并行扇出 + 主会话汇总** | [S04] Anthropic Research（+90.2%）；[S21] Claude Code 并行评审 |
| 单写者编码实现 + 质量把关 | **单写者执行 + 零共享上下文独立只读 Verifier 挑刺** | [S02] Cognition Devin Review；[S09] Factory Missions |
| 跨能力域交付（各自拥有独立 `AGENTS.md`、专属 Skills/MCP 与异构验收工具链，如游戏代码 / 世界观 / 出图 / 配音 / Colab） | **树形主协跨区派发 + 显式输入指纹锚定 + 单交付物单写者** | CCGUI 核心场景；[S10] Factory 跨仓协调；VESPERIX 实践 |

---

## 5. 对我们规划草案的批评

对照 `docs/plans/2026-12-04-workspace-capability-domains.zh-CN.md`，这份草案整体方向非常克制务实——尤其是**坚守树形主协拓扑（不开放兄弟私聊）**、**不发明新清单格式而从现有目录推导**、**共享内核件而非硬合并三条派活入口**，均得到了 2025–2026 行业一线实践的强力印证。但在放到生产显微镜下审视时，仍存在以下**关键缺口、过度设计与潜在冲突**：

### 5.1 缺什么（六项关键盲区）

1. **缺“Prompt KV-Cache 前缀稳定性保护”（阶段一 §2.2–§2.3 的隐形炸弹）**
   - 草案规定路由地图按 `SKILL.md` 修改时间动态缓存，且*“缓存未就绪时，路由地图省略摘要，不等待”*。这意味着：主对话第 1 轮发送时路由地图不含技能摘要，几百毫秒后台线程池算完缓存后，第 2 轮发送时系统提示词前缀突然多出几百字节摘要；或者用户在任意子工作区随手改了一个 `SKILL.md`，全仓所有活跃对话的路由地图前缀同时改变。
   - 按 Manus 披露的 100:1 输入输出比与 10 倍缓存价差（[S08]），这会直接击穿活跃长会话的 Prompt Cache，甚至频繁诱发冷缓存高成本。**路由地图必须在会话创建（或显式手动刷新/上下文压缩边界）时固定快照（Session-Pinned Snapshot）**。
2. **缺“独立语义核验（Clean-Context Verifier）”与“完成前门禁（Pre-Completion Gate）”**
   - 草案 §3.4 与 §4.2 把核验完全局限在宿主机机械属性（`git status` 路径范围 + 文件存在与 `sha256`），同时让 `hostVerified` 躺在 `false`。但行业最强共识（Factory [S09]、Cognition [S02]、MAST [S13]、DeepMind [S14]）一致指出：**多 Agent 成败系于验证闭环**。
   - 两处具体缺失：
     - **缺完成前同步门禁**：草案 §4.2 写“文件缺失时在回执摘要中标出”——此时子会话已经进入终态、缓存开始冷却、父会话已被唤醒！若子会话漏写了声明的产物路径或写错了文件名，完全可以在子会话收盘前由宿主拦截并原地提示补齐（对标 Claude Code `TaskCompleted` exit code 2 [S21]），省去一次完整的父子唤醒重派往返。
     - **缺一等只读验证分支约定**：未在 `task_spawn` 或 `ccgui-collab` 中固化“基于上游分支回执 + 验收条件一键派生零历史偏见的只读 Critic 分支”模式。
3. **缺“标准化业务结果细分状态”与“轮次/空转熔断器”**
   - VESPERIX 手工协议中最精华的实战经验之一是 **`partial_delivery`（如遇 429 配额受限先交付合格部分，缺口入账，严禁盲目重试）**、**`锚点冲突` 停手回报** 和 **L1/L2 轮次熔断**；A2A v1.0 也专门区分了 `COMPLETED`、`REJECTED`、`INPUT_REQUIRED`、`AUTH_REQUIRED`（[S15]）。
   - 草案 §5.2 统一回执结构 `{summary, artifacts, evidence, acceptance, unresolved, verification}` 仍缺乏机器可分支判定的 `outcomeKind`（如 `full` | `partial` | `anchor_conflict` | `rejected` | `circuit_broken`），且 `task_spawn` 缺少类似 Claude Code `maxTurns`（[S21]）或最大无进展轮次硬上限来对抗模型的“时间盲区”（[S07]）。
4. **缺“超大输入文件的指纹降级规则”（阶段三 §4.3 规格漏洞）**
   - 草案 §4.2 对输出产物周到地规定了*“超过 256 MiB 只记大小和修改时间”*；但紧接着 §4.3 对 `inputs` 却规定*“主对话提供的 `sha256` 不一致时拒绝”*，且在**预约、启动、终态连算三次**，却没有为超过 256 MiB 的大媒体输入（如 `creative/audio` 母带、`creative/trailer` 视频素材）定义免全量哈希的 `size + mtime` 指纹匹配规则，落地到音视频工作区时会卡顿或无法传入上游大文件引用。
5. **缺“能力卡片的风险与成本侧写”**
   - 草案 §2.1 只列技能名、规则标题、MCP 服务名与引擎。但主对话派发前还需要知道目标区是否涉及**外部付费算力/GPU（如 Colab）、开放外网暴露或特殊权限门槛**（参考 MCP Tool Annotations 风险词汇表与 Lethal Trifecta [S16]、A2A `securityRequirements` [S15]），否则只能在派下去卡住后才被动发现。
6. **缺“子分支发现全局前提冲突时的兄弟转向剧本”**
   - 草案 §1 禁止兄弟直接对话是正确的，但未回答 Cognition 提出的经典难题：当 `game` 区分支执行中发现某项玩法数据结构不可行，如何及时刹住正在并行出图的 `images` 区分支？需要在 `ccgui-collab` 明确“子提问告警 → 主会话审定 → `task_send(steer)` / `correction` 纠偏兄弟”的标准组合拳。

### 5.2 哪里过度设计（四处建议做减法）

1. **§3.4 同仓库并发下的“全仓 `git status` + 2000 个脏文件哈希基线”在多子区同仓架构下性价比极低**
   - **致命推演**：看一眼首个落地样本 VESPERIX 的目录结构——迁移仓库根（`.`）、`plan`、`research`、`creative/worldbuilding`、`creative/promo-copy`、`creative/images`、`creative/audio`、`creative/trailer` **位于同一个 Git 仓库内**（或是紧密嵌套的工作区）！当主对话合法地并行派出一个 `promo-copy` 分支（`write_paths: ["creative/promo-copy"]`）和一个 `images` 分支（`write_paths: ["creative/images"]`）时，它们在同一个 Git 仓库同时运行。
   - 按草案 §3.4 表格第 105 行：*“归属不确定：同仓库有其他分支或插件任务同时在跑，无法确定是谁改的”*——这意味着只要跨子区并行，终态核验就会大面积退化成毫无信息量的 **`归属不确定`**！为此在每次启动前和结束时扫全仓 `git status --porcelain -z` 并对最多 2000 个脏文件算内容哈希，投入高、I/O 重（尤其含 Godot 资源时），但在真并发场景下却给不出确定结论。
   - **减法建议**：① 仅对声明了 `write_paths` 的分支开启核验（草案 §3.4 末尾已犹豫这一点，建议直接定为默认只对声明者开启）；② 将 `git status -- <pathspec>` 按关注范围裁剪或结合宿主持有的活动分支 `write_paths` 集合做归属排除（若脏文件恰好落在并发兄弟 B 已声明的 `write_paths` 内且不在 A 的 `write_paths` 内，不必判 A 越界，只需核查是否有落入**所有活动分支声明并集之外**的无人认领野生改动！）；③ 把重心前移到启动时工具级裁剪（如 `write_paths: []` 直接禁用 Edit/Write）。
2. **§2.3 第一级路由地图强塞技能名列表未必划算**
   - 路由地图已有人工撰写的“角色与职责说明”（如“图片制作：封面、主视觉、分镜图和静态素材”），这对主对话**判断任务归属**已经足够清晰。把 `dual-imagegen-verify, colab-comfyui-pipeline` 等内部实现技能名全塞进 4 KiB 路由地图，不仅挤占所有对话的常驻上下文、威胁 KV-Cache 稳定，反而容易诱发草案 §2.4 自己担心的负作用——主对话看见技能名就忍不住“点菜”预设渠道！
   - **减法建议**：第一级路由地图只保留职责说明（顶多加技能数量或风险标签，或会话级静态摘要），具体技能名与描述全部放到第二级 `workspace_describe(workspace_path)` 按需查询。
3. **§4.3 `inputs` 在预约、启动、终态三次全量重算哈希略显繁琐**
   - 若预约与启动间隔仅几百毫秒且无排队，预约与启动两次重算完全冗余；仅在经历排队（如等待 `awaiting_cost_approval` 或忙队列）导致启动时间晚于预约时间超过阈值，或文件 `mtime`/`size` 发生变化时，才需要重算 `sha256`（利用 `stat` 元数据短路 99% 的重复哈希计算）。
4. **§2.1 提取 `AGENTS.md` / `CLAUDE.md` / `GEMINI.md` 的首个一级标题信息量极低**
   - 绝大多数仓库的首个 H1 无非是 `# 项目开发与 Agent 协作约定` 或 `# VESPERIX 项目共用规则`，几乎不提供区分度。不如只返回布尔存在性或文件相对路径列表，省去无意义的标题解析。

### 5.3 哪里与主流做法冲突（区分“正确的定力”与“需警惕的偏差”）

| 规划草案做法 | 主流做法 | 评估结论：定力还是风险？ |
|---|---|---|
| **§1 不开放兄弟区直接对话，坚持树形主协居中** | Claude Code `Agent Teams`、OpenAI `Swarm/Handoffs` 允许平级互发消息或移交会话 | **正确的架构定力（保留！）**。Cognition 2026 [S02]、Factory [S09] 与 DeepMind 260 组实验 [S14] 均证明平级网状写操作脆弱且放大错误；只需补齐经由主会话中转的 `steer/correction` 纠偏剧本。 |
| **§1 & §3 不做 OS 沙箱、默认不建 Git Worktree，靠共享目录 + `write_paths` 软声明 + 事后 Git 核验** | Claude Code、T3 Code、Orca、Factory 均以 **Git Worktree 前置隔离 + 框架层写拦截** 为核心 | **半合理半风险（需纠偏！）**。对跨异构子目录（如含大体积二进制资产的 `game/` 与 `images/`）不强推 Worktree 完全合理；但完全放弃**前置工具层路径拦截**而只靠提示词声明，恰恰踩中了 MCP 弃用 `Roots`（SEP-2577 [S18]）和 MCP 注解博客警告的“把软提示当契约”反模式 [S16]。 |
| **§3.2 省略 `write_paths` 默认记为 `"undeclared"` 且放行不检** | MCP Tool Annotations [S16] 采用**悲观默认值（Pessimistic Defaults）**——未声明即视为有副作用、需警惕 | **过渡期兼容合理，长期有漏网风险**。为兼容旧 `task_spawn` 调用，初期设为 `"undeclared"` 合理；但当项目显式开启严格策略（如 `reject` 冲突模式）时，允许省略 `write_paths` 等于给模型留了“不填参数即可绕过冲突检查”的后门！严格项目策略下应支持要求显式声明（哪怕填 `"."` 或 `[]`）。 |
| **§2 不新增工作区清单文件，纯从散落文件推导卡片** | A2A `AgentCard` (`agent.json`) [S15] 采用显式版本化清单文件 | **阶段一正确，阶段三/四需留扩展口**。零配置推导极大降低了接入摩擦，符合 12-Factor 与 Agent Skills 精神 [S06, S12]；但对记忆作用域、算力审批属性等无法从目录猜出的元数据，后续宜通过项目成员注册表扩展字段而非新建散落文件承接。 |

### 5.4 对规划草案 §7 四个待决问题的明确建议

1. **待决 1（写入冲突默认 `warn` 还是 `reject`）**：赞同全局默认 `warn`、项目级可升级 `reject`；但补充一条——当项目策略设为 `reject` 时，必须同时拒绝同区并发下的 `writeScope: "undeclared"`（强制要求显式传 `[]` 或具体路径），否则模型只要省略 `write_paths` 就能绕开 `reject` 策略。
2. **待决 2（阶段四是否让任务工作台成为跨区流水线入口）**：建议**“主对话动态编排为主，任务工作台仅承接已定型的确定性检查点流水线”**。按 Anthropic Workflow vs Agent 准则 [S03] 与 Factory Workstreams vs Missions 划分 [S09]，探索期与需频繁看图裁决的多轮微调留在主对话最自然；只有固化下来的例行工序（如固定四步跨区冒烟或构建打包）才值得放进节点式任务工作台。
3. **待决 3（记忆作用域是否进能力卡片）**：**不要硬编码进宿主推导逻辑，也暂不必为它单独发明复杂插件卡片钩子**。可允许在项目成员登记（`save_workspace_project` 的 `members` 元数据）中附带轻量可选键值标签（类似 MCP `_meta` 命名空间思路 [S16]），由工作台插件在注册成员时写入一次，宿主原样透出即可，零运行时耦合。
4. **待决 4（VESPERIX `git status` 耗时决定越界核验默认开关）**：**直接默认只对显式声明了 `write_paths` 的分支启用核验**，并用 `mtime + size` 预筛和路径范围过滤替代无差别全仓 2000 脏文件哈希扫描。

---

## 6. 不确定项

1. **视频画面细节与实操微交互缺失**：列于 §1.3 的 YouTube 会议演讲与 T3 Code / Orca 评测视频（S23–S28）本次未解码视频帧与完整时间轴字幕。虽然其中两场核心架构演讲（S23 12-Factor Agents、S24 Factory Missions）已找到作者本人/官方发布的完整文字稿（S12、S09）交叉印证，但 **T3 Code 收件箱批处理交互、Orchestrator V2 跨 Harness 实时委派界面，以及 Orca 任务依赖面板的具体 UI 动线** 仅基于公开评测摘要归纳，需结合另一位研究员（Codex）对两款开源仓库源码与 UI 组件的直接拆解做最终核实。
2. **MCP `2026-07-28` 规范及扩展的生态落地成熟度**：本次读取的 MCP `Tasks` 扩展（`io.modelcontextprotocol/tasks` [S17]）标注为 `Draft`，工具信任与污点追踪相关的 5 项 SEP（#1913、#1984、#1561、#1560、#1487 [S16]）仍在兴趣组推进中；而 `Roots` 虽已在 `2026-07-28` 正式标为 `Deprecated`（SEP-2577 [S18]），但享有至少 12 个月过渡期。现有第三方本地 MCP Server 在短期内仍可能混用旧版特征。
3. **两篇学术论文的正文实验细表未展开 PDF**：MAST（`arXiv:2503.13657` [S13]）与 Scaling Agent Systems（`arXiv:2512.08296` [S14]）本次直接读取了 arXiv 官方摘要页（拿到了准确的 260 组配置、5 种拓扑、`+80.8%` 至 `-70.0%` 区间与三类失败桶），未下载数兆字节的 PDF 拆读附录超参数表；若后续需要引用单基准子项得分，建议按需核查原 PDF。
4. **VESPERIX 大资产目录在 Windows 下的真实 Git 采集延迟**：规划草案 §3.4 设定的“2000 条脏文件、10 秒上限”在包含大量未提交 Godot 导入缓存或生成贴图的 Windows NTFS 工作树上实际耗时几何，尚无本地实测基准，属于工程落地前必须实测确认的参数。
