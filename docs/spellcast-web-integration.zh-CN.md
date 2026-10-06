# Spellcast 受控网页工作台

## 调查依据与边界

本次核对本机 `G:\VibeProj\spellcast` 的提交 `4d4519c`（package 0.4.28），并查看 [上游仓库](https://github.com/Vanyangyang/spellcast)。本地实现作为接口依据；上游简介不代表本机服务已具有网页授权能力。未读取运行数据库、助手记录、密钥、令牌或配对码。

| 能力 | 本地源码确认 | 本次 ccgui 适配范围 |
| --- | --- | --- |
| 项目记录 | `src/project-record-api.ts`、`spellcast-bridge/src/project_records.rs`：项目、开发对象、记录分别有 ID/revision；记录含目标、范围、状态、结果、边界、下一步、来源引用 | 项目、对象、记录读取；记录新建/修改 API。写入缺窗口凭据时明确拒绝；未接项目管理、归档/还原、规划对象修改 |
| 来源引用 | `SourceReference {label, uri, version}`；引用不是外部原件，JSON 导出也声明原件未包含 | 展示引用原文，不自动读取 URI、下载或上传原件 |
| 历史与检索 | `project_record_store.rs`：项目内 SQL LIKE 检索 title/goal/result/boundaries/next_step，支持状态与归档过滤；不可称语义检索或全文文件搜索。历史保存 revision、actor、operation、request_id、snapshot | 记录检索与只读版本快照；不返回 actor 的来源、任务或目录元数据 |
| 创建/编辑项目记录 | 窗口 POST 需私有窗口凭据及可信 Origin；本机管理 API 用独立 OS-owner 凭据并核验实际 Codex 任务；Agent 修改需已批准且未过期的项目 token。expected_revision 防覆盖、request_id 与正文/执行者绑定防重放 | 固定 put_record API，不借用回发插件密钥或 Agent 项目 token。当前缺安全窗口凭据交接，默认不可写 |
| Canvas | `src/types.ts`、`spellcast-core/src/canvas_batch.rs`：objects/content_revision、items/revision、compositions、anchored annotations、proposals 分离。work_record 卡只存项目/记录 ID；删卡不会删记录。冲突与用户修改可能形成提案；批量请求有版本读取与防重 | 用户画板可视化、文字卡片新建/编辑、布局草稿显式保存、分组与批注；批量 API 支持 text/image/shape/work_record/sigil、字段修改、place/compose/annotate/remove_annotation/ungroup。不透传 messages、任务/宿主元数据或提案原始请求 |
| 气泡 | `ThrownBubble` 带来源/节点/上下文；keep 保存到 Canvas，dismiss/expired 是生命周期动作。独立旁念由 App 开关及 Observer ticket 决定；保留气泡不等于写入 Memory | 生命周期元数据查询、用户显式新建本机气泡（可带 node_id 关联）。不伪造旁念；上游无已核实的全量存活目录或原位编辑接口。本次未接 keep/dismiss/Memory |
| 法阵 | `sigils.rs`、`sigil_api.rs`：draft → frozen → running/paused → completed/aborted/archived；材料按画板对象/版本关联，计划按 repository/worktree 关联，没有项目 ID。冻结存输入哈希与获准命令；启动/派发/验证可能创建 worktree、投递任务、运行命令 | 列表、计划/状态/步骤灯，草稿新建/修改及材料关联 API。缺写凭据时明确拒绝；保存不会冻结/执行，执行与控制路由均未接入 |

Spellcast 的本机 HTTP 服务绑定 loopback（`src-tauri/src/lib.rs::serve`），Host/Origin 守卫在 `spellcast-bridge/src/api.rs`。项目 GET 本身不校验项目授权；CORS 和目录别名不能替代网页授权。完整工作台按单用户整个用户画板/项目范围设计，不因为 Canvas 无 project_id 而强制永久逐项目 ACL。

现有 `%USERPROFILE%/.ccgui-next/plugins/spellcast-canvas-bridge` 0.1.2 负责把 Canvas 请求回发给原 Claude 聊天，且 Web 模式不启动；未修改其安装文件、配置或回发协议。Canvas 的交互作品、任意 HTML/artifact、来源文件组件刷新、数据绑定未接；node 提供可见文字，reply/block/source_table/source_skeleton 仅提供有限内容或类型/ID，不能称完整 Canvas 渲染器。

## 设备鉴权核实与修复

`web.rs::gate/ws_handler` 在云端 relay 路径核对服务端解析的 HttpOnly 设备 Cookie 与 `web_device_get(...).approved_at`；未批准设备进不了 WS 命令分发。新命令走同一 dispatcher，没有独立 HTTP 服务。浏览器不能在 args 中传设备身份。新增 Spellcast 功能每次再查批准记录；原 LAN token 模型保留，但匿名 token 不足以访问新功能。

P1：回执读取故障或缺失均保持 outcomeUnknown；浏览器额外防御旧服务把 ledger 查询错误标成已知失败的情况，不能清掉 pending 换新 ID 重发。

P2：写入取得 mutation_lock 后，服务端再次用真实设备 ID 查批准记录，随后才 reserve/POST；撤销后的排队请求不再发出。已经发出的请求可能完成，撤销不回滚它。

## 未启用方案

网页仍只访问现有 ccgui 认证通道；桌面后端向固定 `http://127.0.0.1:47194` 发出白名单请求。没有任意 URL、路径、HTTP 方法、请求头、文件/命令代理。禁止代理、重定向、自动重试；请求最多 1 MiB、响应最多 2 MiB、总超时 5 秒，错误不返回上游正文。

完整模式仅在本机启动环境 `CCGUI_SPELLCAST_WORKBENCH=1` 时启用；缺失即关闭，没有浏览器启用接口。此前实现的 `CCGUI_SPELLCAST_READ_PROJECTS` 只读 allowlist 保留为可选的较窄模式，不是完整工作台的必需授权体系。

需确认的具体范围：允许现有及后续通过原流程批准的网页设备访问本机全部 Spellcast 项目与用户画板，编辑支持的 Canvas 内容，并显式显示本机气泡。若只允许 dot 的那一个设备，而当前还批准了其他设备，这套设备级授权不能称为仅 dot；需先明确使用原设备列表收敛访问，还是加有限设备范围。本轮未读取设备 Cookie/配对码，也未设置环境变量、改监听/端口/防火墙/部署/设备授权、启动或重启应用、提交或推送。

确认且原生/构建验收通过后才安排：保持已有认证与 loopback → 在本机启动环境启用开关 → 检查现有单实例后完整重启 → 验证已配对读取/编辑与未批准/撤销设备拒绝 → 显式操作合成测试卡片。移除开关并完整重启可关闭；不能删除未知回执来“重试”。**本轮未执行这些步骤。**

记录/法阵写另需安全凭据交接：上游私有 `x-spellcast-window` 仅由桌面主窗口 IPC `project_window_key` 暴露，没有跨应用交接接口。预留的 `CCGUI_SPELLCAST_WINDOW_KEY` 仅 enabled 时读取，当前未配置或获取任何值；它不接受浏览器输入。OS-owner 项目 key、回发插件 host-link key 和 Agent token 不能替代。上游 headless server 有 `SPELLCAST_PROJECT_UI_KEY` 显式配置，但正在运行的桌面没有同一配置接口，不能据此要求用户换服务或盗取窗口 key。桌面写入仍欠上游安全的本机有限授权/凭据交接接口；本轮未改 Spellcast 源码。

固定 API、CAS、防重和明确缺口见 [spellcast-web-api.zh-CN.md](./spellcast-web-api.zh-CN.md)。

## 验证与后续

2026-10-06，用户批准本次有限合成验证在同一原生 PowerShell 后端使用 Full Access。以下四组均串行执行一次并跟到终态，退出码均为 0；没有安装依赖、修改 ACL/网络/凭据、启动真实 Spellcast 服务或调用模型。

| cwd | 实际命令 | 实际用例 |
| --- | --- | --- |
| `G:\VibeProj\spellcast` | `cargo test --offline --locked -p spellcast-bridge --lib canvas_receipt_tests -- --nocapture` | 7 passed，0 failed，0 ignored |
| `G:\VibeProj\spellcast` | `cargo test --offline --locked -p spellcast-bridge --lib canvas_cleanup_tests -- --nocapture` | 10 passed，0 failed，0 ignored |
| `G:\VibeProj\ccgui-custom\src-tauri` | `cargo test --offline --lib spellcast::workbench::` | 28 passed，0 failed，0 ignored |
| `G:\VibeProj\ccgui-custom` | `node node_modules/vitest/vitest.mjs run src/features/spellcast/use-workbench-mutation.test.tsx` | 7 passed，0 failed，0 ignored |

**共 52 项，仅为上述四组，不是全套验收。** receipt 测试的合成画板为 4,827,245 字节，裸回执为 290 字节，旧响应为 4,828,460 字节。覆盖旧响应与 organize 兼容、持久化和失败回滚、回执校验、超限/取消后的 pending，以及不确定结果不重发。结果不能替代精确提交的 `maint:check`、生产构建或真实已配对设备端到端验收；这些阶段必须分别记录证据。

此前受限权限下的启动拒绝属于历史执行环境证据，不再表述为当前测试仍无法运行。范围和原因边界见 [历史执行阻塞记录](./spellcast-execution-blocker.zh-CN.md)。标准 Vitest 入口现已成功，旧 in-process TypeScript 转译诊断脚本已在仓库外备份后移除；三个原始 Spellcast Vitest 测试文件均保留，没有删除测试或降低断言。

有限端到端验收只允许全新临时库和合成项目，不载入真实项目，不调用模型；原有两个已批准设备及测试期间新批准设备的工作台范围仅适用于这次验收，不是长期授权。离线播种可通过 `Bridge::open(Headless, 0, path)`、`project_user_mutate` 和 `canvas_batch_receipt` 完成，不访问鉴权路由、不获取或配置 UI key。项目表与状态使用同一 SQLite 文件；工具关闭并重开核对后释放锁，服务启动时再显式指定 `SPELLCAST_STATE_FILE`。

离线播种不构造 router，因此不启动 worker。后续 headless server 的标准 router 会启动空合成库上的法阵轮询和反馈 worker；它们与模型 observer 不同，模型 observer 必须保持关闭且不配置 Claude runner。第一轮只做项目读取、历史查看和 Canvas batch/receipt，不做记录或法阵在线写入。真实已配对 UI 端到端验收尚未执行；激活、撤开关、重启关闭核对和合成数据清理由独立受支持执行方式与父助手协调，不能依赖即将退出的 CCGUI 会话继续执行。
