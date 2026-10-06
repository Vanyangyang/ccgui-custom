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

## 默认本机连接（protected.27）

网页仍只访问现有 ccgui 认证通道；桌面后端向固定 `http://127.0.0.1:47194` 发出白名单请求。没有任意 URL、路径、HTTP 方法、请求头、文件/命令代理。禁止代理、重定向、自动重试；请求最多 1 MiB、总超时 5 秒。protected.28 仅 Canvas GET 使用独立固定 8 MiB 预算；其他读取、所有写响应/回执继续为 2 MiB。保留长度预检与流式累计硬限，超限不返回部分内容，错误不返回上游正文。此兼容修复只需升级 CCGUI，不要求修改/重装 Spellcast，不改变已有读取授权范围或窗口写权。

用户已明确授权当前及以后批准的 ccgui 网页设备持续访问全部本机 Spellcast 项目/画板及已支持的写接口。启动和打开入口通过固定 `/api/projects` GET 探测现有服务，不要求环境变量或逐项目白名单，不启动 Spellcast、Claude、Observer、法阵或模型。

连接选择保存在已有 `settings.json` 的 `spellcastConnectionEnabled`：缺失且无旧 env 时默认开启；已保存的 true/false 优先，尤其旧 env=1 不能覆盖用户明确关闭。首次启动仅在该字段缺失且旧 `CCGUI_SPELLCAST_WORKBENCH` 存在时迁移旧值（严格 `1` 为开，其他显式值为关）；以后移除 env 也不会丢失关闭。无 env 不写入默认值。设置文件损坏或无法读取时不能默默重置；接口显示配置错误。开关只原子修改这一字段，保留其他设置，不生成配对 key，不应用代理或启动进程。

入口为设置 → 工作区 → Spellcast，显示连接开关、已连接/未连接/已关闭及错误，提供「重新连接」。服务未运行时仍可关闭或保存开启，重新连接仅重读现有服务。旧 `spellcast_status/query` 使用同一动态连接状态、全项目批准范围和返回前检查；`CCGUI_SPELLCAST_READ_PROJECTS` 已不是生产读取门禁，不能旁路关闭。已批准设备可以操作新开关；`update_app_settings` 中该字段的实际变更同样在持久化锁内复用设备批准检查，无关设置权限保持原行为，旧客户端省略字段时保留已有关闭值。

每次 Web 调用使用服务端设备 Cookie 解析身份并查询批准记录；未配对、匿名 LAN token、已撤销设备都被拒绝。读取发送前、释放内容/状态/回执前再次检查设备与开关。写入在写锁后、reservation 后发送前复查。关闭阻止后续新读写与排队写入；已交给 HTTP 客户端的在途写入可能完成，关闭不回滚它。真实结果照常写入 durable receipt，但关闭/撤销后不向设备释放内容，客户端保留 unknown/pending；重新启用并获批准后只核对原 requestId，不自动重发。此次只做源码、合成回归、本地提交和标准检查/构建；安装与真实配对设备验收交独立本地 Codex。

记录/法阵写另需安全凭据交接：上游私有 `x-spellcast-window` 仅由桌面主窗口 IPC `project_window_key` 暴露，没有跨应用交接接口。预留的 `CCGUI_SPELLCAST_WINDOW_KEY` 仅 enabled 时读取，当前未配置或获取任何值；它不接受浏览器输入。OS-owner 项目 key、回发插件 host-link key 和 Agent token 不能替代。上游 headless server 有 `SPELLCAST_PROJECT_UI_KEY` 显式配置，但正在运行的桌面没有同一配置接口，不能据此要求用户换服务或盗取窗口 key。桌面写入仍欠上游安全的本机有限授权/凭据交接接口；本轮未改 Spellcast 源码。

固定 API、CAS、防重和明确缺口见 [spellcast-web-api.zh-CN.md](./spellcast-web-api.zh-CN.md)。

## 验证与后续

protected.29 最小 schema 修复：protected.28 实际公网只读验收在解除尺寸阻塞后仍失败，不能计为 Canvas 验收通过。本轮唯一一次本地 GET 使用 8 MiB 硬限及 5 秒网络超时，3,481,716 字节仅在内存检查；只输出结构字段/类型/数量与验证路径，未输出或保存整板正文/图片/messages/上下文/凭据。结构中 90 个对象的 50 个内容版本触发 ccgui 的统一正数断言，和上游 legacy node/reply 可从 0 开始的设计不符。此问题不涉及扩大项目授权或放宽 canonical 项目归属检查。

`tests/fixtures/spellcast/legacy-global-canvas.json` 全部为人为合成 ID、正文、坐标及引用，只保留零版本与全局无 project_id 的契约结构；没有真实内容入库。原生回归先证明旧代码返回 invalid_response（1 failed、退出 101），再验证精确的 legacy 0 兼容及不重编号/丢对象，同时保留错误 schema、重复身份、私有字段投影和现有写入保护。预算、关闭/撤销、compact receipt 与 unknown 不重发继续跑既有合成测试。修复后的真实公网/原生 UI 验收由独立安装后的现有入口完成，不以本轮 mock 或构建通过代替。

2026-10-06，用户批准本次有限合成验证在同一原生 PowerShell 后端使用 Full Access。以下四组均串行执行一次并跟到终态，退出码均为 0；没有安装依赖、修改 ACL/网络/凭据、启动真实 Spellcast 服务或调用模型。

| cwd | 实际命令 | 实际用例 |
| --- | --- | --- |
| `G:\VibeProj\spellcast` | `cargo test --offline --locked -p spellcast-bridge --lib canvas_receipt_tests -- --nocapture` | 7 passed，0 failed，0 ignored |
| `G:\VibeProj\spellcast` | `cargo test --offline --locked -p spellcast-bridge --lib canvas_cleanup_tests -- --nocapture` | 10 passed，0 failed，0 ignored |
| `G:\VibeProj\ccgui-custom\src-tauri` | `cargo test --offline --lib spellcast::workbench::` | 28 passed，0 failed，0 ignored |
| `G:\VibeProj\ccgui-custom` | `node node_modules/vitest/vitest.mjs run src/features/spellcast/use-workbench-mutation.test.tsx` | 7 passed，0 failed，0 ignored |

**共 52 项，仅为上述四组，不是全套验收。** receipt 测试的合成画板为 4,827,245 字节，裸回执为 290 字节，旧响应为 4,828,460 字节。覆盖旧响应与 organize 兼容、持久化和失败回滚、回执校验、超限/取消后的 pending，以及不确定结果不重发。结果不能替代精确提交的 `maint:check`、生产构建或真实已配对设备端到端验收；这些阶段必须分别记录证据。

此前受限权限下的启动拒绝属于历史执行环境证据，不再表述为当前测试仍无法运行。范围和原因边界见 [历史执行阻塞记录](./spellcast-execution-blocker.zh-CN.md)。标准 Vitest 入口现已成功，旧 in-process TypeScript 转译诊断脚本已在仓库外备份后移除；三个原始 Spellcast Vitest 测试文件均保留，没有删除测试或降低断言。

protected.27 本轮聚合回归：`cargo test --offline --lib spellcast` 退出 0，62 passed/0 failed/0 ignored；`corepack pnpm exec vitest run src/features/spellcast` 退出 0，4 文件/28 passed。覆盖旧工作台/紧凑回执、不重发与 CAS，并新增默认/持久化/旧关闭迁移/配置错误/服务离线与重连/匿名设备/撤销/关闭排队及在途返回/legacy 全项目范围。首次后端运行有一个新增 mock 协议格式错误（61 passed/1 failed），修正合成响应为实际数组协议后全通过，未放宽验收标准。此前 52 项中的上游两组未修改，本轮不重复运行，不能把历史数相加当本轮新结果。

标准 `maint:check` 含原生 Spellcast 阶段；检查记录与 `maint:build` 必须属于同一精确 clean HEAD，结果分别保存在 `artifacts/custom-verification.json`、`custom-check.log`、`custom-build.json` 和 `custom-build.log`。不执行旧临时启动/部署脚本，不自安装、重启或推送。标准安装由独立本地 Codex 执行；真实配对设备和新包原生窗口的端到端验收尚未在本轮执行，合成测试不能替代它们。
