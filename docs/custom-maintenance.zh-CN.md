# CC GUI 定制维护

维护目录：`G:/VibeProj/ccgui-custom`，分支：`custom/protected`。
`upstream` 指向官方 GitHub 仓库；`origin` 指向本机裸仓库
`G:/VibeProj/ccgui-custom-backup.git`。这是本地 Git 备份，尚未发布到个人 GitHub。
原始兼容性工作目录保留不动。

## 当前补丁

- 既有宿主/插件兼容修改保存为基线提交。
- 自动压缩窗口修改与显示同步单独提交，默认沿用用户的 750K。
- Claude 订阅额度采用 CLI 的登录、控制读取及正常请求中的窗口快照。
- 额度在输入框下方常驻小型状态入口，与 750K 上下文控件分开；正常对话更新自动通知界面，点击查看详情。
- 额度详情顶部显示 CLI 原生订阅账号的邮箱与计划名称，直接复用现有初始化回复；缺失字段显示「未提供」。
- 常驻额度百分比左侧显示重置时间：五小时显示本地时分（跨日带日期），七天带日期与时分，跨年带年份；悬停查看完整时间，窄状态栏换行。
- 官方安装器更新停用，避免覆盖定制代码；应用显示定制版本标识。
- 本机桌面 Claude 原聊天挂载内置 `ccgui` MCP：`list_chats` 查询已保存聊天，`send_message` 后台加载并投递到目标，`get_message_status` 查询发送方隔离的回执。空闲目标通过正常 resume 启动；忙碌、审批或残留进程期间排队。复用目标模型/effort/渠道与当前权限，不使用 Claude 原生 `SendMessage` 寻址 GUI 聊天。插件 agent、只读任务节点和 WSL 不挂载此入口；本机 relay 按进程轮次令牌鉴权，实际进程结束才撤销令牌。

## 上游升级

定制版的隐私边界必须随升级保留：应用不加载统计脚本或发送统计 beacon；页面脚本和图片只允许打包及本地来源；插件 HTTP 请求不自动跟随重定向。`maint:check` 包含页面策略与原生插件网络回归，防止合并上游时恢复这些入口。正常模型请求仍按 CLI 配置发送上下文；同窗口可执行插件不是安全沙箱，只启用经过核查的插件。

本机隐私清理另外在用户数据中禁用了 `auto-title`，并设置 `paused=true`、`config.enabled=false`。这不是安装包内的全局插件封禁；重新启用或重装该插件前，需要重新决定是否允许额外发送近期聊天给命名模型。本机 Spellcast 桥接只调用已授权的 loopback 服务，继续保留；远程 relay 当前关闭且未配置地址/密钥。

1. 在维护仓库提交并推送当前改动，执行 `pnpm maint:status`。
2. 执行 `pnpm maint:integrate vX.Y.Z`。工具会经本机代理拉取上游，
   核对固定官方 upstream 与本地备份 origin，在 `G:/VibeProj/ccgui-integrations/`
   创建唯一候选工作树和整合分支，不修改当前工作目录。只接受明确的安全 tag/commit；
   已记录或已包含于当前 HEAD 的提交返回 `already_integrated`，不创建候选、不增加修订号。
   成功合并后记录新基线和修订号，提交并推送到本地裸仓库备份。
3. 如果报告冲突，在报告目录逐项解决并提交、推送。不得用整文件覆盖代替
   核对上游功能。检查 `.custom/manifest.json` 中的上游基线与补丁修订号，
   更新 `src/version/changelog.ts` 的中英文记录。
4. 在候选目录运行 `pnpm install --frozen-lockfile`、`pnpm maint:check`。
   隐私边界、类型、完整 Vitest、原生额度、宿主聊天、插件网络与差异检查全部通过才会记录验证结果。
5. 运行 `pnpm maint:build`。它只接受已经提交且通过检查的同一版本，
   生成带 `+protected.N` 标识的 Windows 安装包；成功后写入
   `artifacts/custom-build.json`，记录源码 HEAD、版本、可执行文件绝对路径和 SHA256、
   安装包路径及构建时间。过期或失败产物不会生成新的构建记录。
6. 关闭所有客户端后运行 `pnpm maint:install`，通过「代理保护」入口启动，
   核验窗口设置、额度、失败反馈及原有常用功能后，才推广候选分支。

## 安装与恢复

`maint:install` 不接受自定义安装路径、可执行文件路径、网络或令牌参数。
它要求当前源码干净，检查记录和构建记录都属于同一 HEAD，且实际二进制 SHA256
与构建记录一致。固定安装位置为
`%USERPROFILE%/AppData/Local/Programs/CCGUI/ccgui-next.exe`。
通过 Windows 进程查询发现任何 `ccgui-next.exe` 时拒绝安装，不自动结束用户工作。

旧程序先保存到仓库 `artifacts/custom-install-<唯一编号>/`，复制后再次核验 SHA256；
复制失败或校验不一致时恢复备份。原有「CC GUI（代理保护）」快捷方式及保护脚本
保留，成功后只启动该快捷方式。普通 `Desktop/CC GUI.lnk` 如存在则在绝对路径与
目录边界检查后移入同一备份目录。脚本拒绝符号链接和 junction，不递归删除现有路径。
日志仅报告阶段和文件位置；检查、构建详情保存在 `artifacts/custom-check.log`、
`artifacts/custom-build.log`。安装恢复可使用输出中的 `backup` 文件。

## 额度与代理

现有 `~/.claude/statusline-command.sh` 读取官方 `rate_limits` 的百分比和
Unix 重置时间，样式与配置保留。GUI 沿用这些数据语义和 CLI 登录通道，
不自行保存账号令牌或直接实现 OAuth HTTP 客户端。

主动读取仅发送 CLI `initialize` / `get_usage` 控制消息，
`skip_behaviors:true`，没有模型提示。这个控制协议及 stream 的
`unifiedWindows` 目前属于实验/内部字段，已在 2.1.286 上核对；
CLI 升级后必须回归，字段缺失或格式变化显示不可用，不猜测为 0%。
主动请求复用 `agent-assets` 与 `claude-supervisor` 的代理/TLS/防火墙检查，
同时要求成功退出和 JSON `ready:true`。固定本机 `127.0.0.1:7897`，
清理通配 `NO_PROXY`；保护不成立时不启动读取。

CLI 2.1.286 的 `CLAUDE_CODE_DISABLE_NONESSENTIAL_TRAFFIC=1` 也会在 HTTP 前拒绝
`get_usage` 的端点，且把拒绝转换为 `success + rate_limits:null`。仅独立额度子进程
通过环境与额外 CLI settings 将该开关置空（`"0"` 仍被视为启用），同时显式关闭
遥测、错误上报、自动更新和 OpenTelemetry。使用 `--safe-mode` 停用自定义脚本/插件，
清空工具与 MCP；不读凭据内容、不改全局配置、不产生模型消息，保留 CLI 自身的原生登录。
额外 settings 不含认证或路由字段，仍执行前后身份/项目校验以及同一代理与防直连检查。

原生账号、本机与远程工作区、自定义 API 渠道、备用配置或令牌分开处理。
当前支持本机默认 Claude 登录；其他身份场景保持不可用，避免显示另一账号额度。
读取合并并发、限制频率；只展示未过期数据及更新时间。

挂载、获焦和每分钟检查使用 `claude_quota_read(cacheOnly:true)`，只校验身份和读取
缓存，不启动 CLI 或 API 请求。后台接收到正常对话的额度后发出
`claude-quota://changed` 通知，不包含额度值、账号标识或凭据；每个界面重新通过
当前渠道与项目的校验读取缓存。只有详情里的「更新信息」发起受保护的主动读取，
仍受 120 秒冷却约束。超过 120 秒的数据标为旧数据，达到 3600 秒或窗口重置后清空；
缺失窗口显示「—」，真实 0% 保留。手动查询期间收到的对话数据优先，旧结果或失败
不会覆盖它；查询结束再次校验项目认证，避免项目中途切换身份后返回旧账号数据。
时间文案为「最近收到额度」，表示最后有效快照，而非当前补查成功；一小时内的旧值
保留明确的旧数据提示，不因十分钟空闲而丢失。账号/渠道/项目变化仍立即隐藏原快照。

`initialize.account`（已在 CLI 2.1.287 核对）提供登录邮箱及订阅显示名称，
如 `Claude Team`，并不提供个人昵称；组织名不作为用户名称。仅向 IPC 复制
`email` 与 `subscriptionType`（输出为 `account.plan`），不传完整初始化数据、
组织标识或认证来源。要求 `apiProvider:firstParty`、无其他 token/API-key 来源、
有效订阅名称；`Claude API` 是未知/API 回退，不作为已确认订阅计划。
未能确认的身份不显示，身份缺失不影响独立可用的额度。

账号信息在首次「更新信息」后出现，不新增账号请求或后台网络轮询；正常对话的额度
事件不含账号字段，因此保留同一身份缓存中的邮箱与计划。被动额度不消耗主动请求
的冷却，手动查询之间仍至少相隔 120 秒。查询期间到达的新额度优先，初始化回复
只补入经过相同账号/项目校验的身份信息；切换账号、渠道或 IPC 校验失败会隐藏原信息。
账号字段是 CLI 缓存元数据（内部 profile 最长可复用 24 小时），不是在线实时身份认证；
仅修改个人资料或套餐后，显示更新仍取决于 CLI 自身的资料刷新。窗口重置和额度
过期只影响用量，经过本地身份校验的账号标签可继续显示。

常驻重置提示沿用同一快照的 `resetsAt`，不增加 CLI/API 请求。只有有效、未过期的
窗口才显示时间，缺失窗口不补默认日期。使用系统本地时区和当前界面语言；分钟级
标签不取代弹窗的完整日期、秒数和倒计时。正常对话、手动更新、到期计时器与身份
失效同时更新百分比和时间。布局回归见 `tests/browser/quota-status.html`，覆盖中英文
768/480/320 px 的真实状态栏组件，使用模拟数据而非原生应用或真实接口。

## 构建环境

Node.js、pnpm 11.19.0、Rust/MSVC、WebView2 及现有 Strawberry Perl。
脚本沿用本机已配置的 Perl 路径；迁移机器时更新该路径后再检查。
保留 `trustPolicy: no-downgrade` 和七天版本成熟期，只有 esbuild 的安装脚本
被允许。旧 lockfile 保存在忽略目录 `artifacts`；新锁文件随维护提交保存。
维护回归的 Vitest 最多使用两个并行 worker，减少多个工作树同时构建时的资源争用，
避免设置页延迟加载模块超过现有等待期限；测试集合、等待期限与断言保持一致。
生成的插件 SDK 参考固定以 LF 检出，与生成器的逐字节校验一致。
