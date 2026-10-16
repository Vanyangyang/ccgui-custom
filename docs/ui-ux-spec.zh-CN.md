# CC GUI 界面与交互规范（UI/UX Spec）

> **版本**：v0.92（随实现增量维护）
> **适用范围**：`src/styles`、`src/components`、`src/features` 中所有用户可见的界面与交互
> **关联代码**：`src/styles/theme.css`（设计 token）、`src/styles/typography.css`（文本样式）、`src/components/base/*`（基础组件）、`src/i18n/{zh,en}.ts`（文案）

这是本项目界面与交互的**唯一约定来源**。凡是"两个地方长得不一样、动得不一样"的问题，先在这里定一条规则，再改代码；代码里出现的做法如果值得复用，就回写成规则。

文档只写**已经落地、能指到代码**的规则；暂时做不到的放进 [§8 待收敛](#8-待收敛)，不假装成立。

---

## 目录

1. [维护约定](#1-维护约定)
2. [设计基础](#2-设计基础)
3. [状态与可用性](#3-状态与可用性)
4. [动作反馈](#4-动作反馈)
5. [加载、空状态与错误](#5-加载空状态与错误)
6. [破坏性操作](#6-破坏性操作)
7. [刷新入口清单](#7-刷新入口清单)
8. [待收敛](#8-待收敛)

---

## 1. 维护约定

- **谁改谁更新**：新增或修改用户可见的交互反馈、基础组件视觉、动效时长时，在同一个提交里更新本文对应章节。
- **新增刷新/重载入口必须登记**到 [§7 刷新入口清单](#7-刷新入口清单)；没登记的算没做完。
- **规则要能落到代码**：每条规则写清文件和常量名。文档与代码冲突时**以代码为准**，并立即修正文档（或反过来改代码 + 补充说明）。
- 只维护这一份中文文档，不再派生第二份双语副本，避免两边漂移。
- 规则来自真实问题，不预先发明：同一条规则第二次被违反时，才值得写进来。

## 2. 设计基础

### 2.1 Token 优先

- 颜色、圆角、阴影、动效一律引用 `src/styles/theme.css` 的**语义 token**（`text-*`、`background-*`、`border-*`、`foreground-icon-*`、`notification-*`、`shadow-*`），不写死色值、不直接引用 `slate-*` 之类的原始色阶。
- 文本排版用 `src/styles/typography.css` 的 `text-*` 系列（`text-body-medium`、`text-caption-1-regular`…）。`cx()` 依赖 `src/utils/cx.ts` 里登记过的文本族，新增文本族必须同步登记，否则会被 tailwind-merge 当成颜色丢掉。
- 关键帧动画定义在 `src/styles/theme.css` 的 `@theme` 里（如 `--animate-refresh-spin`）并配 `@keyframes`，组件只引用动画名。

### 2.2 组件优先

- 交互控件优先复用 `src/components/base/*`（`Button`、`IconButton`、`Dropdown`、`Select`、`Input`、`Switch`、`Tooltip`…）。页面内自造按钮要么说明 base 组件为什么不适用，要么把它沉淀成 base 组件。
- 尺寸以组件自身定义为准，不在调用点临时改高度：`Button` medium 36 / small 32 / xs 24，`IconButton` medium 36 / small 32。
- `Button` / `IconButton` 需要承载动态图标时用 `children` 覆盖默认图标（两者同一契约），不要用 `[&_svg]:animate-spin` 这类穿透选择器改图标行为。
- 应用跑在 React 18：base 组件 props 里声明的 `ref`（`Input`、`Button` 等按 React 19 写法声明）在函数组件上会被 React 丢掉，传了也拿不到 DOM。要操作 `Input` 的输入框（初始聚焦、全选）就给 `groupRef` 再 `querySelector("input")`（`PromptDialog`、`RenameSessionDialog` 都这样做；此前 `PromptDialog` 的「打开即聚焦并全选」因此从未生效）。
- 图标一律取 `lucide-react/dist/esm/icons/*`（按需具名导入）；不新引图标库，也不自绘 SVG。同一入口出现在多个位置时三处共用同一个图标：插件/插件市场 = `layout-grid`（侧边栏 `sidebar-chrome.tsx`、插件中心页签 `use-chat-tabs.ts`、设置页插件条目无品牌素材时的兜底 `PluginSettingsNavIcon.tsx`）。

### 2.3 文案与无障碍

- 用户可见文案一律从 `src/i18n/zh.ts`、`src/i18n/en.ts` 取，两个语言文件同步新增 key，组件里不写死中文。
- 图标按钮必须同时有 `aria-label`（可访问名）和 `title`（指针悬停）。可访问名用**动作名**（"刷新"、"重新加载"），不用"点这里"。
- 需要解释性文案、快捷键或多行说明时才用 `Tooltip`（`src/components/base/tooltip/tooltip.tsx`）：它基于 react-aria，trigger 必须是 react-aria 组件或包在 `Focusable` 里的元素；触屏上不可达，所以**关键信息不能只放在 tooltip 里**。

### 2.4 展开 / 收起动效

- **把下面内容推开的展开/收起一律做高度过渡，不允许条件渲染直接闪现**（`{open && …}` 少了过渡就是瞬间抽走 / 塞回）。实现统一用 CSS `grid-template-rows: 1fr ⇄ 0fr`，让浏览器插值轨道高度、兄弟行被平滑推开；不用 `max-height` 猜高度，也不用 JS 逐帧量高。现成实现两处，不要另起：侧栏树/列表用 `src/components/application/ai-chat/repo-tree.tsx` 的 `SidebarDisclosure`（`WorktreeGroup` 分组与线程列表共用：`300ms` + `ease-in-out` + `motion-reduce:transition-none`）；消息/面板级折叠用 `src/components/application/collapsible/collapsible.tsx` 的 `Collapsible`（额外 `opacity` + `visibility` 收尾，时长由调用点给）。两者都只转箭头方向（`transition-transform duration-150` + 展开时 `rotate-90`）并同步 `aria-expanded`。
- **收起过程中内容保持挂载，动画结束才卸载**：内容要在关闭动画期间留在 DOM 里（`SIDEBAR_COLLAPSE_MS` = 300ms 后卸载，顺带回收分页等组件内状态，下次展开回到第一页），否则收起读起来是「啪」地消失。
- **不用 `opacity` 淡出列表行**：列表淡出会在下方内容上留一帧合成残影（`repo-tree.tsx` 的注释记录了这次事故）；只裁切高度。收起期间给区域 `aria-hidden="true"` + `inert`，键盘与读屏不进入被裁掉的内容。长消息的「展开全文」（`CollapsibleMessage`，`max-height` + 渐变遮罩）是把气泡裁短而不是推动兄弟行，属于另一类视觉，不在这条规则内。
- **回归**：`tests/browser/sidebar-collapse.html` 逐帧采样「WORKTREES」分组与 worktree 子行的展开/收起高度——每个方向必须经过 ≥3 个中间帧、收起期间行仍在 DOM（只有首尾两个值＝直接跳变）；`ai-chat-sidebar.test.tsx` 覆盖收起后 300ms 才卸载。

## 3. 状态与可用性

- **AGY 禁用额度窗口**：原生 `/usage` 返回 `disabled:true` 的窗口可缺少重置时间；该窗口的剩余比例不代表可用额度，应跳过，不使其他有效窗口失效。有效的真实 0% 继续保留。所有窗口都不可用时显示不可用，不能用历史比例伪装当前额度；未禁用窗口仍严格校验数值与重置时间。

- **轻量旁聊**：仅 Claude、Codex、AGY、Cursor 提供 `/btw <问题>` 与 `/sidechat <问题>`，输入栏也可打开旁聊面板。主任务进行中仍可旁聊；旁聊有独立草稿、输出、停止和错误反馈，不改写主对话正文。`/btw` 是一次性提问，`/sidechat` 可追问或显式提升为独立对话。复制与插回主输入框是用户操作，后者不自动发送。关闭与清理仅操作归属于同一引擎、工作区和父会话的旁聊；取消、失败和晚到事件不得清除主会话或另一轮草稿。分叉可争取缓存复用但不保证命中率；只读工具限制优先于保留完整工具前缀。
- **底栏布局与未知数据**：吞吐只显示有有效样本的会话、本轮或 Claude 观测速率，全无数据时隐藏入口，不展示速度「—」。上下文入口带文字与已知容量，未知占用不画假进度；已确认的模型目录容量可用于显示容量但不当作实时占用。AGY 额度摘要仅显示剩余比例，重置时间保留详情与无障碍说明；原生额度弹窗不展示固定 Vertex 赠金卡。窄屏允许控件组换行，完整保留工作区、分支和上下文入口。
- **每轮小结**：结束后在最后一段 assistant 回答下常驻紧凑小结，展示实际可得的总耗时、输入/输出 token、缓存命中、思考 token、工具次数和明确标为均速的整轮输出速率。整轮耗时包含工具与等待；不改正文与复制结果。缺失字段隐藏，历史只提供部分用量时标为「已上报」，不推算缓存比或均速。引导消息与权限卡不分割正在运行的一轮，历史列表未变行保持引用稳定。历史原生文件没有可靠时长或计数时不补造数据。
- **Gemini 4 API 容量**：挂载的精确 API ID `gemini-4-argon` 在没有原生报告、会话记忆或目录容量时，可展示官方公布的 1,048,576-token 输入/输出共享容量；带档位后缀的 AGY 订阅别名不据此推断。原生报告始终优先，该值不代表 CLI 当前占用或自动压缩阈值。[官方模型说明](https://docs.cloud.google.com/gemini-enterprise-agent-platform/models/start/get-started-with-gemini-4)，2026-10-16 核对。

- **GPT 交互式回答试用**：OpenAI / Codex 输入 `/ui <问题>` 后，使用原会话发送、引导或排队，不修改模型、渠道或权限；其它引擎及空问题保留草稿并提示。用户自定义同名命令仍优先。`Markdown.tsx` 仅对 Codex assistant 的完整 `ccgui-ui` 围栏挂载 `InteractiveAnswer`；生成中显示状态，失败保留文字与「查看原文」。原文默认折叠，展开沿用 200ms `Collapsible`；「重置参数」只恢复本地输入，不调用模型。组件使用语义颜色和容器自适应布局，480px 以下单列，表格仅内部横滚，减少动效偏好停止组件过渡。内存状态按真实会话/消息/代码块与完整程序隔离，虚拟列表重挂保持值，刷新/重启复位；首版不保存到 Spellcast。回归：`interactive-answer`、`use-composer-interactive.test.tsx` 与 `tests/browser/interactive-answer.html`。细节见 [GPT 交互式回答试用](./interactive-answer.zh-CN.md)。

- **Antigravity Vertex 接入与防护及 BYOK 挂载识别**：设置 → Antigravity CLI 的引擎设置卡在「自定义模型」下增加一行「Vertex 接入与防护」，其他 CLI 不显示，搜索锚点为 `agyVertexGuardrail`。点击打开详情：分区展示剩余额度与赠金（结算账号 `01E559-FC92E9-D4E9E7`、Free Trial 与 GDP 月度赠金说明及直达查看剩余赠金额度链接）、接入参数与单次/流式调用地址、API 密钥创建/保存/测试调用及模型命名四步指南（含可复制 `curl` 命令与 API 凭据入口）以及 $30/月 Spend Cap、密钥轮换和 10 次/分钟配额三道防护卡片（各附官方控制台外链）。详情不显示 API 密钥，复制动作复用 `useCopied`。该行不写入渠道、不改官方配置。引擎设置卡下方挂载 Antigravity 专属 `AgyByokSection.tsx`（模仿 Pi/OMP 供应商认证与自定义模型挂载卡片），分为「赠金余额与账户额度」（`agyByokBalance`，展示结算账号 `01E559-FC92E9-D4E9E7 · SGD`、原生 `/credits` 与 `/usage` 摘要及官方赠金明细/账单入口；Vertex 实时余额未接入时明确说明，不显示固定金额或假余额，独立标注 Antigravity 额度不代表 Vertex 消耗，配 `useActionFeedback({ spin: true })` 刷新状态按钮）与「BYOK 挂载识别与模型接入」（`agyByokMount`，识别本机 `.gemini/vertex-gemini-4-argon.txt` 配置状态且绝不回显真实密钥，支持一键挂载或展开行内编辑器在「沿用 API 命名」与「自定义显示名称」间切换——自定义名称保存在 `AppSettings.customModelLabels`，聊天模型选择器展示自定义别名并将原始 API 模型 ID 传给 `agy --model`）。回归：`CliConfigBody.test.tsx`。

- **Antigravity 用量与权限**：`agy_throughput.rs` 仅累计本轮主会话、当前 user_input 后完成且按 step_index 去重的原生 Token 数，以主机单调时钟记录等待、工具及思考在内的回合耗时；终态发布平均 TPS 并写入会话/全局台账，纯生成 TPS 暂不可用。缺失、冲突、未完成步骤及中断不进入有效平均；子代理数据不能改变主会话、终止主回合或混入正文。当前轮账单、累计 session_usage、最近一次模型请求 context_usage 分开；`selectAgyContext` 只展示明确的请求计数，只有原生 current_context 和真实容量同时存在才显示占用百分比，不用 200K 或 0% 冒充未知值。AGY 暂无已接通的原生上下文压缩命令，压缩按钮禁用。权限菜单使用 AGY 专属说明：默认按 CLI 规则接受编辑，需要额外批准时 headless 软拒绝；计划只代表原生计划模式；Turbo 跳过本轮工具权限询问；逐条审核不可用时禁用，不承诺 GUI 审批或批准后继续。`AgyQuotaStatus` 通过固定原生 `/usage` 展示 Gemini 和 Claude/GPT 两组五小时/每周**剩余**额度，`remaining_fraction` 与 UI 用量百分比换算一次，真实 0 保留，缺失/重置/过期显示「—」。本地原生渠道可见时初次和每 60 秒查询，获焦/配置变更合并；后台不主动查询，原生共享 60 秒冷却、元数据身份绑定和一小时失效规则。详情提供完整重置时间、最近有效采集时间、旧数据和查询失败说明，无自造账号信息。

- **模型与推理强度选择**：桌面模型浮层与移动端弹窗共用有文字的离散档位按钮，替代无标签滑杆；中文显示「低 / 中 / 高 / 极高 / 最高 / 极限」，保留原有引擎档位及参数值。独立 effort 使用单选组，支持 Tab、方向键、Home / End，选中态使用边框与背景，颜色过渡 150ms。Antigravity 的 `-low / -medium / -high` 模型变体在同一 provider 内按基础模型合并为一行，仅提供目录中存在且符合搜索条件的档位；点击档位提交完整原始模型 ID，不另外修改独立 effort。所选模型 ID 已编码等级时隐藏无效的独立 effort 区域，输入栏摘要读取模型自带等级并去掉重复括号后缀，发送、会话记忆、运行期事件、尾部「响应中」状态行与消息悬停元信息均不再附加或展示独立的「推理档位」；无编码等级的模型继续提供独立 effort。保留精确 ID 搜索、provider 分组、Claude Ultracode 和速度模式的原有语义。回归：`model-effort.test.tsx`、`cli-menu.test.tsx`、`session-model-memory.test.ts`、`MessageTimeline.test.tsx` 及 `tests/browser/effort-layout.html`。

- **Cursor 模型、Fast 与上下文**：本地 Cursor 模型浮层按基础模型列一行（Auto、Grok 4.7 等），可搜索名称或 ID；右侧开关把勾选的模型排到前面，未勾选的仍留在列表里。Fast、上下文、推理和思考只在该模型目录里至少有两个选项时出现，没有 Fast 就不显示 Fast 开关。上下文是离散档（如 256K / 500K / 1M），选中后作为本会话上下文刻度的分母。Cursor 结果里的用量是整轮各次模型调用的合计；提示词不超过所选窗口时才画占用百分比，超过时只显示所选窗口和说明，不把合计画成超过 100% 的占用。输入栏摘要显示模型名、推理档和 Fast，不把每个组合拆成模型，也不显示上下文大小。发送时记住基础模型 ID，并把本次参数写入 Cursor CLI 自己的模型配置后以基础 ID 启动。不接入 Cursor TPS。Cursor 会话的状态栏额度位只展示账号本计费周期的 Auto（第一方模型）和其他模型。Included 金额池与官网、CLI 上能核对的用量不一致，不显示该行，也不显示金额和 On-Demand。数字来自官方用量接口：后端读取 Cursor CLI 已保存在本机的登录态，令牌不进入界面、日志或错误信息；面板只显示这两条百分比、官方说明和重置时间，并保留打开官网用量页的按钮。CLI 没有无界面用量子命令。远程工作区的模型目录仍只用该环境自己的目录，用量是本机登录账号的。模型选中后即写入已有会话的模型记忆，关闭 / 重开页签不必先发送一次；模型参数和置顶勾选保留本地偏好，文本目录与 ACP 目录的推理参数名称差异不得重置已选档位。运行时只回报可启动的模型 ID，不能将 `Grok 4.7 256K High Fast` 一类显示名称覆盖成下次发送的模型；已有显示名称仅按已知目录和参数选项还原，保留用户后来保存的参数，不猜测未知模型。插队重新启动沿用上述 ID 与已保存的 Fast / 上下文 / 推理参数。回归：`cursor-models.test.ts`、`cursor-model-picker.test.tsx`、`session-model-memory.test.ts`、`native-waiting-queue.test.ts`、`engine::cursor::tests`、`cursor-quota.test.ts`、`CursorQuotaStatus.test.tsx`。

- **Antigravity 模型同步**：`use-engine-models.ts` 在 AGY 可用且本地窗口可见时每 60 秒重新读取模型目录；窗口重新获焦 / 恢复可见时按 30 秒间隔节流，CLI 配置变更立即读取。隐藏窗口、远程工作区及不可用引擎不进行自动轮询。自动请求合并，手动 / 配置刷新可以替代旧请求，旧应答不得覆盖新目录或提前清除加载状态；本地工作区共用最新目录。在线目录优先来自所选 `agy --output-format json models`，兼容旧 TSV；离线只使用同一 CLI/home 的最近成功缓存或单一发布快照，不据此重置已有模型。离线快照为 `src-tauri/resources/engine-models/agy.json`，通过 `pnpm models:agy:sync` 更新、`pnpm models:agy:check` 对照本机 CLI；自定义二进制用 `--bin <路径>`，命令失败不得覆盖表。子代理记录、工具错误与拒绝操作沿用工具 / 权限行展示；stderr 的显式警告即使退出码为 0 也显示，不能把超时部分输出默认为完整成功。

- **可选 Haiku 子代理协助**：Claude 会话输入栏在模型选择器旁常驻 `Haiku OFF / ON`，默认关闭；打开浮层显示主模型、Haiku 的简单检索/摘要/有明确边界的辅助任务用途及限制，不承诺更低费用或同等质量。开关仅属于当前会话页签（包括待创建会话与分屏），随打开页签保存，关闭页签后重置，不设置项目级或全局默认，不改主模型、权限或审批。开启后的新进程用实际 Claude CLI `--agents` JSON 定义 `ccgui-haiku-assist`、`model: "haiku"`，不覆盖内置子代理；由主模型按需调用并负责复杂判断及验收。关闭不再注入定义，恢复既有策略。运行中切换显示为下次启动生效，后续消息不得直送到旧配置的存活进程。发送前仅在开启时核验所选本机 CLI 的 `--help`；缺少 `--agents`、探测失败或远程 CLI 无法核验时拒绝开启运行，显示可关闭后重试的本地化错误，不静默降级、不自动更新 CLI。沿用基础 Switch 与共享浮层的 200ms / 150ms 动效。回归使用 fake CLI 与 mock IPC，不发真实模型请求。

- **侧栏工作区路径匹配**：Windows 盘符绝对路径的正斜杠、反斜杠及连续重复分隔符按同一路径匹配，保存会话、草稿与 Leader 分组一致使用 `src/features/leader/workspace-path.ts`；匹配不改写登记路径，保留大小写、尾部分隔符是否存在、点段与链接语义，POSIX、远程 URI 和 UNC 路径保持原样，避免跨工作区误归属。回归：`workspace-path.test.ts`、`use-chat-sidebar.test.tsx`。

- **侧栏全部会话**：工作区标题右侧的时钟按钮把各工作区（含 worktree）的对话合成一张列表，按最后对话时间从新到旧排列；文件夹按钮切回按工作区分组。选择同时记在 `ccgui-next.sidebarChatListMode:v1` 与 `settings.json`（`sidebarChatListMode`），WebView 本地存储缺失时自动从应用设置恢复。草稿视为正在进行，排在最前；置顶只保留图标，不改变这次排序。每一行在时间前显示所属工作区名。分页沿用各工作区的 `threadLimit` 与「加载更多」。当前选中项落在第一页之外时直接展开到全部。已归档工作区不进入这张表。回归：`recent-threads.test.ts`、`ai-chat-sidebar.test.tsx`。

- **Claude 设置默认值**：普通聊天与 Leader 子聊天在应用设置缺少 Claude 模型 / effort 时使用 Sonnet / xhigh，模型菜单的 effort 缺省显示同样为 xhigh；新建渠道的 `providerPresets.ts` / `buildDefaultClaudeSettings` 使用 Sonnet / xhigh；自动命名设置的 `AutoTitleModelSettings.tsx` 在 Claude 模型与 effort 缺省时显示 Sonnet / xhigh。默认值不覆盖已有渠道配置、显式模型或 effort 选择；打开设置页不触发保存，其他来源的命名 effort 缺省仍为 low。

- **Spellcast 执行者交接**：执行代次从已读取的法阵快照进入步骤写入请求和既有 pending ledger；发送前不得自动换成最新代次或重发旧操作。已暂停法阵保留认领入口，隐藏推进/报告入口。交接确认仍在 Spellcast 原生窗口，CCGUI 身份只代表应用授权，不代表某个 Leader；不发送模型提示词或新增授权。复用现有读取刷新入口。

- **Spellcast legacy 第 0 版内容**：合法且关联版本一致的旧 node/reply 原样显示第 0 版及其内容，不改成第 1 版、不隐藏对象、不要求全局画板对象补项目 ID。当前批注写入要求正数内容版本，第 0 版对象的「添加批注」禁用并常驻解释；其他内容与布局使用原有独立 CAS，窗口写权不变。回归：`CanvasWorkbench.legacy.test.tsx` 与原生合成 legacy schema fixture。

- **Spellcast Canvas 超限反馈**：Canvas GET 独立固定 8 MiB（8,388,608 字节）预算，失败显示该准确上限及「停止读取、未显示部分内容」，不提示不存在的缩小整板检索参数。其他项目/记录/法阵读取及写回执的 2 MiB 预算、图片及字段投影保持不变。刷新失败清空旧快照；配置关闭/设备撤销仍阻止释放读取结果。回归：`workbench-read-budget.test.tsx`、原生 Canvas budget 合成回归；不新增刷新入口或大 UI。

- **Spellcast 工作台**（`src/features/spellcast`）：入口在设置 → 工作区；连接默认开启，`WorkbenchSection.tsx` 的连接 Switch、状态及「刷新 / 重新连接」常驻可见，服务离线仍可保存开关。只在确认已连接且开启时挂载工作台编辑器；关闭不回落到旧项目只读入口。读取配置失败禁用开关并显示本地化错误，保存失败保留已保存选择；保存中防重且不乐观宣告成功，旧状态请求和卸载后的结果不得重开已关闭连接。订阅 `settings://changed` 同步其他设置入口的变化。旧环境变量只影响未保存的默认连接，明确保存的选择优先；提示环境覆盖时仍可显式开启。开关不启动本机服务、模型或任务，只持久化连接选择与执行安全连接探测。关闭拒绝新请求及排队请求；已发送的写入可能完成或结果未知，localStorage 的 pending requestId 保留，未来重开后核对回执，不自动重发。复用已有配对设备认证，浏览器不能配置范围/凭据。文字、引用与 JSON 草稿用 React 安全渲染，不执行 HTML/交互作品、不自动读取外部文件。Canvas 拖动只改本页草稿，显式「保存布局」才写入；记录与法阵「仅保存，不执行」，没有法阵启动入口。正在写入时防重；未知结果跨视图/重载仍阻止新写，只可核对回执，读取回执失败不能解除 pending。错误本地化、不展示上游正文；冲突不假成功并保留草稿。缺安全窗口写凭据时，记录/法阵保存禁用并常驻解释，Canvas 编辑不借用插件密钥。回归：`WorkbenchSection.test.tsx`。

- **OpenAI / Codex 运行中引导与排队**：仅运行中 Codex 输入框在停止按钮旁显示 base `Button` small 的「引导」（primary）与「排队」（secondary），通过本地化 tooltip 说明作用；窄窗口允许换行。既有发送快捷键走引导，换行和输入法规则保持；空文本且无附件时两个按钮禁用，有图片时允许发送。普通空闲发送和其他引擎沿用原行为。引导经 `sendWhileBusy` → `send_follow_up` 调用当前 app-server 的 `turn/steer`，不新建进程或停止当前任务；`threadId`、`expectedTurnId` 由后端存活运行持有，独立请求 ID 的原生成功回执必须确认同一 turnId，写入管道不等于接收成功。引导保留当前任务计时、用量和吞吐采样；插入用户行前折入未刷新的文本与思考；引导不封存原生文档，同一消息的后续增量继续原文本 / 思考行，直到工具或真实回合边界才封存，保持代码块、表格与复制内容完整。排队经 `queueMessage` 保留正文、图片与电脑操控标志，按 FIFO 在当前运行最终结束后每次发出一条；现有排队行的「发送」在运行中 Codex 标为「引导」，只将所选行送入当前任务，其余行保持队列。
  - 启动记录未知、尚未取得会话 ID、配置（模型 / effort / 渠道 / 权限）变化、电脑操控、新目录授权、待回答或审批卡、压缩与 Desktop 交接时不直送；消息保留排队并显示本地化反馈，排队行引导不可通过停止当前任务兜底。此路径只面向本客户端发起并仍准确路由的运行。
  - 原生没有活跃回合且尚未发送时返回不可用，撤回乐观用户行并保留队列，等原运行真正结束再启动下一轮。明确拒绝、写入错误、超时、已经发送但结束 / 停止 / 断开先于回执时保留错误与消息，标记为需要手动重试；不在最终结束时自动重发该行，不越过它自动发送后面的消息。用户可显式发送或移除该行。引导待确认期间，最终结束事件和新的普通发送不提前启动第二个运行；确认后按队列与停靠状态处理，Stop 期间的迟到结果不重启任务。关闭 / 切换会话不得把迟到结果写到其他会话。停止仍按现有 Codex 运行生命周期处理。
  - 回归：`native-waiting-queue.test.ts` 的 Codex steering 用例、`ai-chat-composer.test.tsx`、`message-queue.test.tsx`、`composer-draft.test.tsx` 与后端 `codex_control.rs` / `codex_app.rs` 测试。

- **Codex 主会话事件隔离**：app-server 同一连接上的子代理会话和旧轮次通知不得混入当前正文、思考、工具、计划、提问或用量，也不得结束主任务或释放发送队列。会话身份只由本次 thread 启动 / 恢复 / 分叉请求的回执确认；轮次只由本次 `turn/start` 回执确认。回执前的同会话事件有界暂存，确认后按会话与轮次校验；只有匹配的完成 / 失败事件才收尾，快速完成先于回执到达也不会丢失。恢复阶段的旧用量仅可作为吞吐累计基线，不充当新轮账单。账户额度通知仍按账户归属独立处理。回归：`codex_app_isolation_tests.rs` 与 `send_path` 覆盖子代理提前结束、旧轮迟到、启动回执前事件交错和主任务继续接受引导。

- **Codex 长轮次生命周期**：本地 Codex app-server 的轮次在 `turn/start` 确认后不设总运行时限；正常完成、失败、连接关闭或用户停止才收尾。普通发送、续聊和计划批准后的执行共用此规则；连接、启动 RPC 与停止后的收尾等待继续有超时保护。前端静默超过 30 分钟只触发原生运行状态核实，不直接判为结束；仍登记的运行（含启动预留和虚拟 transport）保留输出路由，查询失败保留现状，只有确认已移除且核实期间未收到新活动的旧运行才回收。迟到核实不得覆盖新轮次。Codex Desktop 交接跟进的 30 分钟期限和 Leader TTL 仍沿用各自语义。

- **Claude 努力等级与 Ultracode**：模型菜单中的 Claude 努力档位仅提供 `low / medium / high / xhigh / max` 五档；原有 Claude `ultra` 值兼容为 `max`，不自动启用工作流。Ultracode 使用独立开关控制动态工作流，开关和努力等级互不改写，桌面浮层与移动端弹窗一致；开启后选择器显示 Ultracode 标识。需要 Claude Code 2.1.284 或更新版本，说明文字明确运行中修改在下一次启动生效。已有会话的开关单独保存，显式关闭不能被默认开启覆盖；待创建会话的选择保存为新会话默认值。重开、后台发送及首次原生会话 ID 晚到时保持会话自身的选择。启动参数以独立 `ultracode` 布尔设置传递，和自定义渠道配置合并；不把它作为 effort 值。启动后切换此开关，后续消息等当前运行结束，再以新设置启动，不能直送到旧配置的存活进程。其它引擎保持原有档位。

- **Claude 原生后台任务**：输入框上方 `RunStatusStrip` 的「任务」胶囊采用原生 `tasks` 事件完整目录，列出任务名称、后台命令 / 子代理或原生类型、运行中 / 暂停 / 已完成 / 失败 / 已停止 / 未知状态；暂停不算成功，ambient 观察任务保留可见但不计入运行中数量或活动 / 静默回收保护；胶囊直接显示运行中数量与已完成 / 总数，点击行查看摘要和进度。行首状态标记（`RunStatusStrip.tsx` 的 `TaskStatusGlyph`）：运行中为蓝色呼吸点，已完成为静态绿点，失败 `!`（红）、已停止 `■`、未知 `?`、暂停 `Ⅱ`；运行中的 ambient 观察任务显示中性、静止的空心圆环，不呼吸也不冒充已完成的绿点。类型标签只来自本地化词表（后台命令 / 子代理 / 工作流 / 监控 / 队友 / 云端会话 / MCP 任务），默认的 `task` 与尚未映射的类型统一显示「原生任务」，绝不展示原始协议标识；任务详情的返回按钮为「返回任务列表」，待办清单详情为「返回待办清单」。存在原生目录时不再重复展示工具行推断出的 Agent，原有待办项的胶囊改标「待办清单」以区分；其他引擎和缺少原生数据的旧历史保留「子代理」展示。首条回复的 `turn_complete` 只收敛该回复的文本、思考与用量，不释放运行状态；排队消息也不由它直接发出，而是按下文在随后的「空闲等待」边界发出；尾部等待标签随原生活动变化：后台等待（`waiting`）显示「等待后台任务」，Claude 处于 `requires_action`（等待权限或提问回答）时显示「等待你操作」（`MessageTimeline.tsx`，i18n `chat.nativeWaiting` / `chat.nativeRequiresAction`），其余仍是通用思考标签；最终 `done` 才结束忙碌。后台等待期间运行仍算忙碌（`turn_complete` 不清除 `streaming`），但在输入框发送消息的去向与原生 CLI 一致，按 CLI 当时的状态分三种：
  - **主回复已结束、后台任务仍在（`nativeActivity` 为 `waiting`；此时主线程空闲，而后台子代理仍在做模型调用 / 读文件时 CLI 自身会一直报「运行中」、直到全部结束才报空闲，这不影响判定——引擎只把追问、通知触发的续答和主线程自己的流式内容算作「回复中」，子代理的权限提示与运行状态翻转不改变活动），且满足下文「存活通道条件」**：输入框发送的消息（`use-composer-actions.ts` 的 `submit` → `sendWhileBusy`）立即处理，不再排到后台任务之后，也排在队列里已有的行之前。它作为用户消息（与启动时的消息同一格式，含图片与已选 agent 的指令块）写入仍存活的 CLI 标准输入（IPC `send_follow_up`，不新建进程、不打断后台任务）：写入前输入框先出现用户行，活动记为运行中、本轮计时重新开始，并解除 Stop 留下的停靠；这条回复结束后回到「等待后台任务」，没有后台任务时才有最终 `done`。发出前状态已变（等待内置 agent 解析期间 CLI 离开了空闲）时，消息交还原来的去向：来自队列的回到队首，输入框的消息排到队尾，会话已空闲则按普通发送。失败回退（`deliverFollowUp`）：宿主答复没有可接收的存活运行（`Ok(false)`：运行刚结束、标准输入已关闭、非 Claude 引擎）时撤销乐观更新（用户行、活动、计时、错误），再按当时状态处理——用户在此期间按了停止、队列已经停靠，文本回到停靠队列的队首，不重启刚停止的运行；会话已被下一次运行占用（上一个运行的最终 `done` 已触发排空并启动了新运行），文本回到队首、随那次运行的最终 `done` 发出，不并发起第二个进程；其余情形（运行还没收到最终 `done`，或已结束）按普通发送新建进程。写入失败（`Err`：图片读取、管道写入）同样撤销乐观更新并显示错误横幅，文本回到队首并标记 `noLive`：不在每个空闲边界重试，到该运行的最终 `done` / `error` 才按普通发送发出；若该运行恰在此时已结束、会话空闲且没有停靠，则立即按普通发送发出。
  - **回复生成中（`running`）**：消息进入该会话的排队队列（`use-composer-actions.ts` 的 `submit` → `sendWhileBusy` 排入队尾；原生同样排队）；回复结束、CLI 下一次进入空闲等待（`waiting`）时，队首经上面的存活通道发出，队列按先进先出、每个空闲边界只放出一条，不越过队首：队首已标记 `noLive` 或不满足存活通道条件时，整个队列继续等到最终 `done`。一次响应结束会连续产生两次 `waiting` 活动：放出一条后的 10 秒「放行保护」（`followUpAt`）使第二次 `waiting` 既不会放出第二条，也不会把乐观的「运行中」改回等待；CLI 自己的下一次 `running` / `requires_action` 活动或响应结束事件提前解除保护，CLI 一直没有反应时保护在 10 秒后自行过期（没有定时器），其后的下一次 `waiting` 才放行下一条。Stop 留下的停靠（见下）同样阻止放出。
  - **不满足「存活通道条件」时排队**：条件在发送时检查，并在每个空闲边界对队首重新检查——暂时性的不满足（回复生成中、`requires_action` 等你操作、尚有待处理的卡片）在之后的空闲边界满足条件时即走存活通道；持久性的不满足（非 Claude 引擎、运行已被终止、电脑操控、没有启动记录、启动后批准过目录授权或改过启动参数）继续排队到最终 `done` 或 `error`，届时按先进先出每次发出一条（每条新建进程；新进程重新记录启动参数，其后的行可在它自己的空闲边界走存活通道）。条件由 `live-follow-up.ts` 的 `liveFollowUpBlocker` 判定，任一项不满足即排队：（1）Claude 引擎，且会话忙碌；（2）有路由到该会话的运行，且没有被用户终止；（3）CLI 处于空闲等待（`waiting`），生成回复中、`requires_action` 等你操作、尚未上报原生活动的旧版 CLI 都不算；（4）不是电脑操控：消息不是 `/ccgui-cua` 任务，运行也没有挂着电脑操控驱动；（5）没有待回答的提问、目录授权或计划审批卡（`awaiting_review` / `deferred` / `submitting`）；（6）本客户端有这次运行的启动记录（别的入口发起、本端旁观接管的运行没有，无从比较启动参数）；（7）启动后没有批准过目录授权：CLI 的 `--add-dir` 只在启动时生效，旧进程会再次拒绝同一路径，而授权是全局的，所以批准后所有已启动的存活运行都不再走存活通道，下一次启动自带授权并重新记录；拒绝或保存失败的授权不算；（8）启动后没有改过模型 / effort / Ultracode / 渠道 / 权限模式（本客户端在启动时发送这些配置，改后的值只对新进程生效）。模型与 effort 同时认选择器的写法与 CLI 自己回报的完整名称，二者互换（如 `opus` 与完整模型 id，或会话刷新与 CLI 回报交替写入）不算改动，只有选了另一个模型 / effort 才算；Ultracode、渠道与权限没有对应的 CLI 回报，直接比较。

  排队行的「发送」按钮（`sendQueuedNow`，下称「立即发送」）把该行移到队首并解除停靠：（1）会话已不忙碌：直接发出；（2）CLI 空闲、满足存活通道条件且该行没有 `noLive` 标记：立即写入存活的 CLI；（3）其余存活的 Claude 运行统一发原生 interrupt，不终止进程，不要求有后台任务，也不要求满足存活通道条件。刚启动尚未上报活动、`running`、`waiting`、`requires_action` 和电脑操控均遵循此规则；模型 / effort / 渠道 / 权限变化、启动记录未知、新目录授权和 `noLive` 只限制消息直送，不限制打断。该行在随后的空闲边界重新检查直送条件，满足则发出，否则等最终 `done` / `error` 按原规则新建运行。等待确认期间该行仍可见；5 秒内重复点击合并，之后点击重发原生打断，失败不升级为终止。除 Codex 按上文使用原生引导外，其他非 Claude 引擎保留原有终止后发送行为。后续行照常按各自边界发出。

  **停止（停止按钮、停止快捷键与电脑操控的全局 Esc，`interrupt`）遵循 Claude 原生打断**：所有存活的 Claude 状态都先停靠队列，再经 IPC `interrupt_turn` 向 CLI 标准输入写入 interrupt 控制请求，不结束进程树。已生成的部分保留；请求本身不封存回复，CLI 确认后的 `turn_complete`（`interrupted: true`）才按普通响应边界封存，请求与确认之间晚到的增量仍在同一气泡里，不显示为错误。无后台任务也走此路径；启动窗口的 `running → interrupt ACK → init → result(error_during_execution) → idle` 收敛成被打断回复和一次最终 `done`，不留下由强杀造成的空会话。后台任务的状态仍只由原生事件决定。
  - 等待与重试：请求尚未确认时，尾部持续显示「正在停止」及「尚未确认停止，5 秒后可再次点击停止重试」；迟到的 `running` / `requires_action` 不清掉待确认状态。5 秒内的重复点击合并，超过 5 秒再次点击只重发原生 interrupt；没有定时自动重试，也没有自动或重复点击升级终止。CLI 已回到空闲后 1 秒内的点击仍合并，之后点击可再次发原生请求；新的回复不受上一条回复的防抖限制。纯后台等待、已确认没有主回复时，interrupt ACK 只恢复 `waiting`，不伪造 `done` 或任务终态。
  - 启动与失败：Stop 早于进程登记、`interrupt_turn` 返回 `false` 时，保留停止意图，待同一 `send_message` 登记完成后补发一次原生打断，跟随会话 ID / 运行 ID 的迁移。首条用户消息必须先于 interrupt 写入，启动调度不能颠倒顺序。已登记运行返回 `false` 只代表没有可用的存活输入通道，按无活进程本地收尾，不调用终止 IPC。管道写入失败或 5 秒写入超时返回 `Err`，显示本地化错误、保留「正在停止」和可重试状态，绝不当作进程已退出；旧运行的晚到答复不得停止或污染新运行。
  - 电脑操控的 Claude 运行使用相同的原生打断，驱动和全局 Esc 仍按实际运行生命周期管理，只有真实最终结束才清理；不能仅因请求已写入就声称驱动已卸载。消息直送仍排除电脑操控，避免普通追问继承机器操作能力。非 Claude 引擎保留现有终止行为。本次不提供「强制结束」，也不自动恢复历史空会话。

  **单个原生任务停止**：`RunStatusStrip.tsx` 的任务详情仅对当前 Claude 原生目录中具有有效运行 ID 与任务 ID、状态为「运行中」或「暂停」的任务提供「停止此任务」按钮（base `Button`，secondary / xs）；旧历史、其他引擎和终态任务保持只读。点击无需二次确认，立即改为「正在停止…」并禁用防重，失败在同一详情以 `role="alert"` 显示原因并可用原按钮重试。请求经 `ipc.stopNativeTask` / `stop_native_task` 传目录的真实任务 ID 与 `nativeTaskRunId`，只发原生 `stop_task`，不终止整个会话或修改发送队列。只有宿主原生任务目录已确认终态（或任务已终态）才完成请求，返回实际的 `completed` / `failed` / `stopped` 与精确任务 ID；不是收到 ACK 就成功。写入、原生拒绝、断开、超时以及任务 ID 不匹配 / 非精确终态的响应均为失败。界面不乐观改标「已停止」；IPC 答复先到或 Web 断线漏掉 `tasks` 事件时，`store/native-tasks.ts` 的 `applyConfirmedNativeTaskStop` 把返回的真实终态归并到仍匹配的原会话 / 运行 / 任务，任务已完成就显示「已完成」，不覆盖目录中已到达的其他终态。归并只更新该任务并同步后台活动保护，保留其他运行中任务与等待用户操作的保护，不伪造整个运行结束；归并后解除进行中反馈。同一运行 / 任务 ID 的已确认 `completed` / `failed` / `stopped`（来自目录事件或停止结果）不被跨通道晚到的 `running` / `paused` 快照覆盖（`mergeNativeTaskSnapshot`），其他任务字段与事件序号继续更新；`unknown` 不受此保护，新运行清空旧目录后可正常运行。请求反馈保存在 strip 层，返回列表、切换详情和收起浮层保留当前任务的防重状态；会话 / 运行切换、任务删除、原生终态与卸载会隔离旧回调，晚到错误不覆盖另一任务或复活终态操作。回归：`RunStatusStrip.test.tsx`、`agent-task-steps.test.ts` 与 `native-tasks.test.ts`。

  **单任务停止后的运行收尾**：Claude 在已空闲时停止后台任务，可能只发 `killed` / `stopped` 状态，不再发送新的空闲事件或续答。`claude_lifecycle.rs` 不把停止通知当成新回复；只有此前原生已空闲、主回复不在进行中、后台任务已清空且其他自然完成任务的待续答也已收敛时，才结束这次运行。任务快照与终态补丁的先后顺序、无快照旧协议、停止通知省略均有回归；真实 CLI 验证使用隔离的 `real_native_claude_task_stop_smoke`，不操作用户的原会话。

  **停靠与恢复**：原生打断的停止把队列停靠（`queueParked`）——停靠期间空闲边界不放出行，最终 `done` / `error` 也不发出；其他引擎的终止型停止和已确认无活进程的本地收尾通过 `interrupted` 停靠。用户的任何一次显式发送都解除停靠，并对整个队列生效：CLI 已空闲且满足存活通道条件时，这条消息直接写入存活的 CLI（排在队列行之前，队列行随后每个空闲边界放出一条）；否则排到队尾，队列按先进先出在空闲边界每次放出一条，或在最终 `done` / `error` 发出。排到队尾的发送解除停靠，但不取消仍在等待的打断请求。Stop 到达时仍在解析 agent 或写入存活通道的队列行，失败或尚未写入就回队首，不能越过停靠重新启动。没有任何发送时，队列到最终 `done` / `error` 也不自动发出，只由用户手动发送。

  目录明确有运行中后台任务、或正处于 `requires_action` 等待你操作的 run 不参与 30 分钟静默孤儿回收，直到目录终态 / 活动恢复解除保护或真实 done / error / stop 清理路由，不生成假心跳。任务状态只由原生事件决定，主回复结束、停止按钮或 streaming=false 都不自动标记任务成功。终态保留至下一次运行，换会话按各自目录恢复；新 run 清空旧目录，旧 run 的晚到事件不能覆盖新任务。目录按事件序号更新并以任务 ID 去重。「未知」表示没有终态证据，出现在两处：一是宿主在没有原生终态证据时收尾——最终 `done` / `error` 或进程退出时仍为运行中 / 暂停的任务，由宿主（`reader.rs` 的 `settle_tasks`）改标「未知」，用户主动终止这次运行（其他引擎的终止型停止与终止后发送）时改标「已停止」，只打断当前回复不属于终止、任务照旧；二是没有原生目录（目录目前只保留在会话内存，如重开的标签、重新加载的历史）时，Claude 的异步 Agent 启动缺少原生终态证据，既识别结构化字段（backgroundTaskId / isAsync / async_launched），也识别历史里只剩文本的启动回执 `Async agent launched successfully`（按开头前缀匹配，同步 Agent 的汇报里引用这句话不算），不因后续回复或停止流式状态标为已完成。回归：`native-tasks.test.ts`、`native-waiting-queue.test.ts`（启动记录、空闲时直送存活进程及其失败回退、生成中排队与空闲边界单条释放、启动参数 / 别名与完整 id / 目录授权变化与待答卡回退排队、立即发送的直送 / 原生打断 / 结束后发送、各 Claude 状态的停止与原生重试、启动前停止和登记竞态、停止后的发送与停靠、被打断回复的封存与终止）、`composer-follow-up.test.tsx`（输入框的发送去向）、`chat-bridge.test.ts`（被打断回合的宿主回执）、`agent-task-steps.test.ts`、`RunStatusStrip.test.tsx`、`MessageTimeline.test.tsx`；浏览器夹具 `tests/browser/run-status-strip.tsx`（「原生 Claude 后台任务」按钮）覆盖宽窄布局。

- **定制版的页面隐私边界**：页面不加载统计脚本，远程图片默认由 CSP 阻止；聊天与文件预览中的本地附件、内嵌图片继续显示。不要为修复外部图片展示而重新加入通配 HTTPS 图片来源。用户主动打开外链仍交系统浏览器。插件 HTTP 重定向作为原始 3xx 响应交给插件，不自动向其他主机或端口转发请求正文；同窗口可执行插件仍需要完整信任。

- **桌面聊天之间的消息**：本机 Claude 原聊天通过内置 `ccgui` MCP 的 `list_chats`、`send_message`、`get_message_status` 查询和联系已保存的聊天；Claude 自带 `SendMessage` / `ListAgents` 仍只用于 agent，不作为 GUI 聊天寻址入口。发送需要用户明确授权，收到另一聊天的消息本身不构成自动回复授权。目标可以空闲或尚未打开：宿主在后台打开并加载其历史，保留模型、effort、渠道及当前用户权限，不切换当前标签、不清空当前草稿、不把后台加载当成阅读。消息正文显式标注来源聊天；忙碌、旧进程尚未退出或等待审批时排队，审批仍由用户在目标聊天处理。完整 ID 或至少 8 字符的唯一前缀才可定位；歧义、归档、远程、未知和自身目标明确拒绝。回执区分收到、排队、执行和终态；请求 ID 按发送方身份隔离，相同请求重试不能重复启动，不同正文/目标不能复用同一 ID。连接或结果不确定时不得宣称送达或自动重放。插件现有 `host:chat` 的已打开/已加载限制保持原样。
- **插件向原聊天投递（`host:chat`）**：仅桌面上已打开且历史加载完成的原生会话可达。通过原 `ChatStore.send` 呈现用户消息、输出与错误，保留该会话的模型、effort、渠道和用户权限模式。忙碌或等待 GUI 权限/问答时排队，不打断，不切换当前标签，不隐式创建新会话。插件只读 `awaiting_permission` 状态，批准与问答仍在原 GUI 卡片操作。请求记录按插件与文档/窗口身份分别持久化；同文档插件实例重建时，所有恢复的非终态请求（包括 `queued`）均标为 `unknown`，不自动执行；活实例的忙碌队列仍正常运行。新文档保留但不加载或重放旧记录，原调用方将旧目标显示为未知/不可达，不改投。SDK receipt 仅含本插件本窗口该请求的有界输出，不公开其他聊天历史。
- **宿主请求状态证据**：`ctx.chat.identity()` 在没有活动/已加载聊天时仍返回真实桌面文档/窗口身份，供插件隔离 KV。启动前持久化的防重记录不等于公开 `executing`：只有原生 ACK 或明确同 run/session 的原生事件能报告开始；已证明未启动的 busy 继续显示排队。早到的原生结束/失败事件暂存，待 ACK 精确确认 runId 且原生 UUID 得到证明后才公开一次终态。Claude 的启动 ACK 合法省略 UUID（`sessionId: null`）时，要等原生会话公告/事件信封补齐凭据，不能用请求目标或活动标签代填。明确错误身份、ACK 丢失或终态持久化失败报告 `unknown`，不先完成再回退。原 GUI 回合被用户停止时回执一律为失败（`Original GUI turn was interrupted`）：终止型停止沿用既有的 done 判定，只打断当前回复的停止没有 store 标志，改由 `turn_complete.data.interrupted === true` 判定（早于启动 ACK 到达时与其他终态事件一样暂存到 ACK 之后）；该运行此后仍可因后台任务保持忙碌，目标按忙碌继续排队，直到最终 `done`。
- **Codex 线程交给 Codex Desktop**：Codex 的一个线程同一时刻只允许一个写入方。设置 → Codex 提供「允许交接到 Codex Desktop」（`codexDesktopHandoffEnabled`），登记在设置搜索（关键词 Desktop / 交接 / 占用）；默认关闭，旧配置缺省及读取失败也关闭，读取不自动启用。开关和完整说明常驻可见，说明 Desktop 使用自己的模型、推理强度和权限，停止及 30 分钟超时仅结束 CC GUI 跟进；保存时只将此字段合并到最新共享设置，失败保留已保存选择并显示错误，读配置失败时禁用开关。后端在 writer 冲突处读取持久化选择，修改只影响后续交接、不打断已交出的任务。关闭时遇到 active writer，用错误条明确线程正被其他执行方占用、交接已关闭、消息未交接，并指向设置；不探测或调用 Desktop，不杀占用进程、不夺锁。显式开启后，符合交接权限条件的普通聊天续写的 Codex 线程正被 Codex Desktop 占用时（app-server 报 `thread <id> already has an active writer`），这次发送转交 Desktop 执行：经 Desktop 本机 app-tools 通道确认它已载入该线程、工作目录与当前聊天一致后调用 `send_message_to_thread`，再轮询 `read_thread` 跟进。Desktop 按该任务自己的模型、推理强度和权限执行。尾部状态行把「响应中」换成交接阶段（正在交给 / 已交给，等待开始 / 执行中 / 等待权限确认 / 等待你回复）；后两个阶段停止动画，并附警示色的「请在 Codex Desktop 中处理」。Desktop 还在忙之前的工作、消息在它的队列里时，显示「已交给，等待开始」；以 Desktop 记下这次投递的那一轮为准开始「执行中」，Desktop 自己排在前面的轮次不算。模型与推理档位显示 Desktop 的设置，不显示本标签的选择。这一轮投递之后产生的回复、思考和工具行逐条进入时间线，每条只出现一次。自动审查（`auto` 或未指定权限）、带图片、计划模式、「手动」权限、Leader 角色、电脑操控或工具限制的消息不交出，即使交接开关已开启也不例外；Desktop 的独立权限不能承接 CC GUI 的自动审查边界，设置说明与会话错误均明确此限制，提示关闭 Desktop 中的该线程后保持当前权限在 CC GUI 重试，不建议自动放宽权限；Desktop 没有载入该线程（被别的客户端占用）或找不到 Desktop 时也不交出。这些情况都在会话错误条说明原因。送达结果不确定时不重发；送达后点停止只结束 CC GUI 的跟进。跟进满 30 分钟超时明确显示无法确认任务完成、原任务可能仍在 Desktop 中继续，建议在那里查看或停止；连接断开、Desktop 空闲两分钟仍未接手时，同样用错误条说明并指向 Desktop。这些跟进停止或投递不确定结果为 Error，不发成功 Done、不冒充任务完成，前端保留错误、释放本地跟进状态并暂停排队消息，等待用户显式继续；迟到的本地 Done 不清掉错误或自动发送队列。错误条按 `[codex-desktop:<code>]` 在前端本地化，Desktop 返回的原话另起一行保留。Desktop 把这类交接记录成 `<codex_delegation>` 工具输出，Spellcast 等工具的投递也是同一形式；CC GUI 交出前只记下消息摘要，聊天记录里只把摘要对得上的交接还原为用户消息，标题、预览和搜索仍按 Codex 原文。回归：`codex_desktop.rs` 单测、`send_path` 的 `a_thread_held_by_codex_desktop_continues_there` 与 `a_thread_held_by_another_client_is_not_handed_to_desktop`、`codex-desktop-handoff.test.ts`、`codex-desktop-settings.test.tsx`、`builtin-search.test.tsx`、设置默认/持久化测试及 `codex_app.rs` 路由与跟进超时回归。
- **原聊天输出截断与注意力**：receipt 的文本超过 65,536 个 UTF-16 字符位置时，仅返回不会截断 emoji 代理对的前缀并明确设置 `truncated: true`；完整结果仍留在原 GUI 会话，消费插件应显示截断提示和返回原聊天入口。`receipt(requestId) === null` 可能代表旧窗口、未知或不可达，不构成重放授权。宿主仅在真实原生窗口取得焦点时，为保留话题 `session://activated` 补发精确 `target` 与 `origin: "host"`、`reason: "window-focus"`；失焦保留会话选择，后台心跳不能声明注意力。

- **插件会话模式**：获得 `ui:conversation-mode` 授权后，在 CLI 选择器旁提供入口，不伪装成 CLI 或权限选项；普通轮次或发送队列未结束时禁止切入。模式替换当前聊天内容区与输入框，保留原普通对话。运行、取消待确认及恢复待核对期间禁止通过宿主「返回普通对话」绕过插件的退出锁。
- **接力首版**：规划与执行分别配置引擎 / 渠道 / 模型，配置浮层限高滚动且动作区保持可见。允许多轮讨论和手工编辑，每份完整计划保存为新版本；只有最新、已保存、无未解问题且无未发送草稿的计划可点击「确认此版并执行」。普通发送、AI 回复结束和保存编辑均不授权执行。确认冻结交接包，执行新建原生会话；历史版本只读。
- **接力停止与恢复**：停止是请求取消，不是回滚；等待进程终态才结束忙碌状态，失败不自动重试写入。重新打开已保存接力记录先核对上次进程及工作区，不自动续跑。明确披露记录独立于普通聊天、其他会话与外部编辑器不受接力单任务锁保护。
- **活动插件标签保护**：插件报告忙碌后，标签关闭和会替换草稿的引擎切换同样受阻断；切换到别的标签不释放原任务锁。锁与草稿身份持久化，插件被禁用时显示恢复提示，不回落为可发送的普通对话；重新启用插件并停止 / 核对后解锁。目录读取失败仍显示恢复与停止入口。
- **AskUserQuestion 多题流转**：单选选项使用圆形单选标记，多选选项使用方形复选标记。单选答完自动跳到下一道未答题；中间的多选题不显示「提交」，须先按「确认本题并继续」保存本题选择；仅最后一道多选题显示「提交」，全部题目完成后统一提交。
- **计划预览与人工审批**：「计划」是输入框权限模式的一档，只有后端声明支持的引擎可选（`EngineInfo.permissions` 含 `plan`，其余置灰）；能力缺失的引擎在发送前受控拒绝并给出原因，不静默降级执行。规划期间时间线显示计划卡（标题 / 引擎 / 版本号 / 状态徽标 / 摘要），草稿只可流式预览不可批准；完整计划到达后进入「等待审批」。「查看完整计划」打开预览层（宽屏侧面板、窄屏全宽，复用消息 Markdown 渲染与安全处理），Esc / 点背景 / 关闭按钮只收起界面，不发送任何审批 IPC；复制按钮复制原文。审批操作在输入区 dock（复用提问 dock 布局与焦点模式）：「批准并执行」旁标注将沿用的执行权限（批准不改变权限），「提出修改」要求非空反馈（Enter 只换行，Cmd/Ctrl+Enter 提交），「暂不执行」结束本轮审批——dock 收起即点击的可见效果，计划保留未批准、原生等待点仍停着，时间线卡片显示「已暂不执行」提示与「继续审批」按钮可随时重开 dock；默认焦点不在批准按钮，提交中防重入（后端按 planId + expectedRevision CAS 仲裁，双击 / 双窗口只生效一次）。冲突（已被另一窗口或新版本取代）展示通知并保持只读快照面板；错误保持待审可重试，不伪成功。九个状态（草稿 / 等待审批 / 提交中 / 已批准 / 已请求修改 / 暂不执行 / 已取消 / 已失效 / 已被取代）各有不依赖颜色的可访问文本徽标；已批准 / 已替代 / 已失效版本只有查看与复制，不再有批准按钮。与插件会话模式双向互斥：插件模式激活时计划 dock 不挂载，计划等待且运行活跃时禁止切入插件模式。重开会话经 `listPlanReviews` 恢复历史计划记录与决策，前端 localStorage 不是审批权威。回归：`plan-review.test.tsx`、`tests/browser/plan-review.html`。

- **电脑操控逐次开启，不做全局开关**：`/ccgui-cua <任务>`（`app-commands.ts` 的 `parseAppCommand`）只为那一次发送挂载驱动（`send` 的 `SendOptions.computerUse`），排队消息带着同一标志（`QueuedMessage.computerUse`）——机器输入被预授权，不能从一条普通消息间接触达。设置页 `ComputerUseSection.tsx` 只给权限状态与授权引导，不放 on/off 开关。
- **引擎不支持电脑操控时必须明说**：`engineSupportsComputerUse` 读引擎能力位（`EngineInfo.supportsComputerUse`），为假时发送前拒绝并在会话错误条给出原因，不静默降级成普通对话；设置页按引擎列出支持情况（判定用精确文案，不能按“支持”子串误判“不支持”）。
- **权限行读真实系统状态**：`computer_use_permission_status` 决定已授权/未授权，`osPermissionsRequired` 为假（Windows/Linux）时显示“无需额外授权”而非未授权行，不追一条系统从不要的授权；macOS 的授权入口是「打开系统设置」按钮深链到对应面板（`computer_use_open_permission_settings`），页面不提供拖拽 App 图标的引导，也不暗示点一下就能自动授予。
- **虚拟光标由 App 强制显示，不是设置项**：运行期间 `cu_overlay.rs` 跟随每个动作目标显示指针，模型侧没有可关闭它的工具；提示词只能说明它存在（computer_use.rs 的 MCP `instructions`），不能决定其可见性。
- **急停只在电脑操控回合期间武装**：`computerUseSetActive` 在发送时武装、回合终止（`engine-events.ts` 的 `done`/`error`）时解除，全局 Esc 不超出它的运行期。
- **排队行可上下调序**：排队卡片每行在发送 / 移除之外给「上移 / 下移」箭头（`message-queue.tsx` 的 `onMove` → store 的 `moveQueued(id, "up" | "down")`），仅在队列多于一行时渲染；首尾行各有一个方向禁用（`disabled:cursor-default` + 降透明，不隐藏，控件不换位）。箭头按用户看到的列表方向移动——卡片是「最新在上、队首在下」，所以上移 = 更晚发送、下移 = 更早发送（`moveQueued` 里 `up` 即数组后移一位；越界与未知 id 为 no-op），行首编号随重排实时重算。回归：`message-queue.test.tsx`、`queue-drain.test.ts`。
- 可交互元素至少实现：默认 / hover / `focus-visible`（`ring-border-focus-ring`）/ active / disabled。按钮类控件的焦点环只走 `focus-visible`（不打扰鼠标用户）；输入类控件可以用 `focus:border-border-focus-ring` 表示聚焦，因为文本输入聚焦本身就是用户意图。三个搜索面板（⌘K 命令 / ⌘L 会话 / ⌘P 文件）的输入框例外：无边框，聚焦只靠光标与键盘高亮行，`.palette-search-field`（`globals.css`）负责压掉平台默认焦点框——Windows WebView2 会在 `outline-none` 之外再画一圈，macOS WKWebView 不画。
- **渠道选择后保留当前引擎面板**：`engine-model-panel.tsx` 的 `ChannelPicker` 在选项卸载前将焦点交回同一面板的渠道按钮（`preventScroll: true`），桌面浮层与移动端弹窗共用。不能让选项卸载后的焦点恢复落到首个引擎行，触发 `onFocus` 把 Codex 面板切成 Claude Code；正常的引擎行点击、键盘导航与悬停切换保持不变。
- disabled 必须改变光标语义（`disabled:cursor-not-allowed` 或 `disabled:cursor-default`）并降低强调（`opacity-50`~`60` 或语义 disabled token），不能只是点不动。
- **异步动作进行中不可重入**：进行中禁用按钮（或首行拦截 `if (running) return`），避免重复请求。
- **刷新反馈随视图清理**：`action-feedback.tsx` 卸载时清理已有定时器；请求在离开页面后才成功或失败，也不得重新创建反馈定时器或更新旧视图。回归覆盖晚到的成功与失败。
- **反馈不改变布局**：图标在默认态与反馈态之间切换时，外层容器尺寸固定（`ActionFeedbackIcon` 用 `iconClassName` 同时约束容器和图标），按钮不能因为换图标而抖动。
- **动效可降级**：过渡类一律带 `motion-reduce:transition-none`；关键帧动画的降级见 [§8](#8-待收敛)。
- **同一状态只表达一次**：列表行里「已安装 / 可更新」只给一个信号——市场表的右侧按钮就是该行的状态（`安装` → `更新至 vX` → `已安装`），行内不再重复挂徽标；安装中按钮原地换成进度（`plugins.installingPct`）且保持占位不變（`PluginMarketRow.tsx`）。
- **表格化列表**：插件市场用语义 `<table>` + `table-fixed`，列头是唯一的字段说明（名称 / 开发者 / 安装量 / 版本 / 操作）；整列无数据时整列不渲染（`PluginMarketView` 的 `showDownloads`），不用一列「—」占位。开发者列的头像是该账号的真实 GitHub 头像（`githubAvatarUrl`），加载中或取不到时回落到同一配色的首字母瓷砖，不出现破图。
- **官方身份用紫色品牌徽标，工具栏下拉同时承担人群范围**：市场表开发者列在 `githubLoginFor` 解析出的账号等于官方账号时（`isOfficialPlugin`，账号 `zhukunpenglinyutong`，author 或 repo owner，大小写不敏感），整格只渲染紫色「CCGUI官方插件」徽标（`status-purple-background` / `status-purple-text`；紫色专属官方，不与中性类型徽标、lime「已安装」混用）——官方插件的账号是隐含信息，不再重复头像与（被截断的）用户名；详情页右栏 `AuthorChip` 同一条判定，徽标整块是按钮（`title` 报出目标主页），点击打开该官方账号主页，第三方插件才展示可点的头像+名称。工具栏下拉（`sortLabel`）语义混合：`综合排序` / `下载量` 显示全部、只是排序不同；`CCGUI官方插件` / `社区插件` 只保留该类并按下载量排序（`sortPlugins` 内 `pluginMatchesAudience`）。空状态的「清除筛选」要把下拉一并复位回 `综合排序`。
- **开发者只在能落到真实账号时可点**：插件详情页右栏的「开发者」用 `githubLoginFor({ author, repo })` 判定身份——索引 `author` 是 GitHub 账号（或回落到 repo owner）时，整块头像+名称是可点按钮，点击走 `openExternal` 打开 `https://github.com/<login>`，并把目标主页写进 `title`；官方徽标同理指向 `OFFICIAL_PLUGIN_LOGIN`；解析不出账号时保持纯文本，不猜主页地址（`PluginDetailPage.tsx` 的 `AuthorChip`）。
- **带背景的块在 flex 列里必须自适应宽度**：右信息栏 `RailRow` 是 `flex flex-col`，默认 `align-items: stretch` 会把任何块拉伸到整栏宽——带背景的徽标不加 `w-fit` 就变成整行色块。所以 `OFFICIAL_BADGE` 带 `w-fit`，可点的头像+名称块用 `flex w-fit max-w-full`。长文本靠内层 `truncate` 收窄，不靠父级的拉伸。
- **时间只说数据源里有的**：插件详情页右栏的「最近更新时间」只取索引 `plugins/<id>.json` 的 `updatedAt`（上游 Release 发布时间，`indexUpdatedAt` 解析后按当前语言格式化）；条目没有该字段就不渲染这一行，不用本机安装时间顶替，也不用「—」占位。
- **插件素材可选、缺失不占位**：插件图标取索引 `icon`（市场行、详情页头部、已安装行共用 `PluginAvatar`），加载中或取不到时回落同一 id 的确定性渐变首字母瓷砖；详情页效果图取索引 `screenshots`，空数组整个图集不渲染（`PluginScreenshotCarousel`），单张加载失败只在该槽位显示占位文案。不出现破图，也不用「—」占位。
- **大图预览必须有三条出路**：截图放大层（`PluginScreenshotCarousel` 的 lightbox，走 `ModalShell`）同时支持点空白背景、按 Escape、点右上角 `X`（`fixed right-5 top-5` 的 36px 圆形浮标，`aria-label` / `title` 为「关闭大图」）关闭。背景点击依赖 `ModalShell` 把 `isDismissable` 写在 `ModalOverlay` 上：react-aria 的 `useOverlay` 默认 `isDismissable = false`，`useModalOverlay` 只读 ModalOverlay 的同名属性，写在里层 `Modal` 上会被忽略（开发态有警告），表现为「点空白关不掉」。`X` 锚在视口角而不是图片角：效果图宽高比不定，锚图片要么盖住角落内容，要么随图片漂移。回归：`PluginScreenshotCarousel.test.tsx`。
- **插件面板页签只给图标**：聊天右侧面板页签条（`ChatPanelHeader.tsx`）里，插件页签（registry id 前缀 `plugin:`）只在 `PillTab` 的图标槽渲染 16px 图标，插件自报的 `label` 只作 `title` 与 `aria-label`（指针悬停 / 读屏可见，页签条里不占文字宽）；内建「文件 / 变更」保留图标+文字。插件没注册 `icon` 时回落同一插件素材（manifest 图标经 `plugin_read_artwork` → 市场安装会把索引品牌图按该相对路径落到插件目录，离线可用）→ 确定性渐变首字母瓷砖，与插件市场同一条链（`PluginPanelTabIcon.tsx`）。
- **设置页插件条目用插件自己的品牌图**：设置页导航（`SettingsPage.tsx`）里每个插件 section（registry id 前缀 `plugin:`）的 16px 图标，插件注册了 `icon` 就用它；没注册时回落该插件 manifest 的 `icon`（经 `plugin_read_artwork`，与面板页签、插件市场同一条素材链），只有插件没有品牌素材时才用共用的 `layout-grid` 兜底。这里不画市场同款渐变首字母瓷砖：导航栏其他行的图标都是单色 lucide，彩色瓷砖会喧宾夺主，没有真实素材时中性宫格才是这一列的基调（`PluginSettingsNavIcon.tsx`）。回归：`SettingsPage.test.tsx`。
- **页头文字按钮的两种禁用分开**：插件中心页头（`PluginHub.tsx`）同一种文字按钮分两个禁用语义——「进行中」用 `disabled:cursor-wait`（`HEADER_BUTTON_BUSY`），「前提不满足」用 `disabled:cursor-not-allowed` + `opacity-50`（`HEADER_BUTTON_BLOCKED`），且后者必须给 `title` 说明缺什么（如「创建插件」在没有工作区时不可点）。等待态不能用来表达「你还没准备好前提」。
- **跳转后必须真的给光标**：从插件中心/浏览器/文件切回聊天（「创建插件」「新建会话」）时，输入框要真的获得焦点——中心面用 `.invisible` 切换，隐藏元素上的 `focus()` 会被浏览器静默忽略（fixture 实测：切换到可聚焦要 ~250ms）；统一走 `src/features/chat/focus-composer.ts`，它在时间窗内逐帧重试，并在焦点落到可见输入框时立即停手。**预填草稿的光标由我们自己落位**：草稿恢复会重建 editable 的 DOM，浏览器手里的插入点随之消失，随后 `focus()` 会把光标搁回内容开头；`Composer` 的外部 value 同步（`replaceEditableText`）在重建后把插入点放到文本末尾，用户可直接接着敲需求。回归：`tests/browser/creator-jump.html`（断言输入框内容是预填原文、光标在文本末尾）、`ai-chat-composer.test.tsx`。
- **对话区分屏（Trellis 式）**：中心区在分屏开启时按递归树渲染分屏格（`src/features/chat/split/tree.ts` 的 `layoutGeometry` 把树摊平成绝对定位矩形，增删格子只改坐标、不换组件层级，已挂载的对话不重挂）；`root === null` 就是原来的单栏（无格子标题栏），只剩一格自动回单栏。入口：从侧栏会话行、或从页签条里的会话页签（向下拖出页签条约 24px 即交接给分屏层，横向拖动仍是排序/`use-tab-drag-reorder`）拖到中心区（**边带 = 在该方向切分**，**中心 = 放入/替换**；拖动的是已分屏会话时中心是移入、边带是整格搬家；拖动格子标题栏到另一格是整格移交、中心是内容互换）、格子标题栏的「向右 / 向下分屏 / 关闭这一格」、侧栏会话右键「向右 / 向下分屏」（等价于把该会话放到聚焦格的对应边）、页签条右键「退出分屏」。**聚焦格 = 页签条高亮的那条对话所在的格子**：点格子任意处即聚焦并激活其会话，点侧栏会话若已在分屏里就聚焦那一格、否则替换聚焦格的内容（空格子是被替换的目标，不抢焦点）。每个格子有自己的输入框、队列与运行状态（`send` / `queueMessage` / `interrupt` / `loadEarlier` / `moveQueued` 等按格子会话定向，授权 / 问答 / 计划审批卡从 `SessionScope` 取本格会话 key，`composerBridgeRef` 把「聚焦输入框 / 插入 @path」解析到聚焦格）；`/mcp` 面板是全局单例，只在分屏层挂一次。拖动分隔条改比例，两侧各保留最小 220px（纵向 140px），超过就夹住；拖动与拖拽落点提示期间关掉位置过渡。布局持久化在 `localStorage`（`ccgui-next.splitLayout:v1`），恢复时校验结构与会话；页签被关掉的会话，它所在的格子一起消失（不额外关会话），回到单栏时清掉持久化。回归：`split/tree.test.ts`、`split/store.test.ts`、`split/SplitLayout.test.tsx`、`use-tab-drag-reorder.test.tsx`（页签横向排序 / 向下交接 / 交接被拒回落）、`tests/browser/split-layout.html`。
- **激活哪一个面，哪一个面就必须真的在视**：中心区同一时刻只有一个面在视（对话 / 文件 / 浏览器 / 插件页签 / 插件中心 / 任务工作台 / 版本更新说明 / 差异），互斥靠各激活入口维护（`ChatCenterPane.centerSurfaces` 只按布尔量判定可见性）。新建会话（侧栏、页签条 `+`、快捷键）、工作区行 `+`、点击会话线程、新建浏览器、打开文件（文件树/搜索/插件桥）以及插件的 `openCenterTab` / `selectSession`，在激活自己的面之前必须清掉其他面（`src/features/chat/center-surfaces.ts` 的 `dismissCenterSurfaces`；文件侧是 `files/store.ts` 的等价清场，先清后设 `activeFilePath`），否则页签条已经高亮到新页签、画面还停在上一个面。回归：`use-chat-sidebar.test.tsx`、`files/store.test.ts`。
- **更新说明页签与浮层提示各管一摊**：更新检查发现新版本时，除右下角浮层提示（`UpdateToast`）外还自动把发布说明开成中心页签（原生单实例，`useReleaseNotesTabStore`，模式同插件中心 / 任务工作台），排在页签条最尾；状态栏版本号按钮与命令面板「查看版本更新说明」（`builtin:openReleaseNotes`）打开的是同一个页签。浮层「稍后」只收起待更新状态与提示，页签里的说明继续可读（`notesRelease` 快照不随 `dismiss` 清空）。页签正文优先渲染更新清单的 `notes`（新版本自带的单语 markdown），没有时回落本地 `CHANGELOG_DATA` 里**同版本**条目（双语排序，markdown 映射就在 `ReleaseNotesPane.tsx` 内），两者都没有时明说「这个版本没有附带更新说明」——不把相邻版本的说明挂在当前版本标题下。页签是最弱的单实例面：自动弹出时不抢已在视的插件中心 / 任务工作台（`centerSurfaces` 的优先级）。
- **更新页签的页头就是更新入口**：发现新版本时给「立即更新」，任何时候都能就地「检查更新」。检查是刷新型动作，走 §4.1 的转圈 → 对号，**检查失败（store 的 error 阶段）不出对号**（`useActionFeedback` 的 `isFailure`）；检查中与下载/安装期间按钮禁用，不重入。结果行与设置页（`UpdateSection`）共用一份文案（`useUpdateDescription`）：检查中是「正在检查更新…」，已是最新给「当前已是最新版本 · 最新版为 vX（日期 发布）」——日期用清单的 `pub_date`，按当前语言格式化，取不到日期就只说版本；失败行用 `role="alert"`，重试就是同一个「检查更新」按钮，不另开第二个按钮。检查更新不是列表重新读取，故不进 [§7](#7-刷新入口清单)。按版本翻页的「版本记录」弹窗与本地历史翻页已随页签上线下线（页签只展示本次发现 / 最新一条）。回归：`ReleaseNotesPane.test.tsx`、`UpdateSection.test.tsx`、`app-status-bar.test.tsx`。
- **升级后首启自动宣布新版本**：应用版本比上次运行真的前进了、且本地 `CHANGELOG_DATA` 里有这个版本的条目时，首启自动把版本更新说明开成中心页签并标记未读（`src/features/update/upgrade-announcement.ts`；上次运行的版本记在 `localStorage` 的 `ccgui-next.lastSeenAppVersion:v1`）。**只在首次升级后展示**：首次安装只写基线不弹（没有可对比的旧版本），版本没变、降级、版本号认不出（预发布后缀之类）、本地没有该版本条目都不弹，且基线照样前进，不会每次启动重来。未读标记是两处：页签条上的强调色圆点（`SessionTab` 的 `unread`，自带可访问名「新版本」）+ 页头版本号旁的「新版本」胶囊；用户关掉页签即视为已读，两处标记一起消失。版本号与正文必须同源——未读标记指向的版本号与本地条目的版本号是同一个（`ReleaseNotesPane` 里 `unreadVersion` 参与版本优先级），不拿最新一条顶替。更新检查发现的待更新版本不写未读标记：那个场景已经有浮层提示与「立即更新」。回归：`upgrade-announcement.test.ts`、`ReleaseNotesPane.test.tsx`、`use-chat-tabs.test.tsx`、`session-tab-strip.test.tsx`。
- **详情页的滚动契约**：`lg` 上右信息栏 sticky 之外还要有高度上限和自己的滚动（`PluginDetailPage.tsx` 的 `RAIL`：`lg:max-h-[calc(100dvh-10.5rem)]` + `lg:overflow-y-auto`）——权限展开后信息栏可以比窗口高，只 sticky 不限高会把它压在视口里，「链接」等末尾行要把左侧 README 滚到底才看得到。左栏 README 的代码块由 `prose-plugin-readme pre`（`src/index.css`）自己横向滚动：单行超长命令在正文列内滚动，不允许画到右信息栏上。
- **插件权限必须自称归属**：插件详情页右栏的权限行标签是「权限（CCGUI权限）」（`plugins.hub.permissionsTitle`）——只写「权限」会被读成电脑系统权限，括号里的归属是必需的，不是可选修饰；中英文同步（`Permissions (CCGUI)`）。该行的 `permissionsEmpty` / `permissionsCount` 与列表项语义不变。不要与聊天输入框的引擎权限模式（`plugins.hub` 之外的 `permissions` / `permissionLabel`）混用同一处修改。
- **「链接」三项各带目标图标**：插件详情页右栏的仓库 / 发布记录 / 问题反馈在文字前各给一个 14px（`size-3.5 shrink-0`）lucide 图标——GitHub 标记（`github`）、发布标签（`tag`）、issue 圆点（`circle-dot`），三个目的地不读文字也能分开；图标 `aria-hidden`，可访问名仍只有链接文字。文字后的 `square-arrow-out-up-right` 保留：图标说明去哪儿，箭头说明会离开应用，两者不互相替代（`ExternalLink`）。回归：`PluginHub.test.tsx` 详情页用例。
- **浮动滚动浮标方向跟随滚轮**：聊天时间线的浮动控件（`ScrollControl.tsx`）只在用户滚轮后出现——向上滚显示「回到顶部」（`ArrowUp` / `chat.backToTop`，点击暂停跟随后平滑滚回顶部），向下滚显示「回到底部」（`ArrowDown` / `chat.backToBottom`，点击恢复跟随并平滑滑向尾部，落定后再硬钉一次吸收动画期间长高的内容）；仅在内容不足一屏、已在底部（距底 100px 内）或滚轮停下 1.5s 后隐藏。`scroll` / `resize` 只负责隐藏、从不主动显示，所以流式钉底不会闪出浮标；平滑滑向尾部的整个过程中自动钉底让位（`use-scroll-follow.ts` 的 `smoothPinRef`），避免中途一次流式刷新把过渡掐断；`prefers-reduced-motion` 下两侧都改为瞬时跳转。
- **可折叠分组标题的箭头尾随标签**：设置页导航（`src/components/application/settings/settings-shell.tsx`）里可折叠分组的标题行是「标签 + 右侧箭头」——箭头只占行尾，标题文字留在与静态分组标题（如「插件」）相同的左侧内边距列上，而不是被头部箭头推进条目图标列；展开只转箭头（`rotate-90`），`aria-expanded` 同步。
- **行内只画「有副本」的引擎**：能力扩展 → Skills 行的引擎同步态只渲染真有副本的引擎图标（`TargetEngines`，`src/features/skills/components.tsx`）：彩色=已同步、右下角红点=副本丢失（orphan，点它即重新同步）；点已同步图标会移除该引擎副本（未纳管技能自己目录里的副本除外，它禁用取消并在 `title` 说明「你自己的本地副本；应用不会删除它」；这个禁用**只改光标与 `title`，不降图标透明度**——半透明图标读起来像副本丢了或渲染坏了，而这里要说的恰恰是「有副本、只是不能在这里删」，透明度只留给进行中的动作）。没有副本的引擎**不占行内位置**——一份技能在 13 个引擎里只剩 1~2 个图标，而不是铺一地淡图标；未安装且无副本的引擎不渲染（后端 `available:false`），但已有副本或副本丢失的引擎必须保留，否则清理路径就消失了。「加一个引擎」在详情面板的「同步到」里做，未纳管技能的「纳管」也只在那里（行内不挂这个按钮：本地技能多的时候列表右侧会排满按钮，而且纳管是低频的一次性动作，不配和同步态图标抢位）。
- **发现页先让人看懂再让人装**：skills.sh 的搜索/热门只返回 name / repo / installs（描述字段后端固定为空串），行主体点开详情（`SkillDiscoverDialog.tsx`）按需调 `remote_skill_content` 回仓库读 `SKILL.md`——列表不预取，几十行 × 两个 GitHub 请求会直接撞限流。详情先给 frontmatter 描述与正文，再看安装按钮；读不到时给「仓库里没有这个技能的 SKILL.md」的说明 + 仓库入口 + 重试，不把后端英文原文当用户文案。id 与仓库目录名不一致时按「同名 / 去掉仓库前缀 / `:` → `-`」对齐（`vercel-react-best-practices` → `skills/react-best-practices`），对不上报 `not_found`，不拿别的技能正文冒充；安装走同一套对齐规则（`resolve_existing_skill_dir`），否则这些条目会死在「SKILL.md not found」。没有描述时行里第二行就是 `owner/repo · 安装数`，不再把仓库重复贴两遍。图标是行按钮的兄弟节点，点它不会顺便打开详情面板；每个按钮带 `aria-pressed`（synced 为 true）与 `title` / `aria-label`（「{{引擎}} 已同步 / 副本丢失 / 无副本」），不把颜色当唯一信息。
- **配置态与运行时态分开表达**：能力扩展 → MCP 页把「配置已启用」（CLI 配置文件里的状态）与「运行时已连接」（某次会话实际加载的服务）拆成两个清单：运行时条目必须带来源会话与采集时间，没有会话 / 引擎不支持查询时用状态文案说明原因，不显示成「没有服务」。配置条目里，不可安全写入的来源只渲染带 `title` 原因的锁图标（`src/features/mcp/McpSection.tsx`），不渲染不可用的开关；开关只对已验证写入语义的来源开放。
- **MCP 页要显式表达「这个 CLI 支不支持」**：引擎选择行列出后端 `ENGINES` 里的全部引擎（含未安装、含不内置 MCP 的），引擎级状态由 `support` 字段给出——`native` 正常展示清单，`plugin` 说明 MCP 由插件提供（dsh 列出 profile 里的 `dsh-mcp-client` 实例），`none` 只给「未内置 MCP」说明、不渲染空清单（`pi` 属于此类，不为它伪造来源）。只读原因用可本地化的原因码（`mcp.readonlyReason.*`，缺失时回落后端字面文案）。清单为空时列出本页读取的来源文件（`sources`，含尚未创建的并标注「尚未创建」），把「没配」与「不支持」分开。引擎支持深链 `#/settings?page=mcp&engine=<id>`（`engineIdFromHash` 从 hash 读取，区块在 Router 外也能渲染）。回归：`McpSection.test.tsx`。
- **引擎选择器与 Skills 同形**：MCP 页的引擎行用与 Skills 相同的 `Chip`（`src/components/base/chips/chip.tsx`，两处共用）+ `EngineIcon`（12px）+ 品牌名，有配置时在名字后跟条数；不用蓝色 PillTab 条——两个「能力扩展」页面的引擎筛选应该长得一样。范围筛选（全部 / 配置 / 运行时）也用同一颗 Chip。
- **`/mcp` 面板与设置页同源**：输入框的 `/mcp` 既是 `/` 选择器里的内置行（`app-commands`；用户自定义同名目录命令优先），也是直接提交的命令；点该行或提交都打开 `McpCommandPanel`，按当前会话引擎列出配置清单与运行时状态。数据与设置页共用同一个 `mcp_inventory` 调用（`useMcpInventory`），两处不存在第二份口径；面板提供刷新（§7 登记）、可写来源的开关、连接检测、条目详情弹窗与「在设置中管理」深链到对应引擎页签（`openMcpSettings`）。引擎不支持 MCP 时面板同样只给说明。回归：`McpCommandPanel.test.tsx`。
- **连接状态由本应用显式检测，打开页面即跑，并带缓存与并行上限**：面板与设置页出现时自动开跑（`useAutoProbe`），但只针对「启用 + 可检测 + 没有新鲜结果」的条目，指纹由「启用条目的 id + 配置哈希」组成，所以重复打开只吃缓存、配置一变只补变了的那几条。检测会按配置真的启动 stdio 服务（`npx` 可能触发下载）或连远程地址，做 `initialize` + `tools/list` 握手后立即结束进程（整组杀，不留孤儿子进程），状态落在行内徽标：已连接（绿色，带工具数）/ 需要登录 / 连接失败（原因在 `title` 与详情里），结果带检测时间（标题行「状态更新于 …」）、耗时、服务名与工具名（`probe-ui.tsx`）。新鲜度窗口 `PROBE_TTL_MS` = 3 分钟（`probe-store.ts`），窗口内自动检测直接复用，工具栏「检测全部」是强制重跑；同时最多 `PROBE_CONCURRENCY` = 4 个在飞（stdio 启动是 I/O 等待，串行太慢，全并行会同时拉起一堆 npx）。本机回环地址不走环境代理（`HTTP_PROXY` 会把 127.0.0.1 请求变成 502）；`${VAR}` / `${VAR:-default}` 按 CLI 习惯展开；返回缺字段的响应不当作已连接（边界校验）。这与运行时分区（CLI 会话自报的连接状态）是两个概念，页面上分开表达。回归：`probe-store.test.ts`、`McpSection.test.tsx`、`McpCommandPanel.test.tsx`。
- **Claude 的用户 / local 来源可以就地启停**：启用/停用写 `~/.claude.json` 的 `projects[<工作区>].disabledMcpServers`（与 Claude Code TUI 的「停用（本项目）」同一把开关，已用 `claude mcp list` 对拍：列表显示 ⊘ Disabled），不往服务定义里塞 `enabled`；没有活动工作区时该来源降级为只读（`mcp.readonlyReason.needs_workspace`）。工作区键优先按原样匹配，再回退 `canonicalize`（Claude Code 用 realpath 作键）。
- **禁用目标不能谎报**：Skills 详情里的目标复选框对只读来源（内置 / 系统 / 插件）禁用并同时给出只读原因文案（`skills.readonly.*`），不用静默过滤把只读来源「藏掉」。移除操作要分开「已删除」与「保留了你自己目录里的副本」（后端 `kept`）：后者不能报成「已移除」，否则刷新后图标还在，自相矛盾。
- **多引擎列表自带滚动，底部动作必须留在框内**：Skills 详情（`SkillDetailDialog.tsx`）的「同步到」最多 13 个引擎，整页内容（描述 / 属性 / 活动情况 / 同步到 / SKILL.md）放在同一个滚动体里，同步列表自己再限高滚动（`max-h-[13rem]`），「从所有 Agent 移除 / 更新 / 关闭」固定在框底——引擎变多不能把底部动作推出可视区。
- **终端路径链接用修饰键点击才唤起文件管理器**：终端输出里的绝对路径（`src/features/terminal/links.ts`）悬停仍有下划线与手型，但普通单击不再直接打开——只有 macOS `⌥`+点击、Windows/Linux `Ctrl`+点击才 reveal（`holdsRevealModifier` 从 xterm 传来的 `MouseEvent` 取修饰键；非 mac 选 Ctrl 与 Windows Terminal / GNOME Terminal 的开链习惯一致）。理由是选中文本、点回窗口很容易碰到链接，无修饰直接唤起访达的干扰太大。macOS 同时把 xterm 的 `altClickMovesCursor` 关掉（`TerminalView.tsx`）：同一个 `⌥`+点击否则还会把 shell 光标挪到点击处；Windows/Linux 保留该功能（那里的 reveal 手势是 Ctrl）。右键菜单里的「在访达中显示」不受影响——显式动作不需要修饰键。回归：`links.test.ts` 的修饰键用例。
- **分支选择器列远程分支并标「远程分支」**：变更面板与状态栏的分支列表（同一份 `git_branches` 数据）在本地分支之后列出 remote-tracking 分支（`origin/x`），行尾挂中性徽标「远程分支」（`git.remoteBranch`）——刚 fetch 到、本地尚无同名分支的远程分支必须可搜可切，与 VSCode / CLI 一致。选择远程分支不直接进入 detached HEAD：后端物化为同名本地跟踪分支（已存在则切到它，绝不以远程 tip 覆盖本地提交）；`origin/HEAD` 这类符号引用不进列表。列表仍按「本地在前、远程在后」分组，搜索仍是子串匹配。回归：`git.rs` 的 `branches_list_*` / `checkout_remote_branch_*` 用例、`ChangesPanelHeader.test.tsx`。
- **Worktree = 侧栏子工作区**：workspaces 表以 `kind="worktree"` + `parentId` 表达子工作区（`worktreeMetaOf()` 从 `meta.worktree` 读分支/PR 元数据），侧栏把它挂到父仓库行的「WORKTREES · n」分组内（`repo-tree.tsx` 的 `WorktreeGroup`）：子行主名是分支名（目录名进 tooltip），可展开各自的会话线程（展开态复用侧栏持久化展开集），分组整体也可折叠（折叠集存在 worktree store 的 localStorage）。分组与子行两层的展开/收起都走 [§2.4](#24-展开--收起动效) 的 `SidebarDisclosure` 高度动画。行内徽标：「PR#n」（仅从 PR 创建时，`status-purple-*`）。子行折叠且名下有会话流式中时，行内聚合显示同一套 `sidebar-thread-status` 呼吸点（全部流式会话都在退避重试则降为静态点），展开后让位给各线程行自己的状态点，两层不同时出现。父行不可见（已归档/已移除）时子行降级为普通顶层行，不丢入口；子行悬停出现 ＋（`chat.newSession`），直接在该 worktree 目录下开新会话（复用工作区行的 `onNewSessionInWorkspace` 链路）。分组只在有子项或有进行中创建时渲染，首个创建入口在工作区右键菜单「新建 Worktree…」；创建对话框三来源 Chip 顺序为「新分支（默认）/ 已有分支 / 从 PR 创建」。「新分支」的默认 base 是父工作区当前检出分支（取自 git store 的实时 status，不用会过期的列表标记，`defaultBaseRef()` 是唯一规则来源）——分支从手头这份工作接着往下开，与裸 `git worktree add -b` 取 HEAD 一致；当前分支是 main/master 时改用远程同名分支（本地 main 可能落后，远程 base 后端会先 fetch），detached HEAD 或该分支已不存在时落回「origin/main → origin/master → main → master → 任意远程 → 首个分支」的兜底顺序，用户手选后不再被晚到的 status 改写。回归：`WorktreeCreateDialog.test.tsx` 的默认 base 用例与 `pr-input.test.ts` 的 `defaultBaseRef` 用例、`use-chat-sidebar.test.tsx` 的挂载/降级用例、`ai-chat-sidebar.test.tsx` 的子行 ＋ 与分组折叠用例、`tests/browser/sidebar-collapse.html`。
- **Worktree 目录丢失与锁定要明说**：后端 `git_worktree_list` 解析 porcelain 的 `prunable` / `locked` 属性。`prunable`（目录已从磁盘消失）的子行渲染「目录已丢失」徽标（`status-rose-*`，原因进 `title`）；`locked` 的 worktree 在右键菜单里「删除 Worktree…」禁用并给出原因（对齐「禁用目标不能谎报」），删除对话框打开时同样复检。回归：`git_worktree.rs` 的 porcelain 用例。
- **⌘L 面板的检索统计行**：内容 lane 存活时（查询 ≥ 2 字且「内容」筛选开启），输入框下方常驻一行 `role="status"`：防抖与请求期间「正在检索…」，完成后「耗时 {{time}} · 共检索 {{total}} 条消息」，失败给「检索失败」（错误色）；三种状态共用一行，不从上一句查询留数字下来。`elapsedUs` 只计后端查询本身（FTS/LIKE 扫描 + 片段构建，`history/search.rs` 的 `search()`），`pending_count` 与语料 `COUNT(*)` 这两个看板查询在计时外；`total` 是当前 `session_messages` 条数（正在建索引时另按 `pending` 提示，不把二者相加）。时长文案由 `formatSearchDuration` 统一：< 10ms 保一位小数（`0.4 ms`），秒内取整毫秒，跨秒两位小数秒。回归：`session-search-palette.test.tsx`、`search.rs` 的 `total_messages` 断言。
- **设置页搜索要搜到页面里的行，命中带路径、跳转后高亮**：左导航搜索框（`src/components/application/settings/settings-shell.tsx`）分两条 lane：「命中行」lane 按目标页分组（组标题=页面名，行内两行是「行标签 + 所在卡片」，连起来读就是路径 `通用 › 外观 › 主题`），点选或回车打开该页、滚动到那一行并给行画 1.2s 内侧 focus ring（`settings-rows.tsx` 的 `SettingsRow anchor` + flash context）；「命中页面」lane 保留原来的页标题子串过滤，两条 lane 都空才显示「没有匹配的设置」。行索引是**声明式**的（`src/features/settings/settings-search.ts` 的注册表 + 内置页清单 `builtin-search.ts`，跟着页面在 `sections.tsx` 一起注册）——不预渲染页面扫 DOM：`GeneralSection` 挂载就读设置、`PetSection` 还会拉宠物列表，插件页是任意代码，隐藏挂载会带来真实副作用。行藏在页签或折叠卡片后面时，索引项带 `activatorAnchor`：shell 先把那个页签/标题点开（`aria-pressed` / `aria-expanded` 已为真时不点，不会把它关回去），再等行出现——命中「公网访问」里的行或 dsh 折叠卡里的行都不会落在没显示的地方；目标自己就是页签时（提示词、发现）同样写法，命中即选中该页签并高亮它。内置页清单目前覆盖：通用 / 桌面宠物 / 网络代理 / 快捷键 / 检查更新 / 内测功能 / 性能诊断 / Web 访问 / 11 个 CLI 引擎页逐行索引；CLI 的同一行在 11 个引擎页都有，命中按引擎分组（启用中的引擎本就排在前面）。列表类页（工作区、Skills、智能体与提示词）索引的是真正的设置项——分组/项目/已授权目录三段与各页页签；纯用户数据的页（归档管理、用量、关于）只靠页名进入，搜它们的内容是数据搜索、不是设置搜索。不翻译的文案（品牌名 `CC GUI`）走 `labelText`；平台不存在的行不入索引（原生 Windows 标题栏、web 端不渲染的已授权目录与 Skills 页签；Windows 浏览器也不展示标题栏/重启控件，不调用 Tauri 窗口 API）。匹配是「行标签 / 所在卡片 / 别名（`keywords`）」的大小写不敏感子串（卡片名可搜是有意的：`外观`、`行为` 是用户记得的名字，命中行的第二行正好解释了为什么命中），结果行标签里的 i18next 计数占位符会被去掉（`管理历史记录 ({{count}})` → `管理历史记录`）。页面往往是异步画出行的（要等设置读回），所以跳转后要等锚点出现再滚动（MutationObserver + 3s 放弃），高亮由行自己按当次锚点渲染，不会「跳到空处」；`prefers-reduced-motion` 下滚动改为瞬时。回归：`settings-search.test.ts`、`builtin-search.test.tsx`、`settings-shell.test.tsx`。

- **界面缩放与字体设置一处存储、多处入口**：设置 → 通用 → 外观的「界面缩放」与状态栏 ± 按钮、缩放快捷键（⌘= / ⌘- / ⌘0，快捷键页可改）读写同一份 localStorage 百分比（`src/lib/zoom.ts`，50–200、步进 10），经 `ccgui:zoom-change` 事件互相同步，任一入口改动其余立刻跟上；应用走 Tauri 原生 webview zoom，重启由状态栏启动时重放。「界面字体 / 代码字体」（`src/features/settings/font.ts`）持久化在 AppSettings：`fontFamily` / `codeFontFamily` 存模式（空 = 「系统默认」，含旧 `system` 值，即内置 Inter / JetBrains Mono 加系统回退；`custom` = 上传的字体文件），`fontFile` / `codeFontFile` 存该文件绝对路径；应用方式是覆盖根元素 `--font-inter` / `--font-mono-source` 变量（聊天代码块与内置终端随 `--font-mono-source`，终端经 `ccgui:font-change` 事件热更 `term.options.fontFamily` 并重新 fit），bootstrap 首帧前从 localStorage 镜像预应用避免换字闪烁。自定义模式 = 下拉（只有「系统默认 / 自定义」两项）选「自定义」后右侧出现文件选择按钮，点击唤起原生字体文件对话框（TTF/OTF/TTC/WOFF/WOFF2），选中的文件经 Rust `read_font_file` 读取（校验字体魔数与 64 MB 上限，base64 回传）后用 FontFace API 注册为固定字节性家族名（`CCGUI Custom UI/Code Font`，重选替换旧 face），加载完成再触发 `ccgui:font-change` 让终端按真实字体重新量度；读取失败（不存在 / 过大 / 非字体）显示本地化错误并保留原选择，不落半成品设置。路径持久化：切回「系统默认」不清除已上传文件，再次选「自定义」直接重新应用（无需重选）；文件被移走/删除则静默回退到字体栈里的后备字体，设置不丢。旧 `system` 值与文件选择器之前的已安装字体名统一归并到「系统默认」（模式归一化，根变量随之移除），不再按字体名渲染。Web 访问模式不提供自定义（无原生对话框，且 web 桥不暴露任意文件读取），文件选择器与「自定义」选项只在桌面端渲染。宿主字体栈（`--font-sans` / `--font-mono` / `--default-font-family` / `--default-mono-font-family`）在 `theme.css` 的 `:root` 里额外以**无层**声明重推一次：插件 bundle 注入在 `@layer ccgui-plugins`（层序在 `theme` 之后），自带 Tailwind 构建的插件会输出 `--font-sans: var(--font-sans-host), …`，而它自己又声明 `--font-sans-host: var(--font-sans, …)`，两者成环使计算值为 guaranteed-invalid，preflight 回退到 `-apple-system`，界面/代码字体设置静默失效（kimi-lb 实测）；无层声明胜过所有 @layer，插件不能再改写宿主字体栈（`@theme` 里的同名定义仍保留，供实用类生成）。回归：`font-settings.test.tsx`、`builtin-search.test.tsx` 行索引用例、`plugin-ui-tokens.test.ts` 无层重推守卫、Rust `fonts::tests`。

- **文件 Markdown 预览用 Streamdown 渲染**：`MarkdownPreview.tsx` 用 Vercel Streamdown（`mode="static"` + `code`/`math`/`mermaid`/`cjk` 插件），不再是裸 react-markdown 加手写标题样式（旧预览的 GFM 表格渲染成无边框纯文本）。它的 shadcn token（`bg-background`、`text-muted-foreground`、`border-border` 等）在 `src/styles/globals.css` 桥接到语义 token（`:root` 映射 + `@theme inline` 导出、`@source` 扫描 dist），暗色随 `.dark` 翻转，不另写 `dark:`。表格/代码块/图表的复制、下载、全屏按钮文案走 `files.markdown.*` i18n；外链一律 `openExternal` 交系统浏览器（内置 link-safety 弹层关闭，避免双重确认）；本地相对图片仍解析到 Markdown 文件旁的真实路径（`resolveMarkdownImageSrc`）。Mermaid 图滚入视口才渲染（IntersectionObserver 懒渲染），离屏留白是设计行为；编辑预览用 deferred 草稿整篇重解析，不逐键击卡顿。回归：`tests/browser/markdown-preview.html`。

- **会话标题：手动 > 自动 > 原标题，手动标题即锁**：侧栏、页签、搜索等显示点一律是 `customTitle || title`；原生端在 `list_sessions` / 会话搜索 / Leader 归档查询里已把 `title` 换成「自动标题 ?? 首条消息标题」，前端不再另做判断。自动命名在设置 → 通用 → 行为的「自动命名会话」开关下（`autoTitleEnabled`，默认关闭；说明写明通过所选命名来源的当前渠道或原生配置生成标题、消耗对应订阅额度或渠道用量、手动标题不会被覆盖）。「命名模型」仍为一个下拉：跨来源的条目用来源和原始模型 ID 联合标识，一次选择同时保存 `autoTitleEngine` 与 `autoTitleModel`，不同来源的同名 ID 不冲突；旧配置缺来源时保留 Claude Code / Sonnet。目录按已安装且启用的来源读取：Claude 使用原生别名和已登记自定义模型，Codex 使用原生模型目录，Pi 只使用禁扩展探针返回的已认证模型，不把未认证配置或「No models available」诊断当成可用模型。「命名 effort」（`autoTitleEffort`，Claude 缺省为 xhigh，其他来源缺省为 low；显式保存的档位优先）按条目能力显示：Claude 五档、Codex 六档、Pi 原生五档；旧 ultra 在 Claude/Pi 兼容为 max。两项仅用于自动命名及重命名弹窗的「生成标题」，不改写普通聊天模型、effort 或开关；在开关关闭时禁用而不隐藏，三行都登记在 `builtin-search.ts`。Haiku、旧模型及未确认能力的自定义模型禁用 effort；后台省略不支持的参数，保存的档位保留以便切回。已保存来源或模型消失时保留并显示「不可用」，仍能改选其他可用条目，不自动改成 Claude 或另一个模型；目录加载失败禁用选择并保留原值，保存失败显示原有错误行且不显示未保存的新选择。旧配置缺字段仍为关闭 / Claude / Sonnet / xhigh，格式错误不使其他设置丢失；读取不自动启用功能。命名请求不创建聊天记录、不提供工具、hooks、MCP 或项目上下文：Claude 保留隔离 CLI 调用；Codex 使用无 thread/turn 的原生认证读取和纯 Responses 请求（`tools=[]`、`store=false`），按原生有效配置核对渠道/认证与 workspace 路由；Pi 使用无会话的隔离 print 调用并严格核对最终事件。无法忠实执行的来源或认证格式明确失败，不向其他供应商回退。存在手动标题时自动命名不覆盖它；清除手动标题（`rename_session` 传空串）即交还自动命名。重命名会话用专用弹窗 `RenameSessionDialog.tsx`（不再走通用 `PromptDialog`），三条规则：（1）**未改动不保存**：预填 `customTitle || title`，提交前 trim，与预填相同就直接关闭、不调 IPC——旧弹窗原样确认会把自动/原标题写成手动标题，等于悄悄锁死自动命名（判定在 `renameIntent`）；（2）**留空恢复自动命名**：有手动标题时清空确认 = 清除手动标题，没有手动标题时清空视为未改动；输入框下方常驻说明这一点；（3）**「生成标题」**（`suggest_session_title`，用户显式触发，不受开关与手动标题锁影响，只返回建议、不保存标题或跳过轮次基线；可能刷新派生的历史索引）：进行中按钮禁用、图标换成 `Loader2`（`animate-spin` + `motion-reduce:animate-none`，标签文字不变、不改变按钮宽度）；它是一次性生成而不是重新读取，不套 §4.1 的转圈 → 对号，也不进 §7。成功且 `changed` 为真时把建议填进输入框并全选，`role="status"` 行提示「确认后保存为手动标题」——只有用户确认才保存，保存即成为手动标题；`changed` 为假时同一行提示「当前标题已合适」，不改输入框；失败在行内 `role="alert"` 显示按错误码（`engine_disabled` / `not_found` / `no_content` / `timeout` / `invalid_output` / `failed`，未知串按 `failed`）映射的 `chat.suggestTitleError.*` 文案，草稿保留、可再点重试。生成期间仍可编辑草稿；一旦用户编辑，晚到的建议、保留原标题或错误一律丢弃，不抢焦点、不覆盖草稿，即使用户改后又恢复原值也一样，请求结束后允许重试。弹窗关闭（卸载）后晚到的结果与错误一律丢弃；换另一会话打开重命名按会话 key 重新挂载，不继承上一个的草稿与请求。远程（插件提供、无本地记录）会话不显示「生成标题」。回归：`RenameSessionDialog.test.tsx`、`auto-title-settings.test.tsx`、`builtin-search.test.tsx`。
- **Cursor Bugbot 不进侧栏会话列表**：Cursor CLI 用 Task 派出的 Bugbot 有时写成顶层 `agent-transcripts/<id>/<id>.jsonl`，没有 parent 标记，首条用户文本就是 “You are reviewing local code changes for bugs.”。扫描（`src-tauri/src/history/discovery.rs` 的 `discover_cursor` / `is_cursor_bugbot_file`）认出这段固定开场和第二句 “A missed bug is far more costly than a false positive.” 后不收录，下次扫描删掉已经进库的行（`scanner.rs` 的 `prune_hidden_subagent_sessions`）。`subagents/` 里的嵌套记录本来就不扫描。只引用了开头一句、或句子不在 `<user_query>` 开头的普通会话仍保留。父会话里的审查结论留在原会话。回归：`scan_skips_and_prunes_cursor_bugbot_sessions`。

## 4. 动作反馈

- **定制版本地运行中更新**：设置 → 检查更新内的「运行中更新」卡片（`src/features/settings/LiveUpdateSection.tsx`）只在定制发行版出现；Web 访问展示禁用原因，不调用宿主更新命令。用户通过原生目录选择器指定本地包，并粘贴独立打包输出的 `manifestSha256`；说明明确 SHA256 是完整性校验，不是发布者签名。当前宿主没有相关命令时显示不支持，绝不转到官方 updater。
- **暂存后等待安全时机**：点击「导入并等待更新」后校验 / 暂存进度与错误行可见。协调器（`src/features/update/live-update.ts`）由 `main` 在 `finishRecovery` 完成后启动常驻 watch，每 3 秒串行读取原生状态与界面 checkpoint readiness，列出终端、旧运行、未保存草稿、插件视图、审批提交等实际等待原因；未知原因保留详情。设置页不拥有 watch 生命周期，打开或离开设置页不决定事务是否推进；全局 owner 退出时清理。读取失败暂停自动切换并保留错误，沿用退避和手动「重新检查状态」，不重复提交失败的切换。
- **在聊天中更新 CCGUI 自己**：内置 `ccgui-self-update` skill 引导认证聊天会话使用 `prepare_self_update({packageDir, manifestSha256})` 与 `get_self_update_status({manifestSha256?})`。准备工具暂存后返回，不等待 begin/切换；无需打开设置页，常驻协调器会在安全条件满足时接管。Leader、电脑操控等仍由桌面进程持有的会话也可提交，但只暂存：状态返回 `originWorkerOwned: false` / `activationWaitsForOrigin: true`，切换等这些任务全部结束后才自动进行，不强行结束任务；此类会话应告知用户“已排队”并结束回合，不轮询等待。同一包哈希复用当前持久事务，含失败/回退状态；工具接受只显示已接受/等待，不等于更新成功，只有健康提交的 Committed 才能报告成功。回执跨宿主切换可重新取得，不因断线重复创建事务。skill 沿用托管分发并保护用户同名内容，MCP instructions 提供短发现提示，不写用户全局规则文件，也不新增自动下载或公网发行入口。
- **本机闭环验收范围**：2026-10-13 的 [run-jDWER8](../.artifacts/live-update-smoke/run-jDWER8/report.json) 已通过任务内真实 MCP 发起并确认健康提交、候选 EXE 启动新 worker、真实 120 秒健康超时后由同一 MCP 客户端确认回退。Windows test-harness debug EXE + Vite 使用真实 WebView，同一二进制不同 release ID；原 worker/CLI PID 与单次启动保持，1313 条中文/emoji 输出在桌面和同一 loopback WS 全文哈希一致、游标 1317，4 次 hello 后端口/token 保持，草稿哈希不变且输入框 DOM 可见，fixture 清理完成。此证据不覆盖公网 relay、其他平台、任意版本升级或生产延迟；公网 relay 未部署，用户安装版未更新，无 test-harness 的 Tauri protected.31 正式构建已通过。生产不含测试通道，验收不调用付费模型。
- **切换与取消反馈**：安全条件满足后，先取得原生冻结，再暂停 worker 事件并记录游标、捕获界面快照，最后提交切换。提交切换前可「取消更新」，异步步骤完成后串行取消，不让晚到应答重新激活更新；提交切换后取消入口收起。等待 / 保存 / 切换 / 取消均有明确状态文本，忙碌阶段防重入；说明界面会短暂重连，不把重连称为任务重启。任一步失败都尝试原生 abort、解除前端提交屏障与恢复 worker 事件；恢复失败也必须显示，不能假报已恢复。失败停止自动切换，保留暂存文件供排查与重新导入。

- **对话吞吐监测**：输入区状态栏显示「会话效率」「本轮效率」（tokens/s），表示主对话输出 token ÷ 同一回合耗时，包含等待、工具执行和思考；不把上下文占用或会话累计 token 当成本轮输出。详情优先展示本轮整轮效率，缺数据时显示「—」和当前采样原因；不得将整轮效率称为模型生成速度。Claude 另提供「流式输出观测速率」：同一已完成响应的原生 usage 起止计数差 ÷ 对应报告到达间隔；多响应按计数差和间隔分别求和，包含思考和工具参数输出，排除响应之间的客户端工具执行。没有对应计数、响应未完成、计数回退、服务端工具等待等响应不参加该速率，但不抹掉此前已完成响应。详情显示可测响应数 / 总响应数。该值受传输影响，不是纯解码速度；禁止按首包 1 token、文本块数或字符数推算。Codex/AGY 无可靠请求级时间配对时只显示整轮效率和一句生成速度不可测说明，不展示重复的空速率项。
- **TPS 更新与隔离**：复用现有 Claude/Codex 事件，常规遥测每个运行至多每秒一次，终态强制推送；Claude 整轮输出与时长在原生 result 到达后才可用，Codex 恢复会话缺少可信累计基线时明确无数据。无新增模型/API调用、文件轮询或逐 token UI Store 写入。未收到有效统计时不分配监测状态，保留普通工具批次的单次提交与重复消息引用稳定性。统计不修改正文、计费、工具和运行状态；发送/续轮清空本轮读数，迟到或其他 run 报告不能覆盖当前轮，停止/失败显示不完整采样。详情使用可访问 Popover/Dialog、标准焦点反馈与 150ms 动效（尊重 reduced motion），状态项可换行，详情宽度受视口约束；不新增刷新入口。
- **吞吐累计统计**：详情中的「历史整轮效率」默认折叠，展开后查看当前会话、全局及各引擎。已完成且输出 token 与耗时均有效的回合写入本机独立台账，累计效率为总输出 token ÷ 总耗时，不取各回合速率的算术平均。覆盖情况统一显示「有效样本 X / Y 回合」，Y 为有效加不参与计算的已记录终态数；说明其余回合因数据不全或未成功结束而不参与计算，不代表零速率，少量有效样本不能代表所有回合。全局可按引擎查看，当前会话按引擎与原生会话 ID 归属，无原生 ID 的草稿显示暂无会话统计。原生端统一写入、终态去重，多轮回复各自累计，切换会话或重启不重复计数。保留统计起点，旧历史没有可靠计时不补算；终态通知后重读，不随输出增量查询数据库。
- **吞吐诊断范围**：不新增历史排除原因、原始观察值存储或数据库列。仅当前回合事件可携带固定原因枚举以解释缺数据；历史缺少原因时不得推断是工具、思考或某一协议问题。流式观测速率仅使用当前运行的已完成响应，不回填历史。

- **Windows 桌面单实例**：同一已解析应用数据目录只允许一个桌面 GUI owner，不按工作区、当前目录、程序位置或版本号另开一份。进程在共享清理、导入、扫描、数据库与后台初始化前获取系统互斥锁；主窗口完成创建后才发布可激活标记。重复启动最多等待 10 秒，恢复已最小化/隐藏的主窗口并请求聚焦，正常最大化状态保持；启动期间原 owner 退出则接替启动，不并行初始化。锁使用按数据目录散列区分的 Windows 全局命名空间，不创建永久锁文件；窗口/进程退出由系统清理，崩溃后可重新获取。相同数据目录在其他登录会话运行时也不能另开 GUI，但跨会话激活不保证，失败明确说明而不放行。
- **单实例失败与重启交接**：锁访问、窗口恢复或身份检查失败时停止本次启动，用原生错误框展示当前语言的说明与具体原因。窗口已恢复且原实例仍有效时，Windows 拒绝切换前台不属于启动失败：只闪烁任务栏最多 3 次提醒并正常结束重复进程，不弹错误、不绕过系统前台策略。主窗口销毁、正式退出和应用内重启会撤下旧窗口标记，互斥锁仍保留到旧进程真正退出，避免新进程误激活正在退出的窗口。设置页「立即重启」在请求期间禁用，快速重复点击只发送一次；重启请求或撤标失败时保留设置与页面，在已有错误区域显示原因并允许重试；旧进程退出后的新进程启动失败属于 Tauri/系统阶段，无法回传到已关闭的页面。宿主聊天 MCP 与电脑操控 MCP 是独立服务入口，在 GUI 保护之前分流；同时指定冲突服务模式会报错。桌面保护不限制这些必要服务子进程，也不把普通 WebView/宠物窗口当成第二个桌面实例。当前原生实现与实测范围为 Windows；其他平台不在本次修复验收范围。

- **大型过程组有界展示**：`ProcessDisclosure` 每页最多 40 条思考/工具条目，默认展示最新页；「上一页 / 下一页 / 回到最新」保留全部历史可访问。用户翻到旧页后，新增工具不抢回最新页；对话内搜索命中隐藏条目时展开过程并定位到对应页。大组或批量入场取消 blur/height/mask 动画，不裁剪思考或工具原文。
- **性能诊断入口**：底部状态栏「性能」与设置「其他 → 性能诊断」页的「查看性能诊断」按钮打开同一个弹窗（该页已从「社区与反馈」页移出，含说明与打开按钮）。默认开启，提供「自动性能诊断」开关并持久保存选择；关闭停止前端与原生采样、清空记录和预览，重新开启从新窗口开始。关闭前提示先导出需保留的证据；保存失败保留原状态并显示错误。前端与原生各保留最近 **5 分钟、最多 60 条**，记录仍仅在内存，重启清空。默认只读预览与「复制诊断摘要」使用不超过 **12,000 UTF-8 字节**的结构化摘要（峰值、前五进程、峰值附近采样与最严重阻塞附近采样）；「导出完整诊断文件」保留当前快照的全部数据，以紧凑 JSON 保存，不拼接旧报告。桌面选择保存路径，取消不提示成功，写入失败提示重试；Web 发起下载后仅提示已发起，不假称落盘成功。按钮生成前/操作中禁用，窄屏允许换行。保留隐私、单核与整机 CPU 区别及 WebKit 候选归属说明；原生不可用仍可复制前端摘要；剪贴板拒绝显示 `role="alert"` 并保留手动选择文本。弹窗使用 `ModalShell`、标准按钮与可滚动内容区，不新增刷新入口。
- **渲染性能面板（react-scan）**：设置 → 其他 → 性能诊断页内的独立开关，**默认关闭**，手动开启后即时生效并持久化。打包（生产）版只提供重渲染高亮与次数，不含单次渲染耗时（开发版 `pnpm dev` 才有）。react-scan 必须在 React/react-dom 首次导入前接管 instrumentation，因此入口 `src/main.tsx` 只做启动编排：先装轻量 devtools hook，再按开关决定是否加载 overlay，应用体经动态导入的 `src/bootstrap.tsx` 加载；`src/lib/react-scan.ts` 只在开关开启时拉取 react-scan 本体 chunk（未开启时只多取几 KB 的 hook chunk，开关无需重启即生效）。

异步动作必须让用户看到三件事：**正在进行**、**成功**、**失败**。失败要么有对号以外的显式反馈（错误文案 / 状态标记），要么保持原样不误导。

### 4.1 刷新 / 重新加载：转圈 → 对号

参考实现：变更面板的刷新按钮（`src/features/git/ChangesPanelHeader.tsx`），公共实现：`src/components/base/action-feedback.tsx`。

规则：

1. **进行中**：动作图标转圈，动画用 `animate-refresh-spin`（`--animate-refresh-spin`，0.6s 一圈，linear infinite）。不要用 `animate-spin` 表达刷新反馈，也不要自定第二条时长。
2. **成功**：图标交叉淡出、绿色对号淡入 —— 对号色为 `text-notification-success-foreground`，停留 **900ms** 后淡回原图标。
3. **失败**：**不出现对号**，直接复位到原图标。
4. **至少转满一圈**：动作结束时若当前这圈没转完，等它转完再换对号（图标落回正方向，不会"歪着头"顶着对号）。这就是 `spin: true` 的含义。
5. **纯视觉反馈**：反馈容器 `aria-hidden`，按钮的 `aria-label` / `title` 保持动作名不变——刷新是否有新数据由界面本身说明，不需要播报。

接入方式（按动作有没有现成的 busy 状态选）：

| 场景 | API | 说明 |
|---|---|---|
| 动作返回 Promise，点击即发起 | `useActionFeedback({ spin: true })` → `start(action, isFailure?)` | `start` 会原样返回/抛出动作结果，接回调用方既有的错误链路；非抛错型动作（把失败写进 store）用 `isFailure` 报告失败 |
| 已有 store / props 的 in-flight 标志，或动作由别处触发 | `useRunningFeedback(running)` | 标志为 true 时转圈，落回 false 时给对号 |

```tsx
// 点击驱动
const refreshAction = useActionFeedback({ spin: true });
<button
  disabled={refreshAction.feedback === "running"}
  onClick={() =>
    void refreshAction.start(() => store.refresh(force), () => store.getState().error != null)
  }
>
  <ActionFeedbackIcon icon={RefreshCw} feedback={refreshAction.feedback} spin />
</button>

// 状态驱动
const feedback = useRunningFeedback(store.loading);
<ActionFeedbackIcon icon={RefreshCw} feedback={feedback} spin />
```

补充参数：图标不是 16px 时传 `iconClassName`（`size-3` / `size-3.5` / `size-[18px]`），需要忙碌态变色时传 `runningClassName`（如用量卡片的 `text-blue-500`）。

**不要这样做**：

- 自己写 `animate-spin` / 自定义时长 / 另一种成功表达（绿字、toast、换图标颜色）。
- 把**进度**当**刷新**：插件安装、文件上传这类有明确百分比的过程用 `Loader2` 进度语言，不用转圈+对号。
- **纯文本按钮套反馈**：报错态里的文字型"刷新"（`FileTreeBody`、`EditorPane`）保持文本形态，见 [§8](#8-待收敛)。
- 成功后按钮会立刻消失的场景硬凑对号（如插件"重新加载"成功后整行转为健康态）——按规则写，但不要为了看对号拖住状态更新。
- 与刷新无关的图标（更换密钥、重置、重发）借这套反馈。它们的语义是"变更/复位"，不是"重新读取"。

例外：变更面板的 **pull / push** 只用 `ActionFeedbackIcon`（不传 `spin`），即"点击 → 对号"——云朵图标转圈读起来像故障，不像进度。这类"一次性提交型动作"允许省略转圈，但成功/失败规则同上。

### 4.2 复制到剪贴板：Copy → Check

- 用 `src/hooks/use-copied.ts` 的 `useCopied(resetMs = COPY_FEEDBACK_MS)`，成功后图标换成 `Check`，**1500ms** 后复位。性能诊断需要显式处理复制失败，使用同一 `COPY_FEEDBACK_MS` 常量，成功反馈与卸载清理语义保持一致。
- 与刷新反馈的差异：复制没有别的成功信号，所以**可访问名一起改成"已复制"**（`aria-label` / `title`），刷新反馈则不改名。这是刻意的差别，不要强行统一。
- 复制按钮旁边有明文内容时（如密钥框），保留原布局尺寸与分隔符，只换图标。

### 4.3 桌面宠物（pet overlay）

- 窗口形态：独立透明置顶窗口（`src-tauri/src/pet_overlay.rs`），无边框、不进任务栏；仅宠物图像矩形接收点击（左键拖动＝`data-tauri-drag-region`，右键循环 50%/75%/100%/125%/150% 五档缩放并立即持久化；精灵为真实按钮，键盘 Enter/Space 与右键同效，焦点环走 `focus-visible`），状态气泡与其余透明区域保持鼠标穿透，不遮挡桌面操作。
- 状态气泡（`src/index.css` `.pet-bubble`）：有活动状态时显现，显隐动效 opacity 160ms / transform 180ms（`cubic-bezier(0.23, 1, 0.32, 1)`）+ blur 消退；`prefers-reduced-motion` 下仅保留 opacity 180ms，无位移与模糊。气泡为玻璃拟态（backdrop blur + 内高光），文本两行截断（会话名 + 状态）；状态文案走 `settings.petActivity*`，`aria-live="polite"`，无活动时 `aria-hidden`。
- 位置与尺寸记忆：拖动结束保存位置、缩放即时生效并持久化；恢复位置前校验仍在已连接显示器内，落出所有屏幕则用默认位置。宠物设置（开关/角色/导入/移除/尺寸）在设置 → 其他 → 桌面宠物；移除走 `ConfirmDialog`（danger），导入失败等后端稳定错误码经 `petErrorMessage` 映射为本地化文案。
- 多会话状态：气泡在并发会话间每 1.8s 轮播，刚完成的会话短暂展示「已完成」；失败/等待优先于运行中展示。

## 5. 加载、空状态与错误

- 开发 profile 的中转启动失败由 `WebRelayCard.tsx` 沿用现有行内错误反馈；协议说明使用 `src/i18n/{zh,en}.ts`，明确要求 `ccgui-profile-v2`、独立 origin 与独立凭据。缺失、旧/未知协议或共享 origin 不显示连接成功，也不回落稳定入口；能力声明不作为身份认证证明。

- 整块区域加载：`CenteredSpinner`；有内容但空：`EmptyState`（都来自 `src/components/base/empty-state.tsx`）。列表局部加载用行内文字或 `Loader2`，不要动辄整屏转圈。
- 行内错误：`role="alert"` 容器 + `text-text-error-primary` 文案 + 明确的下一步（重试 / 关闭）。聊天页弹出横幅 `ErrorBanner`（`src/features/chat/components/ErrorBanner.tsx`，承载页面 `actionError`、会话 `sessionError` 及输入区 `imageError` / `branchError`）除手动点击 `×` 关闭外，无操作 `ERROR_BANNER_AUTO_DISMISS_MS`（5000ms）后自动消失；指针悬停或焦点位于横幅内时暂停计时，移出后重新计时，消息变更重置计时，卸载时清理定时器。回归：`ErrorBanner.test.tsx`。
- 警告与失败要区分：可恢复的失败给重试入口，不可恢复的（未安装、平台不支持）给说明或跳转，不给假按钮。
- **远程协作复用主机能力与授权**：通过现有 LAN token 或已批准设备连接的 Web 端可启用 Leader、查看任务树、管理直属分支及整组归档/恢复/删除，也可处理计划审批、管理 MCP/Skills、调用插件已获授权的工具。执行与配置始终位于主机；新增桥接操作逐次核对连接存活、设备批准代次，写操作核对浏览器来源。失效、权限不足、配置冲突与执行失败保留原有行内错误，不显示假成功。插件跨会话协调仍由桌面端单一消费者执行。
- **默认权限与 Codex 自动审查**：桌面端与 Web 在没有有效权限偏好时统一默认 `auto`，手动保存的有效模式优先恢复，不迁移或覆盖已有选择。权限菜单按 `EngineInfo.supportsAutoReview` 能力将 auto 显示为「自动审查 / Auto-review」，说明由官方审查器评估额外权限请求；其他引擎保留原有「自动」文案与能力回退规则。Codex 能力或受管权限配置不兼容时明确报错，保留诊断原因，不自动切换到完全访问。
- **自动审查记录**：官方 `auto_review` 事件按 `reviewId` 在时间线更新同一张只读卡，显示审查中 / 已批准 / 已拒绝 / 已超时 / 已取消，详情可折叠查看真实动作、风险、用户授权与理由；未知结果显示未报告，不冒充批准。完成先到、重复及晚到的开始通知不得回退已完成记录；停止、错误及孤儿回收将未完成记录取消。历史 `auto_review` 行沿用相同展示。事件按运行和会话身份路由，不写入当前选中的其他标签，不复活已结束运行；卡片没有人工覆盖自动审查结果的按钮。
- **Codex 权限人工处理**：官方少数需客户端处理的请求复用问答等待与回复通道，但以独立「权限审批」dock 和历史行显示真实动作、请求理由及结果，不作为模型提问。命令、文件和受支持的 MCP 请求只提供「本次允许 / 拒绝」；额外权限请求显示「本轮允许」，注明仅覆盖本次请求列出的权限、本轮结束失效。非工具审批的 MCP 表单、URL 或验证码请求明确拒绝，在会话警告中显示本地化说明并保留原生诊断原因，不显示成功。原生不允许批准时禁用允许按钮；无自由文本、永久授权或会话级扩大选项。提交中禁用按钮并防重复；失败保持待审、显示行内错误供重试，不伪成功。原生确认的允许 / 拒绝通过 `question_settled.answers` 同步桌面与 Web；无确认结果的取消按取消显示，迟到的本地回执不能重新批准已取消请求。回归：`auto-review.test.tsx`、`question.test.tsx`、`store/permissions.test.ts`。
- **远程主机路径授权**：Web 添加工作区使用主机绝对路径输入；工具访问未授权目录时，`GrantCard.tsx` 与桌面相同，展示实际授权目录范围并提供允许/拒绝。允许后调用主机授权接口并重试，保留失败反馈；远端输入与操作均针对主机文件系统。仍未桥接或依赖浏览器无法提供的原生能力，入口需明确说明，不能提供无效按钮。
- **Leader 连接恢复**：初次加载、`leader://changed` 及 Web 握手/重连后重新读取主机快照，收敛离线期间的分支变化；卸载清理事件与状态订阅。原有本地工作区、Claude / Codex / AGY 引擎、直属父会话与整组删除约束一致适用于桌面和 Web。
- **普通会话的工具范围**：普通会话不公布 `leader_*`，不注入主从身份、分工或 TTL 指导。只有用户已开启 Leader 模式的运行才收到这些工具与对应角色，关闭后的下一轮恢复普通范围；原生端仍拒绝伪造或越权调用。普通已授权会话消息和共享自更新通道独立可用。外部 shell 启动的 CLI 不显示为受托管子任务；侧栏空闲与历史暂未同步出回复都不能作为外部执行失败的依据。
- **双端工具与审批同步**：计划审批提交中、应用、冲突或失败回退后发共享失效通知，已打开会话重新读取主机记录；重连同时刷新工作区、会话列表和已打开审批。MCP 开关与 Skills 管理从原生命令广播变更，两端可见面板重新读取，部分变更后失败也需刷新且保留失败反馈。Web MCP 探测由用户显式发起；同步事件不自动重跑 Skills 联网搜索和仓库扫描。
- **远程 Worktree 控制**：查询、PR 解析、创建、取消及删除均在主机执行，沿用原确认和 Git 校验。进度向桌面与 Web 广播；主机保留全部运行项及最近 128 个终态的只读快照，初次打开与重连时读取。快照读取不消费结果、不重复创建，接管端不自动开聊天；旧快照不能覆盖新阶段。主机重启或记录淘汰后显示“状态无法确认”，核对实际 Worktree 列表，不把缺少记录当成成功或失败。
- **远程引擎管理**：Web 可查询版本、查看 CLI 安装/升级计划与实时日志、管理 Pi/OMP 账户和模型配置、查看 Claude 额度、控制主机 DSH 服务。CLI 每引擎只允许一次安装/升级，已有确认弹窗说明对运行会话的影响。每引擎最新运行快照及最多 200 行日志供重连读取，按 runId/sequence 归属和去重；子进程退出不等同整个安装完成，主机确认终态后才显示成功。重启后无法确认的尝试显示未知并允许关闭，不自动重发安装。配置变化通知只含引擎身份，刷新列表不覆盖未保存编辑稿。
- **远程插件生命周期**：Web 可从主机目录或市场安装、更新、启停、重载和卸载插件，沿用权限说明和卸载确认。主机保存状态并发变更事件，各前端读取后更新 UI/runtime；桌面跨会话协调仍只有一个执行者。卸载/停用使尚未完成的插件加载失效，旧异步加载不得重新激活插件；Web 自身的渲染失败只隔离当前浏览器，不把桌面插件全局禁用。
- **远程授权与导出闭环**：设置页展示并可撤销主机已授权目录，目录变化与重连重新读取。Web 导出部署包使用显式主机绝对保存路径，输入提示说明文件保存在主机；提交前确认可能覆盖，取消不写入，失败显示错误，运行中阻止重复导出。已有性能报告浏览器下载保持原行为。设备重命名、授权撤销、配对码轮换和复制失败显示行内错误及重试入口；轮换配对码不撤销已批准设备。
- 进度类反馈（安装、更新、同步）用 `Loader2` / 文字百分比表达过程，与 [§4.1](#41-刷新--重新加载转圈--对号) 的刷新反馈互不替代。
- **Worktree 创建进度行三态**：创建对话框即交即走，进度在侧栏「WORKTREES」分组顶部的进度行表达（`WorktreeProgressRow.tsx`，事件 `worktree://create-progress` 驱动）——进行中：`Loader2` + 阶段文案（校验 / fetch / 创建 / 注册，逐段替换）+ ✕ 取消（取消杀进程组、半成品 worktree 清理、已建分支保留）；成功：行消失、worktree 子行出现（勾选了「创建后打开新会话」则先清场再在该目录开新会话）；失败/已取消：行保留为 `role="alert"`（失败原因按后端 `errorKind` 本地化分类：网络/fetch 失败给重试，分支或目录冲突给改名指引，非 git 仓库/PR 不存在给说明，稀疏检出规则排除全部文件（`sparse_checkout_empty`）给修复指引），行内「重试 / 关闭」。三态行高一致，状态切换不推动其他行。
- **崩溃绝不留白屏**：应用崩溃时必须显示可读原因，而不是纯白窗口。三层兜底：`index.html` 的启动占位 + 8s watchdog（bundle 加载失败或 React 挂载前崩溃时显示失败面板与重载，原因读 `localStorage` 的 `ccgui:last-crash`）；`src/lib/crash.ts` 的 `error` / `unhandledrejection` 全局捕获；`src/components/crash/AppCrashBoundary.tsx` 顶层 React 错误边界。渲染崩溃页（`CrashScreen`）必须给出**具体错误原因**、可展开的技术详情、`重新加载` / `复制错误信息` / `退出应用`（Web 不渲染退出）；非渲染的全局错误在没有未提交的运行时恢复时允许「继续使用」后关闭。更新恢复失败时，`src/main.tsx` 解除页面 `inert`，使重载 / 复制 / 退出仍可操作，但保持任务提交与队列冻结；`AppCrashBoundary` 不显示「继续使用」，直到恢复已确认。弹窗、未保存草稿等只阻止生成更新快照；恢复快照时新挂载的界面不能要求用户在冻结页中关闭弹窗，恢复仍须通过参与者还原、事件回放及原生健康确认。环境性失败不弹崩溃页：浏览器自身噪音（`ResizeObserver loop`、`Script error`）与后台网络请求失败（断网 / 对端不可达，如更新检查的 reqwest `error sending request for url …`、fetch 的 `Load failed` / `Failed to fetch`）只记入诊断环，不上屏、不写入 `localStorage`（这类失败由各功能自身的错误状态表达，如更新行 / 浮层的失败与重试）。崩溃报告仅本地留存（内存环形 + `localStorage` 最近一条），不自动上传。
- **启动层资源必须是外部文件，`index.html` 里不得写内联 `<style>` / `<script>`**：打包链会给 `index.html` 里的每个内联标签打上 `__TAURI_*_NONCE__`，运行时把 nonce 追加进 `style-src` / `script-src`（`tauri-codegen` 的 `inject_nonce_token` + `tauri replace_csp_nonce`）；同一指令一旦出现 nonce，`'unsafe-inline'` 即被忽略，浏览器会拒绝**所有运行时创建的样式表**——插件的 `styles.css` 与 `ctx.theme.injectCss` 正是这样注入的，于是 v1.0.9 打包版静默丢掉全部插件样式，插件继续运行、无报错、不隔离（`plugin_list` 里 `lastError` 仍为 null），只有开发版看不出来（`pnpm dev` 的 HTML 不含 token，CSP 里没有 nonce）。样式在 `public/boot.css`、脚本在 `public/boot-watchdog.js`，两者都由 `style-src 'self'` / `script-src 'self'` 放行；回归：`tests/platform-build.test.ts`。

## 6. 破坏性操作

- 不可逆操作（删除、卸载、丢弃改动、断开授权）先确认：`ConfirmDialog`（`src/components/dialogs.tsx`），危险确认按钮用 `variant="danger"`。
- 由指针发起的行内破坏性操作可以用 `ConfirmPopover`，让确认贴近光标。
- 文案写清**后果对象**（删的是哪个文件/会话/插件），不写"确定吗？"。
- **退出应用**：窗口关闭按钮一律先确认（`src/lib/close-confirm.ts` 拦截 `CloseRequested`）；macOS 的 ⌘Q / 系统退出请求在存在进行中的会话时会被 `src-tauri/src/quit_guard.rs` 取消并复用同一弹窗，只有显式确认才销毁窗口退出，空闲时正常退出、不拦截。
- **删除 Worktree 分级确认**：`DeleteWorktreeDialog` 打开时预检 `git status`（未提交文件数 + 前两个文件名、未推送提交数）与 `git_branch_merged`（分支是否合入 base；同 tip 算已合入，squash 合入可能误报为未合入，文案如实说明），三项全干净只显示「没有未提交或未推送的改动」；有流式会话或活着的终端页签时额外提示。「同时删除本地分支」默认不勾（保留在仓库里），勾选后危险按钮文案升级为「删除 Worktree 和分支」；确认即关对话框，`git worktree remove --force` 后台执行（孤儿目录回落 `prune` + 提示手动清理，分支 `branch -d` 失败再 `-D` 仅显式勾选时），非致命尾巴（目录没删掉 / 分支被占用保留）走 `actionError` 横幅告知。会话历史保存在引擎侧，重新注册该目录会重新出现；侧栏登记在删除成功后移除。回归：`DeleteWorktreeDialog.test.tsx`。
- **父工作区移除/归档带级联提示**：移除或归档含 worktree 子项的父工作区时，`ConfirmDialog` 列出受影响分支再确认（移除：先移除子项登记再移除父行，磁盘目录不动；归档：一并归档）。要连目录删必须逐个走「删除 Worktree…」流程，父行移除不做目录级联。

## 7. 刷新入口清单

全项目的"重新读取"入口都登记在这里；新增一个入口就该在这里多一行。

| 入口 | 文件 | 反馈接入 | 备注 |
|---|---|---|---|
| 变更（git）刷新 | `src/features/git/ChangesPanelHeader.tsx` | `useActionFeedback({ spin: true })` | **参考实现**；pull/push 只做 click → 对号 |
| 文件树刷新 | `src/features/files/FileTreeRow.tsx` | `useRunningFeedback(filesStore.refreshing)` | 入口在工作区根行（合成根节点），随该行悬停出现（同该行「添加到聊天」加号）；刷新可能由别处触发，故走状态驱动 |
| 插件市场索引 | `src/features/plugins/hub/PluginMarketView.tsx` | `useActionFeedback` | 图标按钮位于筛选工具条（分类 chips + 排序 + 搜索）右侧；`isFailure` 读 `marketplaceStore.error` |
| 插件重新加载 | `src/features/plugins/hub/PluginInstalledRow.tsx` | `useActionFeedback` | 成功后该行转为健康态、按钮消失 |
| CLI 版本信息 | `src/features/settings/CliHeaderActions.tsx` | `useRunningFeedback(loading \|\| updating)` | 挂载时的自动探测同样转圈 → 对号 |
| 刷新用量 | `src/components/application/agent-limits/agent-limits-card.tsx` | `useRunningFeedback(refreshing)` | 带文字标签的卡片按钮，图标区放反馈；Claude 同时刷新全局自动压缩窗口，状态栏百分比与弹窗使用同一显示基准，模型容量单独标注。挂载、打开弹窗、应用重新获焦及设置变更也重新读取；读取失败或自动压缩关闭时回退模型容量 |
| 更新订阅信息 | `src/features/chat/components/ClaudeQuotaStatus.tsx` | `ActionFeedbackIcon`（读取中转圈，完成恢复图标） | 输入框下方独立额度详情入口；同时从现有初始化回复读取账号邮箱与计划，不新增账号请求；主动读取中禁用，失败或缺失不显示成功对号；自动通知、获焦及每分钟检查只读缓存，后端主动请求仍合并并发并限制频率 |
| 更新 Codex 订阅信息 | `src/features/chat/components/CodexQuotaStatus.tsx` | `ActionFeedbackIcon`（读取中转圈，完成恢复图标） | 复用订阅额度详情交互；读取官方 app-server 账号与额度接口，不启动模型回合；初次无缓存时自动查询一次，后续获焦、分钟检查及额度通知仅读缓存；主动刷新合并并发并限制频率，失败无成功对号 |
| 更新 AGY 模型额度 | `src/features/chat/components/AgyQuotaStatus.tsx` | `ActionFeedbackIcon`（查询中转圈，完成恢复图标） | 固定原生 `/usage` 零模型提示查询，两组各自显示五小时/每周剩余额度与重置时间；初次与可见窗口每分钟查询，获焦/配置变更合并，后端共享一分钟冷却；失败不显示成功对号，身份变化或过期不保留假值 |
| AGY 额度与挂载状态刷新 | `src/features/settings/AgyByokSection.tsx` | `useActionFeedback({ spin: true })` | 重读应用设置、官方配置路径与原生 `/credits` · `/usage` 快照；失败不出成功对号 |
| 模型目录 | `src/components/application/ai-chat/engine-model-panel.tsx` | `useActionFeedback` | 手动重探；AGY 另有可见窗口 60 秒、获焦 / 恢复可见 30 秒节流、CLI 配置变更立即同步，沿用模型目录加载状态，离线保留选择，旧应答不覆盖新目录 |
| 浏览器刷新 | `src/features/browser/BrowserPane.tsx` | `useActionFeedback` | webview 无加载完成事件，对号 = 指令已下发 |
| 状态栏「立即同步」 | `src/components/application/app-status-bar/app-status-bar.tsx` | `useRunningFeedback(syncing)` | 进度由 `scan://progress` 事件驱动 |
| Skills 刷新 | `src/features/skills/InstalledPane.tsx` | `useActionFeedback({ spin: true })` | 一次动作同时重读已安装列表与更新信号；失败走行内 `role="alert"` |
| MCP 刷新 | `src/features/mcp/McpSection.tsx` | `useActionFeedback({ spin: true })` | 重读配置清单与运行时分区；写入成功后也会自动重读 |
| `/mcp` 面板刷新 | `src/features/mcp/McpCommandPanel.tsx` | `useActionFeedback({ spin: true })` | 与设置页同一份 `mcp_inventory` 数据；写入成功后自动重读 |
| MCP 连接检测 | `src/features/mcp/McpSection.tsx`、`McpCommandPanel.tsx` | 行内状态徽标（`probe-ui.tsx`，检测中转圈） | 打开页面自动跑（复用 3 分钟内的结果），「检测全部」强制重跑；最多 4 个并行 |
| 报错态「刷新」 | `src/features/files/FileTreeBody.tsx`、`src/features/files/EditorPane.tsx` | **不加反馈** | 纯文本恢复入口，见 §8 |
| Worktree 状态采集 | `src/components/application/ai-chat/repo-tree.tsx`（`WorktreeGroup`） | **不加反馈** | 展开「WORKTREES」分组时后台刷一次 git status（复用 git store 30s TTL）与 `git_worktree_list`（locked/prunable），没有用户发起的「刷新」按钮；徽标随状态自然更新 |
| Leader 分支刷新 | `src/features/leader/LeaderManagementHost.tsx` | `useActionFeedback({ spin: true })` | 重读原生分支快照、子聊天最新历史用量与 Claude 有效窗口；请求读取失败走行内反馈，不显示成功对号。成功读取但没有用量报告显示未知 |
| Leader 模型目录重试 | `src/features/settings/LeaderSection.tsx` | `useActionFeedback({ spin: true })` | 各引擎独立重新读取目录；失败保留已有选择并显示行内错误，成功后错误与重试入口消失，不写入模型范围 |
| Leader 设置读取重试 | `src/features/settings/LeaderSection.tsx` | `useActionFeedback({ spin: true })` | 仅重读应用设置，读取期间不允许保存；失败不显示成功，离开页面后忽略晚到结果 |
| 更换密钥 | `src/features/settings/WebAuthCard.tsx` | **不加反馈** | 语义是"轮换"不是"刷新" |
| 远程设备 / 配对信息错误重读 | `src/features/settings/WebDevicesCard.tsx`、`WebAuthCard.tsx` | **不加反馈** | 纯文本错误恢复入口；只重读主机数据，不重放失败的批准、撤销或轮换操作，错误保留至确认读取成功 |
| Spellcast 范围 / 检索 / 历史 / 视图刷新 | `src/features/spellcast/SpellcastSection.tsx`、`WorkbenchSection.tsx` | `useActionFeedback({ spin: true })` | 已启用且已批准的设备可读全部项目；刷新只重读，进行中防重。失败无对号，离开视图丢弃晚到结果；跨项目不复用旧快照 |
| Spellcast 连接刷新 / 重新连接 | `src/features/spellcast/WorkbenchSection.tsx` | `useActionFeedback({ spin: true })` | 重读已保存设置与安全连接探测，离线和错误不出成功对号；服务离线仍可关闭，保存优先于旧状态请求，卸载后丢弃晚到结果；不启动服务或模型 |
| 接力引擎列表 | `ccgui-plugin/ccgui-plugin-plan-execute-relay/main.js` | 异步动作期间禁用，失败行内告警 | 独立 ESM 插件的文本动作；不导入宿主私有反馈 hook。刷新仅重读可用引擎、渠道名和模型，不触发模型请求 |
| 本地更新状态重查 | `src/features/settings/LiveUpdateSection.tsx` | `useActionFeedback({ spin: true })` | 读取本地主机状态与界面接管条件；失败或宿主不支持时不显示成功对号。已有用户导入的待更新包仅在安全条件满足后继续切换，不联网下载、不触发模型请求；导入和切换本身使用阶段进度，不套刷新成功动效 |

Claude 上下文弹窗提供「窗口大小（K）」「保存」「默认」控件，范围为 100–1000K；保存时重新读取官方配置，只修改 `autoCompactWindow`，保留其他设置；「默认」移除此覆盖。写入成功后立即更新显示；失败保持原配置基准并显示错误。环境覆盖、自动压缩关闭或读取失败时禁用编辑并说明原因；保存期间禁用重复操作。这是全局压缩配置，模型实际容量仅在已知时单独展示；容量未知时，显式压缩窗口优先于 200K 默认估值，已上报、记忆或目录中的容量仍作为上限。

Claude 本机原生订阅渠道在输入框下方独立显示紧凑额度入口「5h 35% · 7d 剩余 38%」，与上下文占用和 750K 压缩窗口弹窗分开。缺失窗口显示「—」，真实 0% 保留；点击或键盘打开详情可查看各窗口的本地重置时间、倒计时和最近收到额度的时间，错误说明仅在详情出现。正常对话的有效额度更新触发通知，前端重新校验当前账号、渠道与项目后读取缓存；弹窗关闭时也能自动更新。挂载、获焦及每分钟检查只读缓存，不发起 CLI/API 查询；详情中的「更新信息」是主动读取补充，读取期间禁用并转圈，失败不伪装成功。超过 120 秒的数据标旧，达到 3600 秒或重置时间到达时清空；临时失败可保留一小时内旧值和最近收到额度的时间，到期明确说明旧快照已过期。自定义 API、备用认证或远程工作区不显示本机订阅额度；旧渠道晚到的成功与失败都不能覆盖新渠道。手动读取期间收到的新对话数据优先，通知中不传额度、账号标识或凭据；代理、防直连检查未通过时主动查询停止。独立额度进程允许显式查询同时关闭遥测、错误上报、自动更新与自定义脚本/插件，全局隐私开关保留。

额度详情的标题下方显示「账号」「订阅计划」两行：账号使用 Claude Code 返回的登录邮箱（长邮箱换行），计划沿用官方显示名称，未提供的字段标为「未提供」。邮箱只出现在详情内，不加入常驻状态入口。首次主动「更新信息」读取身份，弹窗打开本身不新增网络请求；正常对话额度更新保留同账号标签，账号/渠道切换及 IPC 身份校验失败会一并隐藏。账户字段来自 CLI 缓存元数据；不使用组织名推测昵称，不从模型或额度推测套餐档位。

退出后重新打开，首次原生缓存读取恢复经过当前账号、渠道与工作区校验的订阅资料和额度，不再因进程结束清空全部信息。恢复保留原采集时间：旧数据仍标旧，过期或已重置的窗口显示「—」，不补为 0%；同账号的邮箱和计划仍可展示。缓存仅保存在本机应用目录，认证元数据摘要不一致、格式损坏或版本不支持时忽略；不自动发起网络查询。首次使用修复版仍需正常取得一次信息，之后才有可恢复的记录。

常驻额度入口在百分比左侧增加紧凑重置提示，如「5h 23:49 重置」「7d 10/5 03:59 重置」。五小时同日只显示 24 小时时分，跨日补日期；七天始终带日期，跨年补年份。按本地时区和当前语言格式化，悬停可看包含秒数的完整本地时间，点击任一提示仍打开同一详情。缺失、已重置、快照过期或身份失效的时间不显示；百分比和时间使用同一有效快照，不新增轮询。状态栏右侧与额度按钮允许自然换行，保留时间、百分比和上下文控件；宽状态栏维持时间在百分比左侧。回归：`claude-quota.test.ts`、`ClaudeQuotaStatus.test.tsx`、`tests/browser/quota-status.html`（中英文 768/480/320 px）。

网络代理仅在「设置 → 网络代理」配置开关与地址；输入框下方状态栏不展示地球图标或快捷开关，也不为代理状态额外读取设置或订阅变更。新配置与缺失代理字段的旧配置默认开启，地址为 `http://127.0.0.1:7897`；已有显式开关和地址保留。开启后，新启动的 CLI 引擎、终端等联网子进程统一继承代理环境，本机回环连接直连；已运行进程继续沿用启动时的环境。

Windows 固定安装路径 `%LOCALAPPDATA%\Programs\CCGUI\ccgui-next.exe` 和正式 profile 的 `runtime-updates/releases/<manifestSha256>/ccgui-next.exe` 都在创建界面、拉起 worker 和联网之前执行启动保护：强制使用 `http://127.0.0.1:7897`，把 `NO_PROXY` 收成 `localhost,127.0.0.1,::1`，并写入 WebView2 代理参数。图形界面再核对本机 Claude 路径、代理预检、Claude 与当前实际 EXE 的防火墙边界以及 WebView2 策略；任一项不通过就弹出错误并退出，不打开窗口，也不改走直连。候选启动、提交后的重定向和保留版本的回退使用同一检查。开发 profile、其它路径的构建不进入这道门闩。`--host-chat-mcp` 等非界面模式不弹失败窗，但上述正式路径仍继承严格代理环境。已保存的设置不被启动过程改写；保护进程运行期间拒绝关闭或更改已审核的代理，并保留当前环境，避免恢复外部 `NO_PROXY=*`。

自更新每个候选 EXE 都需要独立的防火墙规则；固定安装路径的规则不能代替版本目录的规则。规则安装仍须 Windows 管理员授权，由更新准备步骤显式完成，应用只检查、不静默提权或写规则。缺少候选规则或候选不支持内置启动保护时，在进入更新事务前返回错误；正式切换前再检查一次，当前宿主和任务保持运行。

Codex 本机原生订阅渠道使用同样的独立额度入口与详情，标题为「Codex 订阅」。官方 `account/rateLimits/read` 和 `account/rateLimits/updated` 的额度窗口按 `windowDurationMins` 识别：300 为五小时，10080 为七天，不假定 primary/secondary 的固定含义，也不混合其他额度桶。账号未返回的窗口显示「—」，不会推算额度或补为零；账号与计划来自 `account/read`。首次挂载先读取缓存；原生明确返回 `not_loaded` 时，对新认证/配置上下文自动重验证一次，反复缺失不循环查询，成功后才允许下一次新上下文重验证。常规通知、获焦、分钟检查和连接恢复仅读已验证缓存；手动「更新信息」补充读取。后端冷却 120 秒，重置/过期、失败保留旧值与渠道切换的语义沿用订阅组件。查询只启动有界账号读取进程，不创建对话或模型回合；退出、其他认证模式或认证/配置元数据变更会使旧额度绑定失效，在途旧身份结果不得重新写回。同账号的 ChatGPT 初始化/路由就绪通知保留已验证额度与后续观测；空额度通知不覆盖有效缓存，也不刷新其采集时间。缓存不跨进程恢复，重启后重新读取；当前仅对可由本机 auth.json 元数据验证身份的原生登录展示缓存数据，API key、自定义渠道、远程工作区及无法验证身份的认证方式显示不可用，不展示其他账号额度。

Claude/Codex 的五小时窗口显示已使用比例，七天窗口显示剩余比例（`100 - usedPercentage`），常驻入口、详情及无障碍标签统一明确标注「剩余」。原生计数合约保持已使用百分比；只有经过有效期、重置时间和数值范围校验的数据才换算，缺失显示「—」，已用 0% 对应剩余 100%，已用 100% 对应剩余 0%。AGY 继续沿用已有剩余额度口径。

额度详情中每个窗口（5 小时 / 7 天）在文字下方增加细进度条，填充宽度与该行文字口径一致（显示已使用比例时按 `usedPercentage` 填充，显示「剩余」比例时按 `100 - usedPercentage` 填充），颜色仍按已使用比例告警（低于 75% 为蓝色、75% 起为琥珀色、90% 起为红色）；缺失窗口只显示空轨道，不补零。Codex 详情在窗口之后只读展示「点数余额」（官方 `rateLimits.credits`，余额文本经字符白名单校验，不限量时显示「不限」）和「重置机会」（官方 `rateLimitResetCredits.availableCount`，附最近到期时间）。**重置机会仅展示，GUI 不提供、也不调用任何兑换/使用入口**；快照不可用或过期时点数与重置机会一并隐藏。AGY 详情在分组之后展示「点数余额」，来自原生 `/credits`，与 `/usage` 并行读取、共用同一冷却，`/credits` 单独失败只隐藏点数，不影响额度，也不沿用旧余额。上下文浮层的「空闲 N」摘要与压缩/刷新按钮位于使用条正下方（左摘要、右按钮），分项明细仍在点击标题后展开。

Codex 上下文浮层提供「模型容量覆盖（K）」与「自动压缩阈值（K）」两个独立输入，100–1000K，留空使用 CLI 默认，压缩阈值不能高于明确设置的容量。保存及恢复默认使用窄原生命令，只合并官方 `config.toml` 中的两项设置，保留其他内容和注释，不读取或传送认证文件。渠道、选中 profile 或项目配置存在相应覆盖时显示原因并禁用全局编辑；远程工作区也禁用本地编辑。设置在后续 Codex 进程（通常下一回合）中读取，当前回合保留原配置；占用仪表继续使用 CLI 的真实报告，不以刚保存的值冒充当前有效容量，不承诺突破模型或渠道限制。挂载、打开浮层、获焦、设置变更及「刷新用量」重新读取，两项均可恢复默认。

AGY 上下文浮层提供前端自定义的「参考窗口上限（K）」「保存」「默认」控件，范围为 100–2000K（整数 token），保存在前端本地存储中，留空或点击「默认」恢复未设置。未设置时，优先使用原生已报告容量，其次展示已确认的模型目录或会话记忆容量；没有 `current_context` 时不据此声称实时占用，保留最近一次模型请求的 Token 明细，容量也未知时才显示「未知」；设置参考上限后，前端在原生容量缺失时以该参考值作为分母折算最近一次模型请求（或 `current_context`）的参考占比与进度条，并明确说明该值仅作前端参考、不改变 AGY CLI 实际上下文容量且不触发自动压缩。Leader 健康检查继续只采信引擎真实上报的 `current_context` 与容量。

后台任务完成后，TPS 台账写入和晚到会话 ID 绑定通过该任务的事件通道通知界面，本地与远程窗口均自动重读。连接恢复时重新读取；同一会话的暂时读取失败保留上次成功的累计统计并显示错误，切换会话不保留其他会话的快照。Codex 恢复会话后，接收位于 `thread/resume` 回复之后、新回合生命周期之前的原生用量重放，冻结该线程的累计计数基线；新回合开始或收到确认后不再采用旧回合重放，多次模型请求按原生累计差值计数。基线缺失、计数冲突或中断仍显示不可用，不从文本、历史计时或单次请求的最后用量推算 TPS。Codex 额度观测通过后台任务日志传给宿主，仅包含已解析的额度窗口、原始采集时间和不可逆的身份上下文标识；宿主只更新仍匹配已验证登录的缓存。重连回放不改变原采集时间，旧观测不得覆盖较新的主动查询或账号失效状态。

注：Worktree **创建进度行不登记**在本清单——它不是「重新读取」入口，而是一次性任务的状态表达（进行中 → 成功/失败），用 §5 的进度语言（`Loader2` + 阶段文案），不存在「再刷一次」的语义；其失败行的「重试」是重新执行创建动作，同样不是刷新。

## 8. 待收敛

按"出现第二次同类问题就动手"的节奏处理，处理完把条目移出本节并写进正文。

- **`prefers-reduced-motion` 下的关键帧动画**：`ActionFeedbackIcon` 的转圈、`CenteredSpinner` 与各处 `Loader2` 目前仍会转动（过渡类已有 `motion-reduce:transition-none`）。目标：关键帧动画加 `motion-reduce:animate-none`，忙碌语义改由 disabled 态 + 文案承担。
- **两个纯文本"刷新"**（`FileTreeBody` 根目录报错、`EditorPane` 文件读不到）：要么补成图标+反馈（需要先给它们合适的按钮容器），要么确认为刻意的文本形态。目前按"不加反馈"登记在 §7。
- **反馈时长常量分散**：刷新时长在 `src/components/base/action-feedback.tsx`（600 / 900ms），复制在 `src/hooks/use-copied.ts`（1500ms）。如果出现第三处，抽成统一的动效常量，并回到本文登记。

---

## Leader 会话树

- **AGY 接入**：Antigravity 与 Claude、Codex 同样可作为本地 Leader 父会话或子会话，在此页独立设置新子任务的模型范围，保留完整原始模型 ID（含 `-low / -medium / -high` 档位）。AGY 默认 TTL 为 30 分钟；管理视图只用明确的 `current_context` 报告计算占用，不以累计账单或最近请求代替。AGY 尚无原生压缩链路，因此不显示压缩建议。

- **Windows 工作区路径识别**：Leader 草稿启用、已启用标识、任务树与管理操作将同一 Windows 绝对盘符路径的正反斜杠视为等价。不同目录、父子目录、大小写、末尾分隔符及 `..` 不合并；POSIX 路径中的反斜杠保留原义。

- **可用模型设置**：设置 → Leader 为 Claude / Codex / AGY 各提供始终可见的「不限制 / 仅允许所选模型 / 禁用此引擎」三项文字按钮，使用 base `Button` small（32px），当前项采用 primary 样式并标注 `aria-pressed`，其他项采用 secondary 样式；窄窗口允许换行，不使用低对比度小开关承载此入口。默认「不限制」允许 Leader 自行选择模型，不代表禁用；「禁用此引擎」禁止该引擎新建子任务，不影响已有子任务。「仅允许所选模型」展开复选列表，至少选一个才可保存，空选不隐式变成禁用。三项之间切换保留草稿中的勾选，模型列表使用 `Collapsible` 的 200ms 高度过渡，收起后不接受勾选或键盘焦点。已有空策略映射为「禁用此引擎」。候选沿用现有引擎目录，并合并自定义模型、默认模型和已保存的选择；目录加载或失败不锁住模式选择，不改写草稿，已有选项仍可用。模型 ID 与长名称允许换行，模式组及复选框有明确可访问标签，使用现有设置行、卡片与按钮样式。
- **模型范围保存与生效**：通过保存按钮提交草稿，期间禁用重复提交；读取/保存失败保留草稿并给出行内错误，不提示假成功，卸载后忽略晚到 UI 更新。保存基于最新设置合并模型范围，保留其他设置。页面说明限制只影响新建子对话，现有子对话和主对话保持原设置；不指定模型时优先使用范围内的默认模型，否则使用首个已选模型。effort 仍由 Leader 自主选择或沿用默认值。模型 ID/别名的含义由对应 CLI 与渠道决定，选中不等于已验证其可用性。
- Leader 是围绕用户指定的一件任务进行调度的角色；目标、授权范围与完成条件属于当前任务，分工和模型选择由 Leader 根据工作判断。主聊天负责该任务的协调、验收与汇报。
- 本机已有 Claude / Codex / AGY 会话右键可启用 Leader；原生能力负责创建真实子会话与汇总结果。网页和远程会话不显示 Leader 写入入口。
- 本机 Claude / Codex / AGY 的空白新对话同样可在右键菜单中手动启用或停用 Leader；选择仅属于当前引擎与工作区的这一个草稿，侧栏显示独立的 Leader 标记，不成为工作区默认。关闭草稿、新建对话或切换引擎会清除选择；准备发送期间锁定开关，可通过停止取消准备。
- 选择 Leader 后直接发送第一条正式任务，无需占位消息或重发任务。角色说明随首次启动提供，原生会话身份校验与角色事务成功后才允许派发；前端不得在会话事件之后再调用启用接口补授权。启动失败保留草稿选择供重试，资格变化或授权失败明确报错，不能改成普通发送；未真正提交的文本、附件及后续输入不得丢失。
- 子聊天默认 TTL 按子引擎选择：Claude Code 60 分钟、Codex / AGY 30 分钟，显式时长优先；续期未填写时长时沿用该子引擎默认。已有分支的到期时间不因升级重写。侧栏可查看 TTL 到期信息，管理分支页始终保留完整到期时间，过期标记不替代日期。
- TTL 到期只提示检查，由用户判断是否压缩。已到期且有效上下文窗口占用达到 50% 时显示「可考虑压缩」建议；使用子聊天自身的可靠上下文读数与已知窗口，Claude 沿用配置的有效压缩窗口，Codex 使用当前上下文用量，不以累计计费量或运行时长推算。读数未知时明确显示未知，不触发高占用建议；建议仅提供信息，不自动压缩、停止、重派或删除任务。
- 侧栏以父会话为分页单位，子分支只出现一次并递归缩进；父行有独立箭头和直属分支数。展开状态按稳定会话/分支标识保存，选中后代时自动展开祖先和工作区。沿用 `SidebarDisclosure` 的 300ms grid 高度过渡、`aria-expanded` 与减弱动态偏好，行内按钮互为兄弟，不能嵌套。
- 已启用父会话的 `Leader` 标记独立于标题截断区域，长标题及悬停操作出现时仍完整可见。没有未回收子分支时不显示分支展开箭头，仍保留启用标记；已完成分支保留在树中，回收后移出树。
- 「管理分支」绑定具体父会话，只列直属子分支，显示引擎、状态、检查时间、任务和结果，可打开已取得原生 ID 的会话。启动中无原生 ID 的行保留在侧栏，不进入会话搜索可打开结果；点击过期的启动中分支不得清掉当前中心面。后台子会话事件不得切换焦点、添加页签或借用用户草稿。
- 子分支隐藏普通删除/归档与悬停删除入口，右键可前往父会话，也可管理自己的后代。直属父会话可以续期或停止子任务；停止保留记录。模型工具中不提供永久删除能力，旧的回收调用也不得删除会话。整组操作只由用户在根会话的本地主窗口管理视图发起；子会话不能单独归档或删除来拆散任务树。
- 续期默认按子引擎选择 Claude Code 60 分钟、Codex / AGY 30 分钟，可输入 1–1440 分钟覆盖。到期或空闲只是「需要检查」，不自动停止、删除或压缩；等待审批独立显示。已完成、失败、已停止的分支与结果默认保留，进程退场和删除对话是不同的操作。
- 「归档任务组」将一个根会话与全部未删除后代作为整体移出活动侧栏，不移动或删除原生对话、任务、结果及父子关系。归档管理中每组只显示一个入口，可展开查看分支关系与结果，恢复整组后回到原有树形结构。归档及恢复的所有成员标记由原生事务一次更新，不能借普通会话恢复入口拆开一组；归档不会创建永久删除墓碑。
- 「删除整组记录」是独立的危险操作，确认中明确包含根会话、全部后代、对话与结果，不能由归档操作替代。根会话右键同时提供「归档任务组」与红色「删除整个任务组」，均进入已有管理视图；删除还需点击管理视图的删除按钮并明确确认，不调用普通单会话删除，也不在菜单选择时执行删除。子会话、草稿、远程会话及 Web 不提供根任务组删除入口；处理操作期间入口禁用。只要根会话或后代仍在执行、等待人工处理、启动或绑定原生身份，归档与删除都拒绝，不静默停止任务；界面显示原因，用户可以先等待或停止任务。删除失败保留实际剩余状态与错误供重试，不报假成功。
- 归档或删除成功后一次关闭整组页签并清理本地缓存；当前页签属于该组时，按正常激活入口选择最后一个保留页签：冷缓存加载历史、引擎选择同步、草稿与模型设置保留，插件收到激活通知；没有保留页签则清空激活。恢复不自动启动模型或切换焦点。慢历史读取完成不得切回已归档或已删除的会话；永久删除仍由原生状态与事件墓碑阻止晚到输出恢复正文。

## 变更记录

| 版本 | 时间 | 内容 |
|---|---|---|
| v0.92 | 2026-10-15 | 侧栏「全部会话」：跨工作区按最后对话时间从新到旧合成一张表，行上显示工作区名；时钟/文件夹按钮切换，选择持久化。置顶不插队，草稿排在最前 |
| v0.91 | 2026-10-14 | Antigravity 设置增加「Vertex 接入与防护」详情入口；分区展示剩余赠金额度入口、单次/流式调用地址、API 设置三步指南与三道防护官方外链，不显示密钥，不改渠道 |
| v0.90 | 2026-10-13 | AGY 平均 TPS 与分组额度接入；本轮/累计/最新请求用量分离，未知上下文不伪造百分比；权限描述准确映射 headless 能力，登记原生额度刷新 |
| v0.89 | 2026-10-13 | 定制版本地更新包导入、独立摘要校验输入、自动安全等待、取消与失败恢复反馈；登记状态重查，旧宿主与 Web 明确禁用 |
| v0.88 | 2026-10-13 | 推理强度改为文字档位；Antigravity 同名模型按实际等级合并，隐藏无效独立 effort，摘要显示模型实际等级 |
| v0.87 | 2026-10-12 | AGY 1.3.3 协议适配与模型目录同步：可见时定时、获焦及配置变更刷新，隔离旧应答；单一 CLI 快照和校验命令，离线不重置模型；保留文本空白、会话 ID、工具错误与拒绝信息 |
| v0.86 | 2026-10-09 | 取消本地 Codex 已启动轮次的 30 分钟总时限；前端静默回收先核实原生运行存在性，保护长时间任务输出和新旧轮次竞态 |
| v0.85 | 2026-10-09 | Claude 新建渠道及自动命名设置缺省统一为 Sonnet / xhigh，保留已有显式选择，其他来源命名 effort 默认不变 |
| v0.84 | 2026-10-07 | OpenAI / Codex 运行中提供原生引导与下一轮排队；引导等待同回合原生确认，不打断任务；保留流式正文、计时与用量，失败和未知投递保留手动重试，覆盖完成 / 停止竞争 |
| v0.83 | 2026-10-06 | 兼容合法 legacy node/reply 第 0 版读取并原样显示；仅接受精确关联版本，原生/项目 schema 保持；对现有不可用的第 0 版批注写入禁用并说明，布局 CAS 独立 |
| v0.82 | 2026-10-06 | Canvas GET 独立 8 MiB 固定预算，超限准确报数并停止读取、不显示部分内容；其他读取/写回执及投影边界保持，未新增 UI 入口 |
| v0.81 | 2026-10-06 | Spellcast 默认开启连接，常驻持久化开关、状态和刷新 / 重连；离线可关闭，配置错误禁用，保存和设置事件隔离晚到请求；关闭保留未知写入回执，不启动服务、模型或执行任务 |
| v0.80 | 2026-10-06 | 自动命名模型下拉支持独立来源与模型联合选择，保留不可用来源，按来源显示 effort；Windows WebUI 隐藏原生标题栏与重启控件并阻止原生窗口 API 调用 |
| v0.79 | 2026-10-05 | Leader 模型策略改为始终可见的三项文字按钮，区分不限制、仅允许所选模型与禁用；空选阻止保存，目录加载不锁住策略，列表按 200ms 展开收起 |
| v0.78 | 2026-10-04 | 会话自动命名：显示优先级手动 > 自动 > 原标题，手动标题即锁；设置 → 通用 → 行为新增「自动命名会话」开关（默认关）与「命名模型」；重命名改用专用弹窗：未改动不保存、留空恢复自动命名、「生成标题」的进行中 / 成功 / 已合适 / 失败反馈，关闭后晚到结果丢弃；记录 React 18 下 base `Input` 的 `ref` 不生效，`PromptDialog` 改用 `groupRef` 恢复打开即聚焦全选 |
| v0.77 | 2026-10-04 | 明确 Leader 的单任务调度定位；Claude/Codex 子聊天默认 TTL 60/30 分钟，到期时间与高上下文压缩建议可见 |
| v0.76 | 2026-10-04 | 新对话可在首条消息前手动开启 Leader；首轮原生身份绑定、准备阶段取消与草稿隔离 |
| v0.75 | 2026-10-04 | Leader 完成后保留任务树；由用户整组归档、恢复或明确永久删除，取消模型与旧单分支回收入口 |
| v0.74 | 2026-10-04 | Leader 启用标记不随长标题截断；明确无未回收子分支时的侧栏显示 |
| v0.73 | 2026-10-04 | Claude 的 Stop、全局 Esc 和排队「发送」统一原生打断，包括启动、无后台任务、waiting、requires_action 与电脑操控；移除 false / 写入失败 / 5 秒后再次点击的终止兜底，明确正在停止与原生重试；启动前停止在进程登记后补发；后台空闲 ACK 恢复等待、有效 ACK 不跨回复或被迟到活动覆盖；CLI 失败保留 errors 原文。历史空会话恢复与强制结束本次不提供；§3 同步规则 |
| v0.72 | 2026-10-03 | Claude 原生后台等待期间的发送与停止对齐原生 CLI（取代 v0.71 的「排到后台任务之后、停止与立即发送一律终止」）：CLI 空闲而后台任务仍在时，输入框消息（`sendWhileBusy`）立即写入存活的 CLI（不新建进程、不打断后台任务；`Ok(false)` 撤销乐观更新后按当时状态回队首或普通发送，`Err` 显示错误并把文本留在队首、标记 `noLive` 到最终 `done` / `error` 才发出）；回复生成中发送的消息仍排队，到下一个空闲等待边界每次只发一条；非 Claude、运行已终止、computer-use、没有启动记录、启动后批准目录授权或改过模型 / effort / 渠道 / 权限模式（别名与完整 id 互换不算）时仍排队到最终 `done` / `error`；回复生成中、`requires_action`、有待答提问 / 授权 / 计划卡属暂时性不满足，在随后的空闲边界重新检查，满足即走存活通道；回复生成中且有非 ambient 运行 / 暂停任务时，停止只打断当前回复（后台任务继续、打断的响应在 CLI 确认时以 `turn_complete.interrupted` 封存而不是错误；队列停靠，任何显式发送解除停靠；打断后 1 秒内（CLI 已确认并空闲）再点停止视为双击，CLI 5 秒内不响应则下一次点击升级为终止）；排队行「立即发送」按状态写入存活 CLI / 只打断回复 / 终止后发出；其余状态的停止（空闲等待、`requires_action`、无后台任务、computer-use、非 Claude）仍终止整个运行及后台任务；宿主聊天回执把被打断的回合判为失败；§3 补充规则 |
| v0.71 | 2026-10-03 | Claude 原生后台任务：输入框上方「任务」胶囊列出原生任务目录与真实状态（运行中 / 暂停 / 已完成 / 失败 / 已停止 / 未知）；回复结束后后台等待显示「等待后台任务」，等待权限或提问显示「等待你操作」，二者都不被 30 分钟静默回收误清理；状态标记区分呼吸点 / 绿点 / `!` / `■` / `?` / `Ⅱ`，ambient 观察任务为静止空心圆环；类型标签统一本地化、未映射类型显示「原生任务」；终态证据缺失（收尾 / 进程退出 / 无目录的历史异步 Agent，含启动回执文本）显示「未知」，用户停止显示「已停止」；后台等待期间发送的消息排队到最终 `done` / `error` 才发出，立即发送与停止都会终止仍在运行的后台任务 |
| v0.70 | 2026-10-03 | 重开恢复同认证配置下的订阅资料与额度缓存，保留原采集时间和过期规则；同账号资料可在额度过期后继续显示 |
| v0.69 | 2026-10-03 | Leader 回收整批后正常激活剩余页签并加载冷历史；会话搜索过滤无原生 ID 的启动中分支 |
| v0.68 | 2026-10-02 | Leader 原生会话树、直属父会话管理、TTL 检查与递归回收确认；登记分支刷新反馈 |
| v0.67 | 2026-10-02 | 常驻额度入口增加五小时与七天重置时间，跨日/跨年补日期，本地时区显示；窄状态栏换行且失效时间随额度清理；§7 同步 |
| v0.66 | 2026-10-02 | 订阅详情按钮改为「更新信息」，加载提示同步为「正在更新信息…」，覆盖账号、计划与额度；§7 同步 |
| v0.65 | 2026-10-02 | 订阅额度详情添加登录邮箱与计划名称，复用受保护初始化回复；同账号被动更新保留身份，身份/渠道切换一同清理；§7 同步 |
| v0.64 | 2026-10-02 | 修复显式额度查询与非必要流量开关的冲突；旧额度标注后最长保留一小时，按钮改为「更新用量」，时间表明最后有效快照；§7 同步 |
| v0.63 | 2026-10-02 | 定制版 Claude 额度移到输入框下方，独立详情与手动刷新；正常对话通知驱动缓存更新，未知/真实 0/过期和账号渠道切换明确区分；§7 同步 |
| v0.62 | 2026-09-28 | 文件 Markdown 预览换 Streamdown：GFM 表格/代码块（Shiki + 行号 + 复制）/KaTeX 数学/Mermaid 图（懒渲染）/CJK 支持，shadcn token 桥接语义 token 随暗色翻转，控制按钮文案入 `files.markdown.*`；§3 补充规则 |
| v0.61 | 2026-09-24 | 渠道下拉收起前归还触发按钮焦点，修复 Codex 切换供应商后面板跳到 Claude Code；增加焦点回归用例，浏览器夹具覆盖多引擎与真实聚焦的渠道选择；§3 补充规则 |
| v0.60 | 2026-09-27 | 对话区分屏：侧栏拖拽 / 右键 / 格子标题栏入口，边带切分 + 中心替换、格子拖动重排与内容互换、分隔条比例（最小 220/140px）、每格独立输入框与队列、聚焦格跟随页签条高亮、布局持久化并随页签关闭收敛；§3 补充规则 |
| v0.59 | 2026-09-24 | 计划预览与人工审批统一 UI：时间线计划卡 + 输入区审批 dock（批准并执行 / 提出修改 / 暂不执行，执行权限快照旁注，CAS 冲突只读快照；暂不执行收起 dock，卡片「继续审批」重开），九状态可访问徽标，完整计划预览层（Esc/背景只收起不审批），与插件会话模式双向互斥，重开会话经 `listPlanReviews` 恢复；§3 补充规则 |
| v0.58 | 2026-09-24 | 排队消息可调序：每行新增「上移 / 下移」箭头（`moveQueued(id, "up" \| "down")`，方向按用户看到的列表——上移更晚发送、下移更早发送，越界 no-op），仅队列多于一行时渲染，首尾行禁用对应方向；行首编号随行重算；§3 补充规则 |
| v0.57 | 2026-09-24 | 设置 → 通用 → 外观新增「界面缩放 / 界面字体 / 代码字体」：缩放抽出 `src/lib/zoom.ts` 与状态栏 ±、快捷键共用一份存储并事件同步；字体覆盖根 `--font-inter` / `--font-mono-source` 变量（系统默认（内置 Inter + 系统回退，与旧「系统」选项合并；旧值与已安装字体名归一到系统默认）/ 自定义），自定义为上传字体文件（原生对话框选择 TTF/OTF/TTC/WOFF/WOFF2，Rust `read_font_file` 校验魔数与大小上限，前端 FontFace 注册为固定家族名，重选替换旧 face），读取失败给本地化错误并保留原选择，路径持久化、再次进入自定义自动重新应用；代码字体同步作用于聊天代码块与内置终端（终端热更 + refit），bootstrap 首帧前预应用；修复自带 Tailwind 的插件（kimi-lb 等）改写并成环 `--font-sans` / `--default-font-family` 导致字体设置静默失效：宿主在 `:root` 无层重推字体栈；§3 补充规则 |
| v0.56 | 2026-09-24 | 收起的 worktree 子行聚合显示运行中状态点：折叠态下子行内显示与会话行同一套 `sidebar-thread-status` 呼吸点（全部退避重试降为静态点），展开后让位给各线程行；§3 worktree 条目同步 |
| v0.55 | 2026-09-24 | 设置搜索铺满所有内置设置页：Web 访问（含藏在「公网访问」面板里的四行）、11 个 CLI 引擎页（按各页真实行集生成）、智能体与提示词 / Skills 页签、工作区分组/项目/已授权目录；新增 `activatorAnchor`（命中前先点开页签或折叠卡，已开就不点）与 `labelText`（品牌名不翻译）、可省略的 `sectionKey`，`SettingsSectionLabel` / `PillTab` / CLI `RowShell` 都能当搜索目标；§3 更新规则 |
| v0.54 | 2026-09-24 | 设置搜索可搜页面内部的行：左导航搜索分两条 lane（「命中行」按页面分组、行内显示「标签 + 所在卡片」，点选/回车打开页面并滚动到该行、1.2s 内侧 focus ring 高亮；「命中页面」仍是页标题子串过滤），行索引为声明式（`settings-search.ts` + 内置页清单 `builtin-search.ts`），通用页全量覆盖；§3 补充规则 |
| v0.53 | 2026-09-24 | ⌘L 会话搜索面板新增检索统计行：内容 lane 存活时显示「正在检索… / 耗时 {{time}} · 共检索 {{total}} 条消息 / 检索失败」；后端 `search()` 返回 `elapsedUs` + `totalMessages`，耗时只计查询本身（看板计数在计时外）；§3 补充规则 |
| v0.52 | 2026-09-24 | 设置「电脑操控」移除拖拽授权引导：删掉“重启生效 / 把图标拖进授权列表”提示与可拖拽 App 图标，macOS 授权只保留「打开系统设置」深链（`computer_use_open_permission_settings`）；同步删除 `computer_use_drag_source` 命令、`tauri-plugin-drag` 依赖与 `drag:default` 权限；§3 更新权限行规则 |
| v0.51 | 2026-09-24 | AskUserQuestion 多题卡片：单选自动前进、多选逐题确认与单选/多选样式区分 |
| v0.50 | 2026-09-23 | 桌面宠物（§4.3）：透明置顶宠物窗口的点击穿透/拖动/右键缩放交互、状态气泡动效时长、位置与尺寸记忆、多会话轮播；移除宠物改用 `ConfirmDialog`（danger），后端宠物错误码本地化 |
| v0.49 | 2026-09-23 | Worktree 展开/收起补齐动效：「WORKTREES · n」分组原来是条件渲染、点击即闪现，现抽出 `SidebarDisclosure`（grid-rows 1fr⇄0fr、300ms、收起动画结束才卸载、`inert` + `aria-hidden`）供分组与线程列表共用，子行维持同一实现；新增浏览器 fixture 逐帧采样（`sidebar-collapse.html`）与 jsdom 卸载时序用例；新增 §2.4 展开/收起动效规则 |
| v0.48 | 2026-09-23 | 修复打包版插件样式全丢：启动占位样式从 `index.html` 内联 `<style>` 移入 `public/boot.css` 外部文件（Tauri 会给内联标签加 nonce，nonce 让 `'unsafe-inline'` 失效，运行时注入的插件样式表全被拒）；`tests/platform-build.test.ts` 增加守卫（index.html 无内联 style/script + style-src 保留 'unsafe-inline'）；§5 补充规则 |
| v0.47 | 2026-09-23 | Git worktree 子工作区全链路：workspaces 表恢复 kind/parentId 先例并迁移旧版导入；侧栏「WORKTREES · n」分组挂载子行（分支名 + PR 徽标 + 脏文件数，locked/prunable 明说）；三来源创建对话框（从 PR / 新分支 / 已有分支，PR 解析走 `pull/N/head` 不依赖 GitHub 登录，gh CLI 仅增强）即交即走 + 进度行三态可取消可重试；删除分级确认（未提交/未推送/未合入预检、默认保留分支、后台直接删）与父行移除/归档级联提示；§3、§5、§6、§7 同步 |
| v0.46 | 2026-09-23 | 崩溃不再白屏：新增三层兜底（启动 watchdog + 全局 error/unhandledrejection 捕获 + 顶层 ErrorBoundary）与 `CrashScreen` 全屏错误页，显示具体原因、可展开技术详情与重新加载/复制/退出动作；崩溃报告本地留存供反馈；§5 补充规则 |
| v0.45 | 2026-09-23 | 新增设置「电脑操控」页与 `/ccgui-cua <任务>` 指令（内置指令组）：指令只为该次发送挂载截图/输入驱动，引擎不支持时明确拒绝而非静默降级；权限行读真实系统状态并给拖拽授权入口；虚拟光标由 App 全程强制显示，模型无法关闭；全局 Esc 急停仅在电脑操控回合期间武装；§3 补四条规则 |
| v0.44 | 2026-09-23 | 升级后首启自动打开版本更新页签并标「新版本」：上次运行版本记在 `localStorage`，首次安装 / 版本没变 / 降级 / 本地没有该版本条目都不弹；标记 = 页签强调色圆点 + 页头胶囊，关掉页签即已读；§3 补充规则 |
| v0.43 | 2026-09-23 | 分支选择器列出远程跟踪分支（本地在前、远程在后，行尾「远程分支」徽标，跳过 `origin/HEAD`）：刚 fetch 的分支可搜可切；选择远程分支物化为同名本地跟踪分支（已存在则切换，不覆盖本地提交）；§3 补充规则 |
| v0.42 | 2026-09-23 | MCP 连接检测改为打开页面即自动跑（只补没有新鲜结果的条目，3 分钟窗口内复用缓存，配置一变成指纹自动只补变化项），手动「检测全部」为强制重跑；检测改为最多 4 个并行（原先串行）；标题行显示「状态更新于 …」；§3 与 §7 同步 |
| v0.41 | 2026-09-23 | MCP 页引擎选择器改为与 Skills 同形的 Chip + 品牌图标（共用 `Chip`）；新增「连接检测」——显式按配置启动/连接并握手，行内给已连接/需要登录/连接失败状态（与 CLI 会话上报的运行时分区分开），本机地址绕开环境代理；Claude 用户级与 local 来源可就地启停（写 `.claude.json` 的 `projects[<ws>].disabledMcpServers`，已与 `claude mcp list` 对拍）；§3 补五条规则、§7 登记检测入口 |
| v0.40 | 2026-09-23 | MCP 覆盖全部已接入 CLI：新增 Kimi / Grok / OMP / OpenCode / Antigravity / Qoder（含 CN）/ dsh 来源，PI 显式标注不内置 MCP；grok、opencode 开放启停（本机 CLI 验证过语义），其余来源只读并给可本地化的原因码；清单为空时列出本页读取的来源文件，页签支持引擎深链；输入框 `/mcp`（选择器点击或提交）弹出当前引擎的 MCP 面板，与设置页共用同一份数据；§3 补两条规则、§7 登记面板刷新 |
| v0.39 | 2026-09-23 | 终端路径链接改为修饰键点击才唤起文件管理器：macOS `⌥`+点击、Windows/Linux `Ctrl`+点击，普通单击不再直接触发；macOS 同步关闭 xterm 的 `altClickMovesCursor` 让出该手势，Windows/Linux 保留；§3 补充规则 |
| v0.38 | 2026-09-23 | Skills 发现页可看详情：行主体点开弹窗，按需回仓库读 `SKILL.md`（描述 + 正文 + 安装），读不到时说人话并给仓库入口；skills.sh 的 id 与仓库目录名按「同名 / 去仓库前缀 / `:`→`-`」对齐，安装与详情同一套规则（修掉 vercel-labs 这类条目的 `SKILL.md not found`）；§3 补充规则 |
| v0.37 | 2026-09-23 | Skills 行内不再挂「纳管」按钮：本地技能的纳管入口只在详情面板（勾选「同步到」的引擎同样会触发纳管），行内只剩引擎同步态与可选的「更新」；§3 补充规则 |
| v0.36 | 2026-09-23 | Skills 行内引擎图标：自有本地副本的禁用态不再给图标降透明度（只用 `cursor-not-allowed` 与 `title` 表达不可点），避免读成副本丢失/渲染坏了；§3 补充规则 |
| v0.35 | 2026-09-23 | 新版本说明改为中心页签：发现更新时自动打开并排在页签条最尾，正文优先用更新清单 `notes`、否则回落本地同版本条目；浮层「稍后」不再影响页签内容；状态栏版本号改开该页签，页头提供「立即更新」与「检查更新」（刷新型反馈 + 与设置页共用的结果行，含「已是最新版本 · 最新版 vX（日期）」），按版本翻页的版本记录弹窗随之下线；§3 补充两条规则 |
| v0.34 | 2026-09-23 | Skills 支持全部已接入 CLI（Claude / Codex / Kimi / Grok / PI / OMP / DeepSeek / Antigravity / Gemini / OpenCode / Qoder / Qoder CN / Hermes + 隐藏的 agents）：行内同步态改为可点的引擎图标（三态 + 只画有副本的引擎 + 自有本地副本不可取消），详情页加「活动情况」与「同步到」图标列表并固定底部「从所有 Agent 移除」，多引擎列表限高滚动；§3 同步规则 |
| v0.33 | 2026-09-23 | 增加聊天内插件会话模式与接力首版：显式确认最新版、多轮规划、停止与恢复、退出锁；登记插件引擎列表刷新入口 |
| v0.32 | 2026-09-23 | 性能诊断页新增「渲染性能面板（react-scan）」开关：默认关闭、即时生效并持久化，打包版仅高亮与次数；入口先装 devtools hook 再动态加载 bootstrap/overlay；§4 同步 |
| v0.31 | 2026-09-23 | 性能诊断从「社区与反馈」页移出，改为设置「其他」分组下的独立页面（说明 + 「查看性能诊断」按钮），不影响状态栏入口与弹窗行为；§4 同步 |
| v0.30 | 2026-09-23 | 诊断统一五分钟/60 条；默认复制限长摘要、完整 JSON 文件导出；默认开启、持久化开关及关闭清理语义 |
| v0.29 | 2026-09-23 | 大型过程组每页 40 条及搜索定位；状态栏与社区反馈加入本地性能诊断入口，规定隐私、采样限制、复制失败提示，复制时长复用 COPY_FEEDBACK_MS |
| v0.28 | 2026-09-23 | 新增设置「能力扩展」分组的 UI 约定：Skills 的引擎同步圆点带可访问名；MCP 把配置态与运行时态拆开、只读来源用带原因的锁而不是假开关；§7 登记 Skills / MCP 刷新入口 |
| v0.27 | 2026-09-23 | 修复「新建会话/点击会话后中心面不跳转」：新建会话（侧栏、页签条 +、快捷键）、工作区行 +、点击会话线程、新建浏览器、打开文件与插件 `openCenterTab`/`selectSession` 统一先清掉其他中心面（`center-surfaces.ts`），页签高亮与画面一致；§3 补充规则 |
| v0.26 | 2026-09-23 | 设置页导航插件条目改用插件真实品牌图：`icon` → manifest 素材（`plugin_read_artwork`）→ `layout-grid` 兜底；§2.2 与 §3 同步规则 |
| v0.25 | 2026-09 | 设置页导航可折叠分组标题改为「标签 + 尾随箭头」，标题文字与静态分组标题同一左列对齐；§3 补充规则 |
| v0.24 | 2026-09 | 插件详情页右栏「权限」改称「权限（CCGUI权限）」（英文 `Permissions (CCGUI)`），避免被读成电脑系统权限；§3 补充规则 |
| v0.23 | 2026-09 | 插件详情页右栏「链接」三项各加目标图标（GitHub 标记 / 发布标签 / issue 圆点，14px、`aria-hidden`），外部跳转箭头保留；§3 补充规则 |
| v0.22 | 2026-09 | 截图大图预览补右上角 `X`，并修好空白背景点击关闭（`ModalShell` 的 `isDismissable` 从里层 `Modal` 移到 `ModalOverlay`，整个 shell 的弹窗都受益）；§3 补充规则 |
| v0.21 | 2026-09 | 官方插件徽标整块可点，跳转品牌账号 `zhukunpenglinyutong`（`title` 报出目标主页）；徽标加 `w-fit`，不再被右栏 flex 列拉伸成整行色块；§3 补充规则 |
| v0.20 | 2026-09 | 市场安装按 manifest 的 `icon` 把索引品牌图落地到插件目录（Release 三件套不含 `docs/` 素材），插件页签的素材回退在离线时也能显示品牌图；§3 补充规则 |
| v0.19 | 2026-09 | 官方插件开发者列只显示紫色「CCGUI官方插件」徽标（不再展示账号头像/用户名，详情页右栏同规则）；下拉选项改为 CCGUI官方插件 / 社区插件 |
| v0.18 | 2026-09 | 插件市场官方插件在开发者列与详情页右栏标记紫色「官方」徽标（`isOfficialPlugin`）；排序下拉改为综合排序 / 官方 / 第三方 / 下载量，官方与第三方同时收窄列表；§3 补充规则 |
| v0.17 | 2026-09 | 对话浮动滚动控件按滚轮方向切换「回到顶部 / 回到底部」箭头，点击两侧均平滑滚动（回底落定后再硬钉吸收长高内容），仅滚轮触发显示、回底或空闲 1.5s 隐藏，reduced-motion 下瞬时跳转；§3 补充规则 |
| v0.16 | 2026-09 | 聊天右侧面板插件页签改为只显示图标（`label` 转为 `title` / 可访问名，无图标回落插件素材 → 首字母瓷砖），内建文件/变更保留图标+文字；§3 补充规则 |
| v0.15 | 2026-09 | 远程 web 端目录授权卡不再渲染「允许访问」（web 桥刻意不路由 `grant_root`），改为原因说明 + 拒绝；§5 补充规则 |
| v0.14 | 2026-09 | 撤销斜杠指令 chip：输入框、已发送气泡、排队行一律按原文渲染 `/name`（删 `command-chip` / `command-token` / `command-label` / `command-chip-policy` 及其样式、fixture、i18n 文案）；保留「跳转后真的给光标」与「草稿恢复光标落文本末尾」；§3 移除 chip 规则 |
| v0.13 | 2026-09 | 插件详情页右栏「开发者」可点击跳转 GitHub 主页（仅当能解析出 GitHub 账号，否则保持纯文本）；§3 补充规则 |
| v0.11 | 2026-09 | 草稿恢复（「创建插件」预填命令）后光标落在文本末尾；§3 补充预填草稿的光标落点规则 |
| v0.10 | 2026-09 | 插件市场支持索引 `icon` / `screenshots`：列表、详情页头部与已安装行共用插件图标，缺失回落确定性首字母瓷砖；详情页效果图缺省不渲染；§3 补充素材可选规则 |
| v0.9 | 2026-09 | 跳转聊天后输入框必须真的拿到光标（`focus-composer.ts` 按时间窗重试，带 fixture 回归） |
| v0.7 | 2026-09 | 插件中心页头新增「创建插件」（开新会话并预填内置 `/ccgui-plugin-creator`）；§3 补充页头按钮「等待 / 前提不满足」两类禁用规则 |
| v0.6 | 2026-09 | 插件详情页滚动契约：右信息栏限高并独立滚动，README 长代码行在正文列内横向滚动；§3 补充规则 |
| v0.5 | 2026-09 | 插件详情页右栏新增「最近更新时间」（索引 `updatedAt`，缺失不渲染）；§3 补充时间字段规则 |
| v0.4 | 2026-09 | 插件入口图标由拼图（`puzzle`）改为宫格（`layout-grid`），侧边栏 / 插件中心页签 / 设置页兜底三处统一；§2.2 补充图标取用规则 |
| v0.3 | 2026-09 | 插件市场开发者列改用 GitHub 真实头像（失败回落首字母瓷砖）；补充§3 头像规则 |
| v0.2 | 2026-09 | 插件市场改为表格化列表（分类 chips 带计数、排序、搜索、行内单一状态）；详情页改「左正文 + 右信息栏」；补充§3 列表状态规则 |
| v0.1 | 2026-09 | 首版：设计基础、状态规范、刷新/复制动作反馈、刷新入口清单 |
