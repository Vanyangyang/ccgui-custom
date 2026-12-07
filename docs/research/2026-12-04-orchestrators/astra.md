# 跨工作区协作的源码对照

2026-12-04 · CCGUI 工作区能力域规划评审 · Astra 源码研究

**建议把写入预约和交付核验提到能力发现之前。** VESPERIX 已能按职责把任务派到图片区、音频区和 game 区。眼下更容易导致返工的是两个写者同时修改同一交付物，或者下游拿着上游已修改的文件继续生产。CCGUI 已有写入声明、分支与运行身份、持久化唤醒和 worktree 创建，优先补齐这些入口之间的约束。四个开源样本提供了不同的取证方式，也显示了把“进程完成”误读成“交付已验收”的具体后果。[项目派发规则][P1] · [插件冲突排序][C19] · [父对话唤醒][C20] · [现有 worktree 创建][C9] · [Orca 的完成口径][O3]

## 1. 研究对象、版本与方法

| 对象 | 本次读取的提交 | 纳入理由 |
|---|---|---|
| T3 Code，`pingdotgg/t3code` | [`bf0694e4c49b`](https://github.com/pingdotgg/t3code/tree/bf0694e4c49b0f26632f40acb00f13d2e3465256) | 同一客户端实现任务委派、跨环境线程、回合 diff 和持久工作流，可以分别核查这些入口准许什么。[委派][T1] · [远端入口][T5] · [工作流][T21] |
| Orca 桌面端，`stablyai/orca` | [`60f0d45851bd`](https://github.com/stablyai/orca/tree/60f0d45851bd1ec1c630dc151082478f205988b6) | 与“多 agent 编码客户端”描述最吻合。桌面端有 coordinator、worker、按次派发的回执和人可操作的审批卡，作为 Orca 主样本。[派发结算][O12] · [审批卡][O16] |
| Vibe Kanban，`BloopAI/vibe-kanban` | [`85f224ca8c2b`](https://github.com/BloopAI/vibe-kanban/tree/85f224ca8c2b5789f9f0c3a0e0478407a143dad7) | 主动补选。一个 workspace 下能包含多个仓库，创建失败、冷启动补建和评审时漏掉某仓均有可读的实现，适合检验 VESPERIX 多区交付的故障语义。[逐仓创建][V4] · [审阅范围][V15] |
| Orca CLI，`orca-cli/orca` | [`5beeefcb5755`](https://github.com/orca-cli/orca/tree/5beeefcb57555962bb93facc54b5f82484731802) | 同名的独立 Go 项目，自述最接近“多 agent 编排器”。默认分支已有 run 存储、worktree 函数和状态转换，但产品主流程仍是骨架。作为消歧和反例纳入全部十维。[README][G1] · [命令入口][G14] · [已注册的 version][G8] · [runner 包][G9] |

**Orca 身份的证据边界。** 桌面项目 README 指向 `orca.dev`。另一个搜索结果 `ego/orca-terminal` 的 GitHub 元数据中，`parent.full_name` 为 `stablyai/orca`。它是 fork，不重复计为一种独立架构。Go 项目的仓库、语言、入口均不同。给定的 CCGUI 草案和本地项目说明里没有原用户提到 Orca 时的链接或截图，因此能判别项目之间的关系，不能认定用户专指其一。若线索是“桌面、终端、worktree、批注”，对应桌面样本。“Go、pod、SQLite、orca ship”对应 CLI 样本。[桌面仓 README](https://github.com/stablyai/orca/blob/60f0d45851bd1ec1c630dc151082478f205988b6/README.md) · [fork 的 GitHub 元数据](https://api.github.com/repos/ego/orca-terminal) · [fork 的固定快照](https://github.com/ego/orca-terminal/tree/f544820552e2625624e7c2bdff9bfa08597fd4af) · [Go 项目 README][G1]

**方法。** 先读草案、随宿主分发的协作协议、VESPERIX 的六栏派发与验收规则，再浅克隆上表四个公开仓库，按入口、状态变更、持久化、消费方和失败分支核对。下文“源码”指在固定提交上确认的静态路径，“文档”只表明作者这样描述，“未发现”限定在所查版本与相关入口。未安装依赖、构建或运行外仓脚本，也未做故障注入或性能实测。外部源码链接固定到完整 SHA。CCGUI 的[仓库](https://github.com/Vanyangyang/ccgui-custom)基线为 `4e7976078f48271347f26a4d26e7ac4ba8e72a6e`，工作树含已修改和未跟踪文件。VESPERIX 基线为 `68fe88f6add7f9d536ed6c8e1f7357ea6c63d471`，路由文件亦有本地修改。本地结论以工作树为准，链接指向实读文件，附录给出文件指纹。[草案][C1] · [CCGUI 协作协议][C5] · [VESPERIX 路由][P1]

## 2. 十个维度的机制对照

前四个项目列均为固定提交的源码观察。标有“文档”的功能只作为作者描述。最后一列以 CCGUI 当前工作树为准。

| 维度 | T3 Code | Orca 桌面端 | Vibe Kanban | Orca CLI | CCGUI 现状 |
|---|---|---|---|---|---|
| 1　任务模型与拆解 | `delegateTask` 记录父线程、run、node、目标模型及 completionWake。独立 workflow 可按具名步骤持久化结果、失败后暂停。未发现委派入口自动生成依赖图。[委派][T1] · [工作流][T21] | task 有 spec、parent、deps，依赖须同 run 且全部完成才进入 ready。dispatch 标识一次执行。拆分由调用方给出。[建任务][O1] · [执行结算][O12] | global MCP 可建父子 issue 及 blocking、related、duplicate 关系。启动工作另有 workspace/session 入口。未发现建阻塞关系即触发自动调度。[子 issue][V1] · [关系][V2] · [启动][V3] | SQLite 有 pod、run、依赖边。pod 包只有声明。自动分解并调度 DAG 仅见于 README。[表结构][G2] · [pod 包][G13] · [文档][G1] | 主对话派发含幂等 request，插件计划已有 step、dependsOn、contextRefs、writePaths，任务工作台按 flow 解析执行环境。[派发][C6] · [计划 SDK][C16] · [工作台][C26] |
| 2　工作区与 worktree 隔离 | 可选共享或新 worktree。新树按父 checkout 的已提交 HEAD 选基线。本地 delegate 限父项目，远端 delegate 明确拒绝 worktree，可改走远端 thread launch。[本地边界][T2] · [基线][T3] · [创建][T4] · [远端边界][T5] | worker 可选择 current、新子树或新顶层树。创建时记 task/run 关系，底层调用普通或 sparse worktree。每个 worker 并非必定一棵新树。[placement][O2] · [current 实际解析][O22] · [Git 实现][O20] | 一个 workspace 可含多个 repo，各自从目标分支建同名工作分支的 worktree，放在 workspace 下的 repo 名目录。按仓恢复。[请求][V3] · [创建与恢复][V4] | 库函数从指定 base 建 `orca/<runID>`，归档先移动，再尝试 prune。未发现 run 命令接入。[worktree 函数][G5] · [命令注册][G8] | `task_spawn` 在已登记目录运行，同 cwd 可共享文件。侧栏已有可单独创建和登记的 Git worktree，spawn 契约没有“每次建树”字段。[SpawnArgs][C6] · [创建及登记][C9] |
| 3　上下文、压缩与交接 | 子任务发送 task 文本、空附件并记录来源。换 provider 的 handoff 另按 coverage、预算选历史，记录省略项目。两条路径的输入不同。[子任务发送][T6] · [handoff][T7] | 启动提示含任务、派发身份、基线漂移、求助和三句完结报告约定。协调会话移交会递增 generation、接管未读消息。未发现该路径自动生成跨引擎语义摘要。[启动提示][O3] · [交接事务][O5] | follow-up 可沿用原 session，Codex compact 会 fork 后请求引擎压缩。ACP 的恢复提示可嵌原始历史。MCP `get_execution.final_message` 在该实现中固定为空。[续接][V7] · [Codex][V8] · [ACP][V9] · [执行查询][V10] | LaunchRequest 有 Prompt、ContextFiles，DB 有路径与日志表。跨压缩恢复完整上下文仅见于 README，未发现调用链。[适配接口][G3] · [数据表][G2] · [文档][G1] | 子会话收任务文本和可选图片。回程文本、图像及证据引用有限额，已有结构化接力和有界摘录。[入参][C6] · [预算][C7] · [解析][C8] |
| 4　能力发现 | 按父项目配置、provider 状态、模型偏好和查询生成目录，包含选项、可运行模式、是否可派发与遗漏计数。[运行时目录][T8] | 按 provider 的用户/仓库目录区分技能来源。对端协议能力按 peer 身份及 runtime epoch 缓存。未发现按历史质量自动选 agent。[技能来源][O6] · [对端缓存][O7] | 提供 executor 的 profiles、能力枚举及安装/登录可用性查询。未发现项目技能的语义路由。[能力数据][V11] · [可用性查询][V12] · [能力类型][V27] | 有能力结构及按名 factory 注册表。未发现从业务命令可调用的具体执行适配器或探测器。[接口][G3] · [注册表][G4] · [命令][G8] | 已有按引擎过滤的工作区、24 项/4096 字节路由图，以及工作区和全局技能目录。按需完整能力卡属于 §2 草案。[路由][C10] · [禁用判定][C28] · [技能目录][C12] · [草案][C1] |
| 5　权限与审批 | 子 runtime/interaction mode 不许高于父级。显式请求目标不支持的模式会失败。provider 自定义模式另有约束。父界面可应答有效子审批。[模式约束][T9] · [审批 UI][T17] | 决策 gate 可阻塞任务，首个答案生效、重复同答幂等。gateResolveAccess 检查协调 run 与 gate 归属。此检查不足以证明只能由人回答。原生 worker 审批卡另有 UI。[gate][O8] · [访问检查][O9] · [审批卡][O16] | 审批服务以进程内待办、oneshot、响应类型检查和超时收敛。某个适配器是否提出审批取决于本轮模式。未发现待批对象在该服务跨重启恢复。[审批服务][V13] · [Claude 适配器][V26] | 有 constraints 的命令和超时配置表，约束包只有声明。未发现执行权限或人工审批门。[数据表][G2] · [约束包][G12] | 最后一次 launch 复核核对 run、目标、父子引擎禁用和成本待审。普通问题可由父会话答，权限和计划审批保留给人。[启动复核][C15] · [协作协议][C5] |
| 6　产物、diff 与验收 | 按仓库和回合检查点生成有字节预算的 diff。可用 authored paths 时过滤 pull/rebase 带入文件。未发现每项委派强制通过测试才结束。[路径过滤][T10] · [多仓 diff][T11] | 文件/行段批注可带所选原文，实际交付给 agent 后才标记已送。调查已做完但测试发现缺陷，协议仍可报 succeeded，问题写正文。[批注格式][O10] · [投递确认][O11] · [完成约定][O3] | 多仓 diff 流带 repo 前缀，缺 base 的仓可跳过。可启动独立 review，merge 按 repo。未发现全仓统一验收或原子合并。[diff][V14] · [review][V15] · [merge][V16] | 状态机有 Ready→Shipped，未发现 review/ship 命令、测试执行或 diff 队列。README 有描述。[转换表][G6] · [CLI][G8] · [文档][G1] | 回执已有 artifacts/evidence 的 path、version 和 acceptance，`hostVerified` 为 false。VESPERIX 对候选、自动化通过和用户采用已有不同口径。[回执解析][C8] · [项目状态][P2] |
| 7　失败、重试、取消与崩溃 | effect 有终止/退避重试。取消与恢复分属不同入口，更新后 continuation 有条件。原 provider 进程消失时 UI 禁止向旧审批答复。[重试][T12] · [取消][T14] · [恢复][T13] · [旧审批][T17] | 失败累计可熔断，stop 会处理 helpers。restart resume 先把 claim 持久化，避免重复自动续启。结算会校验仍是当前 attempt。[失败处理][O13] · [停止][O15] · [恢复][O14] · [结算][O12] | retry 可重置到旧消息。stop 先取消、等候再终止进程组。启动时将遗留 Running 收为 Failed 并尝试补录各仓 HEAD，未发现自动续跑。[重试][V7] · [停止][V17] · [遗留进程][V18] | 纯状态机支持 Blocked/Failed→Running、Kill。Killed 为终态。存储 UpdateStatus 单独按 id 更新，未发现二者接成执行器或崩溃恢复。[状态机][G6] · [写库][G7] · [runner][G9] | 宿主冷启动将活跃旧 run 标 unknown。唤醒关联 branch/request/run，协议要求先看旧回执。TTL 到期提示核查。[冷启动][C22] · [唤醒][C20] · [TTL][C6] |
| 8　多 agent 通信拓扑 | 父子委派之外，线程工具还有 read/send/wait，支持 queue/steer 等。已关联远端可启动子线程并带来源。[线程工具][T15] · [远端来源][T16] | 协调者、worker、子 worker 各有投递身份。read/delivered 状态分开。回报按 task 和 dispatch 配对，可识别迟到或重复。[层级][O4] · [邮箱][O21] · [归属][O12] | global 与 orchestrator MCP 暴露不同工具，后者能向别的 session 发 follow-up、得 execution id、查询状态，禁止在主管自身 session 运行。此链未发现 worker 主动推送完成摘要。[工具范围][V19] · [执行与查询][V10] | README 画出 MCP 驱动的编排拓扑。MCP 包只有说明，未发现消息路由实现。[文档][G1] · [MCP 包][G10] | 托管分支按直接主协关系派发、续接和唤醒。独立已存对话另有显式授权的通信协议。草案维持主对话居中。[协作协议][C5] · [谱系][C14] · [草案 §1](../../plans/2026-12-04-workspace-capability-domains.zh-CN.md#1-目标与非目标) |
| 9　人在回路与界面 | 父线程可显示子审批，按目标环境与 request id 投递决定，失效时引导转到子线程处置。[审批卡][T17] | worker 审批钉在聊天输入框上方，记录已答/过期回执。用户可返回对应 worker。代码批注可定向送回。[审批呈现][O16] · [批注发送][O11] | 行评把文件、行号、代码和意见拼入下一轮 prompt，发送成功才清除。切换 workspace 会清当前评论。[评论状态][V21] · [发送与排队][V22] | 未发现 watch/review TUI 实现。该包只有注释，公开 CLI 只核实到业务子命令 version。[TUI 包][G11] · [命令][G8] | 父聊天待办栏区分普通提问与审批，可转到发起者。项目已有人工视觉裁决和抽审链，未发现逐制品版本绑定的通用采用记录。[待办栏][C23] · [项目裁决][P2] · [回执字段][C8] |
| 10　成本与并发 | 用量区分上游报价、模型估价与未定价。工作流 named pool 跨服务器内各 run 限额，limit=1 可互斥。effect worker 槽超时可接新活，不能当作模型并发上限。[定价][T18] · [池][T19] · [槽位][T20] | coordinator loop 默认并发 4，以 dispatched 数计算空位。Codex 账价区分缓存输入，未知模型可返回空。未发现所有入口统一的金额硬上限。[默认值][O18] · [槽位][O17] · [估价][O19] | 能按能力显示上下文用量。多仓 setup 全部允许并行才走并发路径。有运行作业时 review 有准入检查，未发现跨 workspace 的通用金额或模型并发上限。[用量][V23] · [setup][V24] · [review 准入][V15] | 有 MaxContextTokens 元数据。未发现成本计量、运行并发调度或预算准入。[能力结构][G3] · [runner][G9] | 有缓存/当前上下文驱动的成本审批（有小上下文豁免），回传有累计字节预算。每个主会话 128 是保留分支上限，含已完成分支。不能拿它计算同时在跑多少模型。[成本][C24] · [豁免][C30] · [回程预算][C7] · [分支计数][C25] |

## 3. 五项借鉴建议，按对 CCGUI 的价值排序

成本为静态工程粗估，按单人熟悉相关模块计算，含相应回归用例。小约 2–4 个工程日，中约 1–2 工程周，高约 3–5 工程周。范围按每条描述的首个可用版本估计，多项复用同一持久化链路，不能直接相加。

| 优先级 | 建议与外部依据 | CCGUI 已有、应补和成本 | 首个可观察的验收条件 |
|---|---|---|---|
| **1** | **先让所有写者使用同一处预约。** 预约既要有所有者，也要有释放条件。Orca 把单次执行绑定 dispatch，能拒绝旧执行。T3 的具名池允许持有者暂停或结束时释放资源，可借鉴占用生命周期。[Orca 结算][O12] · [T3 持有与释放][T19] | §3.2–3.3、§5。插件已有路径重叠判定、顺序、未知运行的占用。把最小写入登记提前到后端，原子完成“查冲突＋登记”，仍由各入口决定提示、拒绝或排队。保留来源与省略语义。**中至高**，难在旧插件 claim 的迁移与冷启动。[插件排序][C19] · [路径语义][C18] · [收敛草案][C4] | 插件和主对话同时领取 `game/foo.gd` 时能看见彼此。父目录与子区声明同一文件也命中。两个只读任务可并行。停止、取消待审、重启遇 unknown 后不会凭空多出一名写者。[项目单写者][P1] · [本地恢复][C22] |
| **2** | **每次执行独立结算，分开记录执行结果、文件核验、业务采用。** Orca 拒绝 task/dispatch 不匹配和失活 attempt。其报告允许“调查完成且测试发现错误”。Vibe Kanban 的独立 review 也有自己的 execution。[Orca 结算][O12] · [完成定义][O3] · [独立 review][V15] | §3.4、§4.1–4.2。直接复用父唤醒已有的 branch/request/run 身份与持久化回执，核验只追加到对应运行。项目插件记录谁采用了哪个版本。锁定文件哈希无法替人批准视觉结果。**中**。[唤醒身份][C20] · [重启与旧身份][C21] · [现有回执][C8] · [采用定义][P2] | A 轮超时、B 轮接手，随后 A 的核验完成，只更新 A。父对话读过 A 的 pending 回执后可查最终结论。即使自动检查通过，候选图仍要等用户采用。[草案的 pending][C2] · [项目裁决][P2] |
| **3** | **把核验过的产物引用做成下一棒能直接消费的输入。** T3 的 diff 锁在仓库/回合和两端 checkpoint，Orca 对批注记录实际送达。借鉴可寻址版本和清楚的传递结果。跨区资产哈希是针对 VESPERIX 提出的设计。[T3 版本范围][T10] · [Orca 送达][O11] | §4.1–4.3。已有 `path/version` 和手写事实锚。定义回执 → inputs 的确定转换，携带工作区、相对路径、可验证的内容版本。弱证据显式分级。优先对被引用的小文件按需强核验。**中**。对大视频的快照或内容库另估。[现有回执][C8] · [输入草案][C3] · [六栏规则][P1] | 图片区产出封面 v1 后同名文件被覆盖，宣传片区按已采用的 v1 派发时能识别变更。仅有大小/mtime 的大文件不会收到“内容相同”的结论。[输入草案][C3] · [项目交付状态][P2] |
| **4** | **代码并写时可选独立 worktree，保留共享区的归属不确定。** T3 从父 checkout 的 commit 建树。Orca 允许 current 或新树。Vibe 按仓建树，发生部分失败时逐仓补偿。这为代码 diff 划出可解释的基线。[T3 基线][T3] · [Orca placement][O2] · [Vibe 补偿][V4] | §3.4。CCGUI 已有创建、取消、登记失败后的恢复路径。首版直接使用已登记 worktree，把逻辑负责区、执行路径和基线 commit 写入回执。自动创建/回收、多仓联动延后。**已登记树接入为中**。自动管理多个仓库为高。[本地创建][C9] · [派发入参][C6] | 两个 agent 在同仓不同树编辑同名文件，各自可看本树 diff。共享目录里用户同时改动时仍显示归属不确定。另一棵树中找不到的脏输入，不会被当成已继承。[T3 基线][T3] · [核验草案][C2] |
| **5** | **能力发现给出来源、适用引擎和可用性。** T3 分别返回项目启用情况、支持模式、能否派活。Orca 按 provider 记录技能来源，对端能力缓存可辨识新的 runtime epoch。[T3 目录][T8] · [Orca 技能来源][O6] · [缓存][O7] | §2.1–2.3。保留简短路由图，详情按需拉取。先交付无写作用的目录扫描。将“登记了某技能/MCP”与“当前引擎已证可用”分列，权限仍由启动复核裁定。**小至中**，不主动启动 MCP 做健康探测。[路由预算][C10] · [技能目录][C12] · [启动复核][C15] | 两个引擎查询同一工作区，禁用的一侧得到与不存在相同的结果。另一侧可看技能出处和资料缺失。一次详情查询不会安装技能，也不会替用户申请渠道授权。[草案][C1] · [目录同步副作用][C13] |

## 4. 不建议照搬的做法与已知失败模式

- **避免把一部分仓库的成功显示成全覆盖。** Vibe Kanban 先写 workspace 记录，再建各仓 worktree。第二仓失败会清理已创建的树，但清理错误只进日志。冷启动逐仓补建，首错返回。看 diff 时无法解析 base 的仓也可能被略过，review 的 `get_fork_point` 只收成功项。CCGUI 核验宜返回“预计几项、核到几项、哪项缺证”。失败的仓或资产不能靠一张总绿勾掩盖。[登记][V6] · [建树与补建][V4] · [清理失败][V5] · [diff 流][V14] · [review 上下文][V15]
- **保留失联的不确定性。** Vibe 的 exit monitor 有一个具体分支：执行器的退出信号通道关闭时，选中的该分支会合成成功退出状态。正常进程退出和其他错误另行处理。Orca 把 resume claim 先持久化，CCGUI 目前冷启动保留 unknown。CCGUI 可借鉴后两者。没有完成证据的模型任务、文件核验和人工审批都不应自动判成功。这里描述的是静态分支，未断言线上发生率。[Vibe 信号处理][V25] · [Orca 恢复][O14] · [CCGUI 冷启动][C22]
- **保留已提交代码与共享素材各自的交付习惯。** worktree 从 Git commit 建立，不能保证携入未提交和忽略的素材、引擎本地配置或项目记忆。Vibe 有成功/清理后尝试逐仓提交、任一仓提交就返回 true 的逻辑。VESPERIX 明定协作会话不提交，检查点由主对话记录。给所有视觉、音频任务自动建树或自动提交会改变项目所有权。[T3 基线][T3] · [Vibe 提交触发][V25] · [适用任务][V29] · [逐仓结果][V28] · [VESPERIX 检查点][P2]
- **审批、设计决策、发布采用要有各自的授权人。** Orca 的 decision gate 以条件更新确保第一份答案生效。所查 RPC 允许协调 run 下处理归属正确的 gate，仅凭这个 gate 无法证明人批准过原生权限。Vibe 的 scope 检查在配置 scoped workspace 时才会拦其他 workspace。CCGUI 应继续在每次实际操作处校验主体和目录，避免从工具可见或按钮状态推导授权。[gate][O8] · [RPC 访问][O9] · [Vibe scope][V20] · [CCGUI 最终复核][C15]
- **不要把接口、回执字段或读到的数字当作已交付功能。** Orca CLI 的 README 列出重试 killed run、watch 和 ship。默认分支的本地状态机将 Killed 设为终态，CLI 的业务子命令只找到 version，未发现重新创建 attempt 的生产实现。Vibe 的执行查询有 final_message 字段但返回 None。T3 的默认 4 个 effect 槽在等待超时后可领取其他工作，无法据此给用户一个“最多 4 个模型同时运行”的承诺。[Orca README][G1] · [状态机][G6] · [CLI 命令][G8] · [Vibe 查询][V10] · [T3 槽位][T20]

## 5. 对规划草案的具体修订意见

### §2　先保证发现是只读的，再讨论摘要长度

草案引用的 `slash_commands::skills_dirs` 在列目录之前会调用 `sync_self_update_skill_for_workspace`，且随后收集全局及插件目录。在符合条件的 CCGUI 源工作区，该函数会尝试安装/同步技能。新的只读描述工具应复用解析和规范化逻辑，单独枚举工作区来源，并用“调用前后目录不变”的夹具验证。仅见 `.mcp.json` 的服务名时可显示“已声明”。没有该引擎可用性证据时标“未探测”。首批卡片度量是否帮助选对 game/images/audio，暂缓对所有工具做实时探活或能力排名。草案写“超预算不丢成员”，而当前地图在成员自身已超预算时会省去部分成员并提示按需查询。可兑现的保证是摘要不会挤掉原本放得下的成员。[现有发现入口][C12] · [同步实现][C13] · [现有成员截断][C31] · [能力卡草案][C1] · [T3 的可派发性][T8]

### §3　先决定资源和写者，再评价差异

**入口对“省略”已有不同承诺。** 插件提交契约把省略当作潜在整区写入并串行，现有归一化还会把省略和 `"."` 都变为 null，而且接受仍在根内的绝对路径。草案让托管任务省略时跳过冲突检查，并计划拒绝绝对路径。若把两者直接压成同一个空值，前者可能失去保护，后者可能无故阻塞。登记时保留原始声明种类和入口策略，拆开“可以归责的声明范围”与“调度时按多大范围防冲突”。插件保留现有输入兼容。对托管旧调用给出未声明标记。项目选 reject 后，应说明对未声明任务是否仍提供单写者保证。测试覆盖省略、`[]`、`["."]`、同根绝对路径、两个入口同时预约。[草案 §3.2–3.3][C2] · [提交契约][C17] · [归一化][C18] · [实际排序][C19]

**深度的“目标项目”未必唯一。** VESPERIX 的 `research/ego-colab` 还属于独立项目。CCGUI 路由代码也会保留多个匹配项目。建议明确整个委派链已经生效的上限，以及目标命中多个项目时如何取值。一个可测的保守选择是取沿链已生效上限、各匹配目标上限和全局上限的最小值，根对话深度为零。用跨项目绕行、同一目录属两项目和合法第二层前置任务做验收。深度只控制层数。若实测是同时占用太多付费 worker，单设深度不足以解决。优先沿用现有成本审批，需要时再按实际执行资源设池。[多项目路由][C11] · [实际双重登记][P3] · [允许的两层情形][P1] · [当前谱系约束][C14] · [T3 工作流池][T19]

**Git 基线证明变化，不能单靠它证明作者。** 运行期间有用户手改，或者其他任务在核验前已经结束，终态只查“还有谁在运行”就会漏掉竞争写者。独立 worktree 应以 checkout 根和基线 commit 归组。同仓不同 worktree 的同名文件没有共享工作目录，仍可能在后续合并时冲突。共享目录需保留运行区间内的写者记录。外部作者无法排除时，用“观察到范围外变化，归属未证”。给索引与工作树内容分别取证，覆盖暂存后又修改、只改索引、重命名和忽略资产。默认先验证声明范围，不为只读派发强制扫描整个 Godot 仓。[基线草案][C2] · [本地 Git 状态细分][C29] · [T3 按仓/回合筛选及降级][T10] · [Orca 可选建树][O2]

### §4　补全交接契约，允许结果部分可核验

草案说上一棒的引用可“原样”用作 inputs，但回执允许 `kind/version/verified`，inputs 只描述 `workspace?/path/sha256?`。应定一个规范的转换：下游固定的是哪个文件、哪个生产 run、哪种内容凭据。核验元数据放回执，派发器只传输入契约认可的字段。若派发者明确固定了 SHA，预约后至启动前再发现不一致，单纯提示仍会让子任务消费另一个版本。建议固定输入走“返回过期，重新选版或读取仍可用的旧版”，只读参考资料可按现有设计提示漂移。对于草案阈值以上的文件，大小和 mtime 只能标记元数据匹配。哈希也只证明内容身份，无法证明事实锚所说的合同节号正确。[草案 §4.1–4.3][C3] · [当前解析][C8] · [执行区核锚要求][P1] · [T3 的明确版本范围][T10]

核验引用时，应按规范化后的真实路径核对最具体的工作区归属。同一仓库的父区引用不能绕过被禁的嵌套区。预约、启动及回执读取时各按实际参与者重新过滤，既防暴露被禁路径，也允许权限撤销后已有回执继续提供遮蔽状态。把“内容匹配、仅元数据、缺失、无法核验、等待核验”分开显示。核验超时允许唤醒，晚到结果只更新原 run。批量哈希用总时间/字节预算，在后台做。回程保留摘要和可再查的结果标识，避免大量路径挤掉失败原因。[路径归属][C27] · [禁用引擎][C28] · [最终复核][C15] · [当前回程预算][C7] · [漏仓反例][V14]

### §5　登记应前移，工作台是否跨区可以后定

§3 已要查插件 claim，§5 才考虑唯一后端登记。两个独立进程或入口“先读后各自写”会同时预约成功，即使双方都实现了冲突提示。把原子预约与释放作为 §3 的最小共享能力。三类入口继续各管谁能发起、谁被唤醒、发生失败后如何续接。工作台目前按 flow 解析单一执行环境，插件插槽任务与主协分支的父身份也不同。待一次实际的“素材候选 → 用户采用 → 宣传片引用”接力确有重复编排成本，再决定是否引入非对话父身份、节点级 workspace 或通用 DAG。[当前插件登记][C19] · [工作台选择][C26] · [草案 §5][C4] · [Vibe 区分全局和局部入口][V19] · [项目采用口径][P2]

**建议的最短验证链。** 两个入口争同一份封面 → 一次合法占用 → 生产者交 v1 → 用户采用 v1 → 同路径内容换成 v2 → 下游按 v1 派发时识别过期 → 此时旧 run 的核验迟到，当前采用记录仍指向 v1。另做一条代码支线，在两棵已登记 worktree 改同名文件，验证不会产生共享目录冲突或串回执。两条均可用小型夹具，无需先实现任务工作台或通用资产仓库。[项目单写者和核锚][P1] · [采用规则][P2] · [现有 run 关联][C20] · [本地 worktree][C9]

## 6. 不确定项与证据边界

1. 原用户所指 Orca 缺少唯一标识。报告中的桌面端、其 fork、同名 Go CLI 已分别给出可区分的线索。Go 样本结论仅限固定的默认分支，不排除其他分支、发行包或以后版本不同。[桌面固定快照](https://github.com/stablyai/orca/tree/60f0d45851bd1ec1c630dc151082478f205988b6) · [Go 默认分支快照](https://github.com/orca-cli/orca/tree/5beeefcb57555962bb93facc54b5f82484731802)
2. 本次没有实测 Godot 的 `git status` 耗时、音视频哈希吞吐、恢复时延、实际计费或 UI 可用性。草案中的 2,000 条、10 秒、256 MiB 应先视为拟议阈值。在真实工作区测冷/热缓存以及预算耗尽分支后，才能决定默认值。成本估算也未计入提供商故障或用户视觉裁决耗时。[草案阈值][C2] · [大文件策略][C3] · [T3 定价来源][T18]
3. 未发现这些项目有一套同时核验 Git、非 Git 视觉资产和 `memory://` 记录、并证明用户已采用的通用协议。镜像、provider 自身权限与远程托管服务也可能有额外实现。这里对“未发现”的边界是表中链接的宿主实现。VESPERIX 的视觉决策词和记忆核验仍应由实际负责者解释。[Orca 完结协议][O3] · [Vibe 执行查询][V10] · [CCGUI 引用草案][C3] · [项目状态][P2]

### 附录　实读工作树指纹

以下为本地文件 SHA-256 前 12 位，按实读字节计算，包含换行符。可据此辨别后续修订。矩阵中每个外部源码链接均含仓库、完整提交、路径和行段。

| 本地文件 | SHA-256 前缀 |
|---|---|
| [docs/plans/2026-12-04-workspace-capability-domains.zh-CN.md][C4] | `af1fd00a7112` |
| [src-tauri/resources/skills/ccgui-collab/SKILL.md][C5] | `0d2dae9f512f` |
| [src-tauri/src/leader.rs][C25] | `a7ac44e439c0` |
| [src-tauri/src/leader/return_budget.rs][C8] | `252ee055e660` |
| [src-tauri/src/git_worktree.rs][C9] | `d9ecb447e2ab` |
| [src-tauri/src/workspace_projects.rs][C31] | `d09d0b80b226` |
| [src-tauri/src/slash_commands.rs][C12] | `4909cb212c8b` |
| [src-tauri/src/creator_skill.rs][C13] | `ac17fd6a12a6` |
| [src-tauri/src/task_workspace_access.rs][C15] | `f3cf805307f8` |
| [packages/plugin-sdk/src/tasks.ts][C17] | `ce65b7646284` |
| [src/features/plugins/runtime/task-paths.ts][C18] | `034dd645b946` |
| [src/features/plugins/runtime/task-bridge.ts][C19] | `9d17620b59b1` |
| [src-tauri/src/leader/parent_wakeup.rs][C21] | `53cea3c1b914` |
| [src/features/leader/components/ChildPendingQuestionsBar.tsx][C23] | `be3c53468687` |
| [src-tauri/src/leader/cost_approval.rs][C30] | `ae54a0d47497` |
| [src/features/mission/runtime.ts][C26] | `f1194abd2a4f` |
| [src-tauri/src/collaboration_policy.rs][C27] | `add5dc852368` |
| [src-tauri/src/workspace_engine_access.rs][C28] | `ac9e3ccba294` |
| [src-tauri/src/git.rs][C29] | `821d51252786` |
| [VESPERIX/.agents/workspace-routing.md][P3] | `e934aacf865b` |

[T1]: https://github.com/pingdotgg/t3code/blob/bf0694e4c49b0f26632f40acb00f13d2e3465256/apps/server/src/mcp/OrchestratorMcpService.ts#L3174-L3200
[T2]: https://github.com/pingdotgg/t3code/blob/bf0694e4c49b0f26632f40acb00f13d2e3465256/apps/server/src/mcp/OrchestratorMcpService.ts#L3056-L3065
[T3]: https://github.com/pingdotgg/t3code/blob/bf0694e4c49b0f26632f40acb00f13d2e3465256/apps/server/src/mcp/OrchestratorMcpService.ts#L3130-L3172
[T4]: https://github.com/pingdotgg/t3code/blob/bf0694e4c49b0f26632f40acb00f13d2e3465256/apps/server/src/orchestration-v2/ThreadLaunchService.ts#L900-L912
[T5]: https://github.com/pingdotgg/t3code/blob/bf0694e4c49b0f26632f40acb00f13d2e3465256/apps/server/src/peer/RemoteDelegation.ts#L291-L308
[T6]: https://github.com/pingdotgg/t3code/blob/bf0694e4c49b0f26632f40acb00f13d2e3465256/apps/server/src/orchestration-v2/Orchestrator.ts#L10676-L10729
[T7]: https://github.com/pingdotgg/t3code/blob/bf0694e4c49b0f26632f40acb00f13d2e3465256/apps/server/src/orchestration-v2/ContextHandoffService.ts#L551-L591
[T8]: https://github.com/pingdotgg/t3code/blob/bf0694e4c49b0f26632f40acb00f13d2e3465256/apps/server/src/mcp/OrchestratorMcpService.ts#L2950-L3025
[T9]: https://github.com/pingdotgg/t3code/blob/bf0694e4c49b0f26632f40acb00f13d2e3465256/apps/server/src/mcp/delegatedTaskModes.ts#L39-L126
[T10]: https://github.com/pingdotgg/t3code/blob/bf0694e4c49b0f26632f40acb00f13d2e3465256/apps/server/src/checkpointing/CheckpointDiffQuery.ts#L96-L188
[T11]: https://github.com/pingdotgg/t3code/blob/bf0694e4c49b0f26632f40acb00f13d2e3465256/apps/server/src/checkpointing/CheckpointDiffQuery.ts#L203-L248
[T12]: https://github.com/pingdotgg/t3code/blob/bf0694e4c49b0f26632f40acb00f13d2e3465256/apps/server/src/orchestration-v2/EffectWorker.ts#L1021-L1037
[T13]: https://github.com/pingdotgg/t3code/blob/bf0694e4c49b0f26632f40acb00f13d2e3465256/apps/server/src/orchestration-v2/ProviderRuntimeRecoveryService.ts#L1115-L1149
[T14]: https://github.com/pingdotgg/t3code/blob/bf0694e4c49b0f26632f40acb00f13d2e3465256/apps/server/src/mcp/OrchestratorMcpService.ts#L3272-L3347
[T15]: https://github.com/pingdotgg/t3code/blob/bf0694e4c49b0f26632f40acb00f13d2e3465256/apps/server/src/mcp/toolkits/orchestrator/tools.ts#L257-L314
[T16]: https://github.com/pingdotgg/t3code/blob/bf0694e4c49b0f26632f40acb00f13d2e3465256/apps/server/src/peer/RemoteDelegation.ts#L357-L386
[T17]: https://github.com/pingdotgg/t3code/blob/bf0694e4c49b0f26632f40acb00f13d2e3465256/apps/web/src/components/chat/ChildThreadApprovals.tsx#L21-L84
[T18]: https://github.com/pingdotgg/t3code/blob/bf0694e4c49b0f26632f40acb00f13d2e3465256/apps/server/src/usage/usagePricing.ts#L375-L415
[T19]: https://github.com/pingdotgg/t3code/blob/bf0694e4c49b0f26632f40acb00f13d2e3465256/apps/server/src/workflows/workflow.ts#L695-L764
[T20]: https://github.com/pingdotgg/t3code/blob/bf0694e4c49b0f26632f40acb00f13d2e3465256/apps/server/src/orchestration-v2/EffectWorker.ts#L1093-L1099
[T21]: https://github.com/pingdotgg/t3code/blob/bf0694e4c49b0f26632f40acb00f13d2e3465256/apps/server/src/workflows/workflow.ts#L273-L350
[O1]: https://github.com/stablyai/orca/blob/60f0d45851bd1ec1c630dc151082478f205988b6/src/main/runtime/orchestration/db/tasks/task-store.ts#L32-L87
[O2]: https://github.com/stablyai/orca/blob/60f0d45851bd1ec1c630dc151082478f205988b6/src/main/runtime/rpc/methods/orchestration/worker/start/placement/worker-worktree-creation.ts#L119-L203
[O3]: https://github.com/stablyai/orca/blob/60f0d45851bd1ec1c630dc151082478f205988b6/src/main/runtime/orchestration/workers/launch/worker-dispatch-preamble.ts#L128-L163
[O4]: https://github.com/stablyai/orca/blob/60f0d45851bd1ec1c630dc151082478f205988b6/src/main/runtime/orchestration/workers/launch/worker-dispatch-preamble.ts#L230-L269
[O5]: https://github.com/stablyai/orca/blob/60f0d45851bd1ec1c630dc151082478f205988b6/src/main/runtime/orchestration/db/runs/run-coordinator-handover.ts#L9-L69
[O6]: https://github.com/stablyai/orca/blob/60f0d45851bd1ec1c630dc151082478f205988b6/src/main/skills/discovery/skill-discovery-sources.ts#L46-L117
[O7]: https://github.com/stablyai/orca/blob/60f0d45851bd1ec1c630dc151082478f205988b6/src/main/runtime/orchestration/federation/orchestration-peer-capability-cache.ts#L116-L151
[O8]: https://github.com/stablyai/orca/blob/60f0d45851bd1ec1c630dc151082478f205988b6/src/main/runtime/orchestration/db/decision-gates/decision-gate-store.ts#L73-L136
[O9]: https://github.com/stablyai/orca/blob/60f0d45851bd1ec1c630dc151082478f205988b6/src/main/runtime/rpc/methods/orchestration/access/run-access-rules.ts#L222-L235
[O10]: https://github.com/stablyai/orca/blob/60f0d45851bd1ec1c630dc151082478f205988b6/src/shared/file-review/diff-comments-format.ts#L6-L40
[O11]: https://github.com/stablyai/orca/blob/60f0d45851bd1ec1c630dc151082478f205988b6/src/renderer/src/components/editor/review-note-delivery/NotesSendMenu.tsx#L165-L212
[O12]: https://github.com/stablyai/orca/blob/60f0d45851bd1ec1c630dc151082478f205988b6/src/main/runtime/orchestration/db/dispatch-context/worker-report-settlement.ts#L85-L178
[O13]: https://github.com/stablyai/orca/blob/60f0d45851bd1ec1c630dc151082478f205988b6/src/main/runtime/orchestration/db/dispatch-context/dispatch-completion.ts#L110-L198
[O14]: https://github.com/stablyai/orca/blob/60f0d45851bd1ec1c630dc151082478f205988b6/src/main/runtime/orchestration/db/worker-dispatch/worker-restart-resume.ts#L28-L61
[O15]: https://github.com/stablyai/orca/blob/60f0d45851bd1ec1c630dc151082478f205988b6/src/main/runtime/rpc/methods/orchestration/worker/worker-stop.ts#L26-L76
[O16]: https://github.com/stablyai/orca/blob/60f0d45851bd1ec1c630dc151082478f205988b6/src/renderer/src/components/native-chat/worker-approvals/NativeChatWorkerApprovals.tsx#L47-L102
[O17]: https://github.com/stablyai/orca/blob/60f0d45851bd1ec1c630dc151082478f205988b6/src/main/runtime/orchestration/coordinator/coordinator.ts#L231-L270
[O18]: https://github.com/stablyai/orca/blob/60f0d45851bd1ec1c630dc151082478f205988b6/src/main/runtime/orchestration/coordinator/coordinator.ts#L20-L58
[O19]: https://github.com/stablyai/orca/blob/60f0d45851bd1ec1c630dc151082478f205988b6/src/main/codex-usage/codex-usage-cost-estimate.ts#L12-L48
[O20]: https://github.com/stablyai/orca/blob/60f0d45851bd1ec1c630dc151082478f205988b6/src/main/runtime/workspaces/creation/runtime-local-git-worktree-create.ts#L171-L196
[O21]: https://github.com/stablyai/orca/blob/60f0d45851bd1ec1c630dc151082478f205988b6/src/main/runtime/orchestration/db/messages/message-inbox.ts#L169-L224
[V1]: https://github.com/BloopAI/vibe-kanban/blob/85f224ca8c2b5789f9f0c3a0e0478407a143dad7/crates/mcp/src/task_server/tools/remote_issues.rs#L260-L311
[V2]: https://github.com/BloopAI/vibe-kanban/blob/85f224ca8c2b5789f9f0c3a0e0478407a143dad7/crates/mcp/src/task_server/tools/issue_relationships.rs#L42-L70
[V3]: https://github.com/BloopAI/vibe-kanban/blob/85f224ca8c2b5789f9f0c3a0e0478407a143dad7/crates/mcp/src/task_server/tools/task_attempts.rs#L179-L205
[V4]: https://github.com/BloopAI/vibe-kanban/blob/85f224ca8c2b5789f9f0c3a0e0478407a143dad7/crates/workspace-manager/src/workspace_manager.rs#L292-L424
[V5]: https://github.com/BloopAI/vibe-kanban/blob/85f224ca8c2b5789f9f0c3a0e0478407a143dad7/crates/workspace-manager/src/workspace_manager.rs#L521-L535
[V6]: https://github.com/BloopAI/vibe-kanban/blob/85f224ca8c2b5789f9f0c3a0e0478407a143dad7/crates/server/src/routes/workspaces/create.rs#L217-L247
[V7]: https://github.com/BloopAI/vibe-kanban/blob/85f224ca8c2b5789f9f0c3a0e0478407a143dad7/crates/server/src/routes/sessions/mod.rs#L169-L207
[V8]: https://github.com/BloopAI/vibe-kanban/blob/85f224ca8c2b5789f9f0c3a0e0478407a143dad7/crates/executors/src/executors/codex/slash_commands.rs#L154-L172
[V9]: https://github.com/BloopAI/vibe-kanban/blob/85f224ca8c2b5789f9f0c3a0e0478407a143dad7/crates/executors/src/executors/acp/session.rs#L175-L193
[V10]: https://github.com/BloopAI/vibe-kanban/blob/85f224ca8c2b5789f9f0c3a0e0478407a143dad7/crates/mcp/src/task_server/tools/sessions.rs#L255-L355
[V11]: https://github.com/BloopAI/vibe-kanban/blob/85f224ca8c2b5789f9f0c3a0e0478407a143dad7/crates/server/src/routes/config.rs#L156-L173
[V12]: https://github.com/BloopAI/vibe-kanban/blob/85f224ca8c2b5789f9f0c3a0e0478407a143dad7/crates/server/src/routes/config.rs#L550-L562
[V13]: https://github.com/BloopAI/vibe-kanban/blob/85f224ca8c2b5789f9f0c3a0e0478407a143dad7/crates/services/src/services/approvals.rs#L86-L212
[V14]: https://github.com/BloopAI/vibe-kanban/blob/85f224ca8c2b5789f9f0c3a0e0478407a143dad7/crates/local-deployment/src/container.rs#L1468-L1540
[V15]: https://github.com/BloopAI/vibe-kanban/blob/85f224ca8c2b5789f9f0c3a0e0478407a143dad7/crates/server/src/routes/sessions/review.rs#L43-L124
[V16]: https://github.com/BloopAI/vibe-kanban/blob/85f224ca8c2b5789f9f0c3a0e0478407a143dad7/crates/server/src/routes/workspaces/git.rs#L179-L241
[V17]: https://github.com/BloopAI/vibe-kanban/blob/85f224ca8c2b5789f9f0c3a0e0478407a143dad7/crates/local-deployment/src/container.rs#L1394-L1465
[V18]: https://github.com/BloopAI/vibe-kanban/blob/85f224ca8c2b5789f9f0c3a0e0478407a143dad7/crates/services/src/services/container.rs#L273-L325
[V19]: https://github.com/BloopAI/vibe-kanban/blob/85f224ca8c2b5789f9f0c3a0e0478407a143dad7/crates/mcp/src/task_server/tools/mod.rs#L49-L70
[V20]: https://github.com/BloopAI/vibe-kanban/blob/85f224ca8c2b5789f9f0c3a0e0478407a143dad7/crates/mcp/src/task_server/tools/mod.rs#L175-L201
[V21]: https://github.com/BloopAI/vibe-kanban/blob/85f224ca8c2b5789f9f0c3a0e0478407a143dad7/packages/web-core/src/shared/hooks/ReviewProvider.tsx#L19-L87
[V22]: https://github.com/BloopAI/vibe-kanban/blob/85f224ca8c2b5789f9f0c3a0e0478407a143dad7/packages/web-core/src/features/workspace-chat/ui/SessionChatBoxContainer.tsx#L493-L568
[V23]: https://github.com/BloopAI/vibe-kanban/blob/85f224ca8c2b5789f9f0c3a0e0478407a143dad7/packages/web-core/src/features/workspace-chat/ui/SessionChatBoxContainer.tsx#L458-L470
[V24]: https://github.com/BloopAI/vibe-kanban/blob/85f224ca8c2b5789f9f0c3a0e0478407a143dad7/crates/services/src/services/container.rs#L1104-L1157
[V25]: https://github.com/BloopAI/vibe-kanban/blob/85f224ca8c2b5789f9f0c3a0e0478407a143dad7/crates/local-deployment/src/container.rs#L517-L574
[G1]: https://github.com/orca-cli/orca/blob/5beeefcb57555962bb93facc54b5f82484731802/README.md#L59-L105
[G2]: https://github.com/orca-cli/orca/blob/5beeefcb57555962bb93facc54b5f82484731802/internal/store/migrations/0001_init.sql#L13-L83
[G3]: https://github.com/orca-cli/orca/blob/5beeefcb57555962bb93facc54b5f82484731802/internal/adapter/adapter.go#L5-L41
[G4]: https://github.com/orca-cli/orca/blob/5beeefcb57555962bb93facc54b5f82484731802/internal/adapter/registry.go#L19-L55
[G5]: https://github.com/orca-cli/orca/blob/5beeefcb57555962bb93facc54b5f82484731802/internal/worktree/worktree.go#L49-L113
[G6]: https://github.com/orca-cli/orca/blob/5beeefcb57555962bb93facc54b5f82484731802/internal/state/transition.go#L11-L53
[G7]: https://github.com/orca-cli/orca/blob/5beeefcb57555962bb93facc54b5f82484731802/internal/store/runs.go#L106-L125
[G8]: https://github.com/orca-cli/orca/blob/5beeefcb57555962bb93facc54b5f82484731802/internal/cli/version.go#L17-L27
[G9]: https://github.com/orca-cli/orca/blob/5beeefcb57555962bb93facc54b5f82484731802/internal/runner/doc.go#L1-L4
[G10]: https://github.com/orca-cli/orca/blob/5beeefcb57555962bb93facc54b5f82484731802/internal/mcp/doc.go#L1-L4
[G11]: https://github.com/orca-cli/orca/blob/5beeefcb57555962bb93facc54b5f82484731802/internal/tui/doc.go#L1-L4
[G12]: https://github.com/orca-cli/orca/blob/5beeefcb57555962bb93facc54b5f82484731802/internal/constraint/doc.go#L1-L4
[G13]: https://github.com/orca-cli/orca/blob/5beeefcb57555962bb93facc54b5f82484731802/internal/pod/doc.go#L1-L4
[G14]: https://github.com/orca-cli/orca/blob/5beeefcb57555962bb93facc54b5f82484731802/internal/cli/root.go#L9-L21
[C1]: ../../../docs/plans/2026-12-04-workspace-capability-domains.zh-CN.md#L43-L78
[C2]: ../../../docs/plans/2026-12-04-workspace-capability-domains.zh-CN.md#L80-L123
[C3]: ../../../docs/plans/2026-12-04-workspace-capability-domains.zh-CN.md#L125-L151
[C4]: ../../../docs/plans/2026-12-04-workspace-capability-domains.zh-CN.md#L153-L176
[C5]: ../../../src-tauri/resources/skills/ccgui-collab/SKILL.md#L54-L67
[C6]: ../../../src-tauri/src/leader.rs#L192-L225
[C7]: ../../../src-tauri/src/leader/return_budget.rs#L6-L32
[C8]: ../../../src-tauri/src/leader/return_budget.rs#L123-L170
[C9]: ../../../src-tauri/src/git_worktree.rs#L686-L767
[C10]: ../../../src-tauri/src/workspace_projects.rs#L459-L482
[C11]: ../../../src-tauri/src/workspace_projects.rs#L623-L647
[C12]: ../../../src-tauri/src/slash_commands.rs#L412-L455
[C13]: ../../../src-tauri/src/creator_skill.rs#L387-L397
[C14]: ../../../src-tauri/src/leader.rs#L2395-L2437
[C15]: ../../../src-tauri/src/task_workspace_access.rs#L19-L77
[C16]: ../../../packages/plugin-sdk/src/tasks.ts#L141-L152
[C17]: ../../../packages/plugin-sdk/src/tasks.ts#L184-L205
[C18]: ../../../src/features/plugins/runtime/task-paths.ts#L24-L74
[C19]: ../../../src/features/plugins/runtime/task-bridge.ts#L775-L809
[C20]: ../../../src-tauri/src/leader/parent_wakeup.rs#L166-L227
[C21]: ../../../src-tauri/src/leader/parent_wakeup.rs#L308-L346
[C22]: ../../../src-tauri/src/leader.rs#L1447-L1473
[C23]: ../../../src/features/leader/components/ChildPendingQuestionsBar.tsx#L39-L81
[C24]: ../../../src-tauri/src/leader/cost_approval.rs#L22-L89
[C25]: ../../../src-tauri/src/leader.rs#L1745-L1759
[C26]: ../../../src/features/mission/runtime.ts#L146-L190
[C27]: ../../../src-tauri/src/collaboration_policy.rs#L163-L207
[C28]: ../../../src-tauri/src/workspace_engine_access.rs#L429-L472
[C29]: ../../../src-tauri/src/git.rs#L454-L491
[C30]: ../../../src-tauri/src/leader/cost_approval.rs#L565-L591
[P1]: ../../../../../u2dProject/u6project/VESPERIX-refactor-plan/.agents/workspace-routing.md#L28-L46
[P2]: ../../../../../u2dProject/u6project/VESPERIX-refactor-plan/.agents/workspace-routing.md#L48-L75
[P3]: ../../../../../u2dProject/u6project/VESPERIX-refactor-plan/.agents/workspace-routing.md#L7-L26
[V26]: https://github.com/BloopAI/vibe-kanban/blob/85f224ca8c2b5789f9f0c3a0e0478407a143dad7/crates/executors/src/executors/claude.rs#L156-L171
[V27]: https://github.com/BloopAI/vibe-kanban/blob/85f224ca8c2b5789f9f0c3a0e0478407a143dad7/crates/executors/src/executors/mod.rs#L265-L312
[V28]: https://github.com/BloopAI/vibe-kanban/blob/85f224ca8c2b5789f9f0c3a0e0478407a143dad7/crates/local-deployment/src/container.rs#L449-L475
[O22]: https://github.com/stablyai/orca/blob/60f0d45851bd1ec1c630dc151082478f205988b6/src/main/runtime/rpc/methods/orchestration/worker/start/local-worker-start.ts#L83-L105
[C31]: ../../../src-tauri/src/workspace_projects.rs#L702-L742
[V29]: https://github.com/BloopAI/vibe-kanban/blob/85f224ca8c2b5789f9f0c3a0e0478407a143dad7/crates/local-deployment/src/container.rs#L1543-L1567
