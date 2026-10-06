# 历史执行环境记录：Windows 标准流启动拒绝

本记录限定于 2026-10-05 至 2026-10-06 早期的受限执行上下文，不代表后续 Full Access 验证仍被阻塞。

- 历史 Cargo 调用启动 rustc 时出现 `never executed`、Windows 错误 5；Vitest 加载配置时 esbuild 出现 `spawn EPERM`。这些调用未执行测试用例，不能作为代码回归失败或通过的证据。
- 同一受限环境中，临时命名管道创建成功，但重新打开写端返回错误 5；只读有效权限检查显示 Read 允许、Write/ReadWrite 拒绝。没有修改 ACL、令牌或网络设置。该现象与父子进程标准流启动失败相符，但未捕获原失败进程的完整调用栈，不能认定唯一责任模块或具体版本缺陷。
- [Windows 命名管道安全说明](https://learn.microsoft.com/en-us/windows/win32/ipc/named-pipe-security-and-access-rights)解释了默认权限；普通账户拥有文件执行权限不足以证明受限上下文可以重新打开管道。

2026-10-06，用户批准一次有限 Full Access 合成验证后，同一原生 PowerShell 后端的四组指定测试均退出 0：receipt 7 项、organize 兼容 10 项、CCGUI workbench 28 项、前端 mutation 7 项，共 52 项。没有以旧 exe 代替新源码，也没有修改安全/权限策略、安装依赖、调用模型或启动真实服务。精确命令及结果统一保存在 [接入说明的验证表](./spellcast-web-integration.zh-CN.md#验证与后续)，这里不重复测试矩阵。

这次成功仅覆盖上述四组，不等于全套维护检查、生产构建或真实设备端到端验收通过。原临时诊断脚本和完整历史文档已在仓库外作可恢复备份；有效回归测试和长期接口说明保留。环境变化是用户明确批准的执行模式选择，不能据此推定已实施某项 IPC/ACL 修复，也不构成未来自动改变权限的授权。
