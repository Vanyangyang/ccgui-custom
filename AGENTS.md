# 项目开发与 Agent 协作约定

## 范围与工程边界

- 开始前先检查分支与工作区 `git diff`，区分已有改动与本次任务，保护用户未提交文件，不擅自覆盖、清理或回退。
- 在根因处修复问题，只扩展到与目标行为相关的调用链；引擎协议差异收在适配层，不在 UI 散布引擎特判。
- 修改 IPC、事件格式或插件契约时同步核查生产方、消费方、兼容行为与失败路径，不用空实现、吞异常或假成功掩盖缺口。
- 权限、插件隔离、进程生命周期、异步事件与数据迁移等高风险改动须加强边界与恢复验证；风险提高意味着更严谨的核查，不自动停工索要重复确认。
- 日志保留必要错误上下文，禁止输出凭据、完整用户对话或敏感信息，清理临时调试输出。

## 规范按需查阅与代码生成

- 跨组件视觉/交互基线见 `docs/ui-ux-spec.zh-CN.md`；业务域硬不变量见 `docs/specs/<domain>.md`（仅改对应模块时打开；新增/改变不变量只写这里，单条一行并注明守卫测试）。历史只留在 git：不在仓库内保留旧规范副本、已完成的计划、调研报告或一次性探针；需要追源用 `git log`/`git show`。
- 改动插件 SDK、扩展点或权限目录后，同提交运行 `pnpm plugin-skill:docs` 重新生成 `src-tauri/resources/skills/ccgui-plugin-creator/references/sdk-api.md`（由 `creator-skill-docs.test.ts` 门禁校验）。

## 对话完整性与性能

- 存储原文与展示动画分离：平滑输出不得丢字、重复、乱序、回退或改写原文；完成、中断、错误与恢复必须正确收敛，并核查中文/emoji 边界、Markdown/代码块/复制、历史加载与会话切换。
- 定时器、帧回调、订阅与子进程必须有清理路径（覆盖卸载、后台、取消与旧任务晚到）；未知用量、容量或终态如实呈现未知，不以 0 或猜测值冒充。
- 性能结论必须注明测量对象、层级与条件（区分上游到达间隔、IPC 等待、解析与渲染），不把局部基准/回放与真实原生应用表现混称；未测量不宣称提升。

## 按影响验证

- 纯文档/注释做内容与 `git diff --check` 即可；功能、Bug 与重构按受影响链路验证，不靠放宽断言或跳过测试变绿。如实报告通过、失败、跳过与未覆盖项，不把退出码为 0 或构建通过等同于用户问题已解决。
- 常用验证入口（Windows 下若裸 `pnpm` 不可用改用 `corepack pnpm`）：
  - `pnpm build`：主仓及 `packages/plugin-{sdk,ui}` 类型检查与前端构建。
  - `pnpm exec vitest run <相关测试路径>`：受影响 Vitest 测试（含 `literal-keys`、`ui-spec-contract`、`changelog`、`creator-skill-docs` 等门禁）。
  - `pnpm run test:contracts` / `pnpm run test:scripts`：`tests/*.test.ts` 契约回归与脚本单测。
  - `src-tauri` 下 `cargo test <过滤条件>`；发送与中断链路用 `cargo test --features test-harness --test send_path`。
  - 真实 React 提交与定时器交错验证见 `tests/browser/README.md`。

## 运行、发版与交付

- 生成版本记录 / release notes / changelog 时，**必须同步更新 `src/version/changelog.ts` 的 `CHANGELOG_DATA`**（双语条目、最新在前）；只产出外部 Markdown 文件不算完成。
- 启动或重启前核查本项目进程与开发端口，确保仅运行一份且不误杀其他项目；明确区分前端热更新、后端重编译与完整重启；未安装的可选引擎如实说明，不擅自安装或改写用户配置。
- 在具备 `ccgui` MCP 的会话中修改本项目源码并通过验证后，默认调用 `coordinate_self_update({ action: "ready", ... })` 登记就绪改动（`summary` 写清改动与验证范围）；**登记不等于请求构建或激活**，仅用户明确要求更新时才遵循 `ccgui-self-update` skill 执行。
- **用户已明确：提交代码后直接推送，无需再次确认**（仅提交本次相关文件，写清行为变化与验证结果；推送不等于合并 PR 或操作共享环境）。创建 PR 前核查已有 PR、目标分支与最终差异。
