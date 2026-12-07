# 自更新、代理与防火墙保护、单实例与任务后关机规格
> 覆盖范围：`src/features/{update,task-shutdown}/**`、`src/features/settings/{UpdateSection,LiveUpdateSection,ProxySection}.tsx`、`src-tauri/src/{live_update*,frontend_assets,launch_protection*,proxy,single_instance,windows_shortcuts,task_shutdown*}.rs`
> 总纲：[docs/ui-ux-spec.zh-CN.md](../ui-ux-spec.zh-CN.md)
> 冻结原文：[docs/archive/ui-ux-spec-2026-12/updates-and-lifecycle.md](../archive/ui-ux-spec-2026-12/updates-and-lifecycle.md)

## 更新说明页签、首启宣布与跨契约升级

- **更新说明页签与浮层**：新版本除 `UpdateToast` 须开尾单实例页签（弱于插件中心/工作台不抢视）；「稍后」留 `notesRelease`；正文先清单 `notes`，缺则仅回同版 `CHANGELOG_DATA`，均缺明示无说明，禁借邻版。守卫：`ReleaseNotesPane.test.tsx`、`update/store.test.ts`、`use-chat-tabs.test.tsx`
- **更新页头检查反馈**：页签与 `UpdateSection` 共文案，检查走 [总纲 §3.1](../ui-ux-spec.zh-CN.md#31-刷新--重新加载转圈--对号)；`error` 禁出对号且 `role="alert"` 同钮重试；检查/下载/安装期禁重入。守卫：`ReleaseNotesPane.test.tsx`、`UpdateSection.test.tsx`
- **升级首启自动宣布**：仅较 `lastSeenAppVersion` 前进且本地有同版条目时自动开页签挂双未读（页签点+胶囊），关即消；首装/同版/降级/非法/缺条目仅推基线；待更新不写未读；版本正文同源。守卫：`upgrade-announcement.test.ts`、`session-tab-strip.test.tsx`
- **跨数据契约升级**：跨代契约（审批 V2/V1）禁热更新，打包≠「已生效」，须停任务关闭装完整包；冷启检旧执行器或未完事务须报错退出（禁杀任务/开库），成功冷启保记录、备旧元数据并以新版为基线。守卫：`live_update.rs`、`activation.rs`

## 运行中自更新、安全切换与结果核对

- **定制入口与产物复用**：`LiveUpdateSection` 仅定制桌面可用，Web 禁用、缺命令不转官方 updater，SHA256 仅校完整性；外置前端仅载校验通过的本 profile 目录，缺损或契约不符拒启回退禁拼旧资源，桌面/覆盖层/Web 共快照。守卫：`live-update.test.ts`、`store.custom.test.ts`、`frontend_assets.rs`、`self-update-build.test.mjs`、`live-update-package.test.mjs`
- **常驻协调与聊天 MCP**：`main` 于 `finishRecovery` 后单实例持 3s 串行 watch（不归设置页），读错停切禁重提；`prepare_self_update` 暂存即返同哈希复用事务，非 worker 自持会话返 `activationWaitsForOrigin: true` 等任务终再切，接受≠成功。守卫：`live-update.test.ts`、`handoff.rs`、`host_chat/tests.rs`
- **插件关闭受阻重试**：保存失败/超时/独窗拒关保暂存原窗显原因；后台续读禁每 3s 强关，仅点「处理后重试切换」再试（无对号）；新事务不继暂停态，已准备仍受阻仅等消失。守卫：`live-update.test.ts`、`update-close.test.tsx`、`plugins/windows/transport.test.ts`
- **有序切换与失败恢复**：就绪后须串行「冻结→停 worker 事件记游标→UI 快照→激活」；提交前可串行取消弃晚答，提交后收起；失败必 abort、解锁并恢复事件，恢复失败显错停切留暂存。守卫：`live-update.test.ts`、`live-update-bootstrap.test.ts`、`activation.rs`
- **状态栏入口与阻塞脱敏**：`SelfUpdateStatusChip` 仅原生支持常驻，经 `live_update_request` 推唯一源码根（拒多根/空队、防重提），进行中直读 store 不增轮询；阻塞去重显运行/引擎/会话 ID，禁泄 PID/标题/工作区/对话/凭据，旧格式回退。守卫：`SelfUpdateStatusChip.test.tsx`、`app-status-bar.test.tsx`、`channel.rs`
- **结果核对与契约不匹配**：仅 `Committed`+事务批次匹配+活动 manifest 哈希等于候选标「已生效」，否则「结果待核实」；构建期禁归旧事务。`database schema hash mismatch` 遇 `Aborted` 显「更新失败」与双语完整包指引（不停任务/安装），取消标「已取消」，未知留原文。守卫：`SelfUpdateDetails.test.tsx`、`SelfUpdateStatusChip.test.tsx`、`channel.rs`

## 单实例与 Windows 快捷方式

- **Windows 单实例互斥**：同规范化数据目录仅一 GUI owner，建库前取哈希全局锁、建主窗后发激活标，重复等≤10s 恢复聚焦（owner 退出接替），跨会话禁双开；失败报错退出，拒前台闪任务栏≤3 次；退出/重启先撤标待退出释锁，「立即重启」防重入失败保设置；MCP 先分流，WebView/宠物不计。守卫：`single_instance.rs`、`general-restart.test.tsx`
- **固定入口快捷方式**：正式 GUI 启动后台将指向 `runtime-updates/releases/<hash>` 的桌面/开始菜单/任务栏已有链接修回固定入口与图标，保参数/描述/cwd；缺入口或开发 profile 跳过，单错不阻启动。守卫：`windows_shortcuts.rs`

## 隐私边界、代理与启动防火墙保护

- **页面与插件隐私**：禁远端统计脚本，CSP 阻远程图留本地/内嵌图，禁通配 HTTPS 图源，外链交系统浏览器；插件 HTTP 3xx 须原样返回，禁跨主机/端口转发请求体。守卫：`privacy-boundary.test.ts`、`plugin_caps.rs`
- **代理配置与继承**：仅「设置 → 网络代理」配置（常驻问 AI 提示），底栏禁地球图标或订阅；新配置默认开 `127.0.0.1:7897` 留显式项；仅新启 CLI/终端子进程继承（回环直连），已运行进程不变。守卫：`src-tauri/src/settings.rs`、`proxy.rs`
- **启动代理保护三态与门闩**：`launchProxyProtectionEnabled` 为 `None` 自探套件（已部署 `true`/新装 `false`），可于 `proxyLaunchProtection` 切；启用后固定与 release 路径建窗前锁 `127.0.0.1:7897`、收 `NO_PROXY` 并校 Claude/代理/防火墙/WebView2，失败退出不直连，运行期禁改代理不还 `NO_PROXY=*`。守卫：`launch_protection.rs`、`proxy.rs`、`builtin-search.test.tsx`
- **候选防火墙与监督超时**：各候选 EXE 须独立规则（固定不可代），仅管理员授权装、应用只检不提权，入事务与切换前各检，缺失报错保原宿主；脚本无控制台/关 stdin/排双输出，60s/120s/150s 超时由同权限监督清子进程；禁吞错，批次错压单行保释放。守卫：`firewall_install.rs`、`handoff.rs`、`channel.rs`

## 任务后关机（Windows 桌面端）

- **一次性计划与 60s 排空**：底栏「性能」左显式启一次性计划（不默认/不跨重启/关主窗撤/退出无 OS 定时）；全应用任务/队列/待审批/工作台/跨会话/续接/构建/已接受记忆全空闲须完整 60s 倒计时（未知不空闲/空闲终端不计；新任务/断联/睡眠重置），到期主窗复核暂封准入、提不强关请求，只报「关机请求已发送」，失败不重试。守卫：`task_shutdown.rs`、`task-shutdown/runtime.test.ts`、`TaskShutdownControl.test.tsx`
- **中断后 `unknown` 不阻塞**：执行态、原生所有权与历史结果分判；已终止无在途运行纵有 `unknown` 禁永久阻塞且留原文不改成功；在途/启退占位/停止中/待审批及后台子任务续跑仍阻塞。守卫：`shutdown_activity_tests.rs`、`task-shutdown/activity.test.ts`
- **活动判定与检查点分离**：空闲插件窗/未发 Git 草稿/已结通信（含 `unknown`/未读邮箱）/插件常驻服务不阻塞，禁复用更新阻塞；活跃发送/审批/原生任务/窗转/Git 仍阻塞，轮询与提交屏障同判；周期读不重倒计时，到期停新操作等排空（「等待后台操作收尾」可取消），禁跳过强杀。守卫：`task-shutdown/activity.test.ts`、`task-shutdown/runtime.test.ts`、`task_shutdown.rs`、`plugins/windows/transport.test.ts`
