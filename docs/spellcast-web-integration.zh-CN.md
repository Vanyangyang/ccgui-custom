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

2026-10-05，自动命名任务结束后由本会话串行统一检查。保留其所有变更；lib.rs/web dispatcher 的自动命名命令与 Spellcast 命令、GeneralSection 的 AutoTitleModelSettings 与工作区 Spellcast section、中英文和 UI 规范两项内容均核对存在。未安装依赖、换宿主、申请提权或修改安全设置。

| 实际命令 | 结果 |
| --- | --- |
| `node node_modules/typescript/bin/tsc --noEmit` | 合并工作区通过，退出0 |
| `node node_modules/vitest/vitest.mjs run src/features/spellcast/SpellcastSection.test.tsx src/features/spellcast/use-workbench-mutation.test.tsx src/features/spellcast/CanvasWorkbench.test.tsx src/features/settings/auto-title-settings.test.tsx` | 未运行用例。加载 vitest.config.ts 时 esbuild 的 ensureServiceIsRunning → ChildProcess.spawn 发生 `Error: spawn EPERM`（errno -4048）；退出1，0用例不是通过 |
| `pnpm build` | tsc 阶段通过；加载 vite.config.ts 时同一 esbuild spawn EPERM，Vite 构建未运行，退出1 |
| `cargo test --offline --lib spellcast`（src-tauri） | 编译器未执行、用例未运行，退出1；stable 工具链 rustc.exe `(never executed)`，`拒绝访问。 (os error 5)` |
| `cargo test --offline --lib auto_title`（src-tauri） | 同上，未运行用例 |
| `cargo test --offline --lib engine::side_call`（src-tauri） | 同上，未运行用例 |
| `node scripts/test-spellcast-in-process.mjs`（先前有界验证） | 在同一宿主、TypeScript JS转换和Vitest threads路径执行3个Spellcast测试文件，14/14通过；不是最终标准CLI/生产构建结果，不含自动命名用例。最后一次在用户要求遇拒绝不绕过之前完成，之后未重复此替代路径 |
| `pnpm plugin-skill:docs` | 已执行成功；未改变SDK/权限目录，生成物没有本次diff |

Rust 实际编译诊断 E0277/E0597 是代码问题：带 `State<'_>` 的两个 async 命令直接返回 ApiReply，不满足当前 Tauri 宏的 Result 要求。已核对宏源码并改为 `Result<ApiReply,String>`、显式使用 `state.inner()`；**最终通道仍拒绝启动 rustc，不能宣称这些编译错误已通过回归消除**。

已有回归代码：只读 Rust 16项、工作台 Rust 22项、Web设备鉴权1项，覆盖未启用/未连接/权限/错误/重定向/体积/ID归属/CAS/幂等/取消/回执故障与锁后撤销。这些 Rust 用例当前未执行。14条已执行前端用例覆盖读取失败与私有错误不展示、项目切换晚到隔离、重复请求、未知回执跨重载保留、查询存储故障不解除 pending、法阵保存不执行、布局只在显式保存时写入等。

真实已启用的原生设备 WS 与 Spellcast 端到端验收尚未执行。所有 fixture 都是合成数据/临时 loopback 和数据库，不访问私人项目数据或执行真实法阵。执行中 HTTP 不能靠撤销回滚；新访问范围与写凭据交接仍按上述方案等待确认。

后续宿主诊断已复现默认命名管道的读写访问拒绝（创建成功、重新打开错误5；有效权限Read允许/Write拒绝），未发现普通Cargo/esbuild配置覆盖。修复涉及同宿主IPC权限兼容性，仍未实施，最终构建/测试未恢复。完整证据及需确认范围见 [执行阻塞记录](./spellcast-execution-blocker.zh-CN.md)。
