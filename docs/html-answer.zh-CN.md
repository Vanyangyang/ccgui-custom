# HTML 视图

2026-12-08 起，聊天内的结构化展示由 Intelligence UI 交互卡改为 HTML 视图。交互卡的参数调整、参数存储和「使用这些参数继续讨论」在实际使用中没有带来价值，已整体移除；用户需要的是把方案、对比和分批计划以可排版的页面呈现出来。

## 行为

普通本地 Codex、Claude 与 AGY 对话（`PRESENTATION_ENGINES`）收到 `src/features/html-answer/capability-instructions.txt` 的能力说明：展示方案、提案、选项对比、分批或分阶段计划、带取舍的决策、架构或流程概览、评审汇总等需要用户查看或拍板的结构化结果时，输出一个 ```` ```ccgui-html ```` 围栏，同时用文字写出关键结论和待决事项；问候、简短事实、状态汇报和用户指定纯文字时不出视图。说明的注入方式与原先相同：Codex 经线程开发者上下文，Claude 经 `--append-system-prompt-file`，AGY 经每次运行的临时宿主插件 `rules/AGENTS.md`；协作会话只保留图片、任务标签与会话链接三条约定。

`Markdown.tsx` 只对上述三引擎的 assistant 消息把完整 `ccgui-html` 围栏交给 `HtmlAnswer`：生成中显示已接收大小，未闭合或超过 256 KiB 显示提示并保留源码入口，其余引擎与普通 `html` 围栏仍按代码块显示。视图支持全屏、复制源码和查看源码；虚拟列表卸载或历史重载时按内容哈希复用上次测得的高度，避免跳动。旧消息里的 `ccgui-ui` 围栏不再渲染为卡片，按普通代码块显示；旧 `/ui` 请求附带的说明仍按原样从历史中隐藏（`prompt.ts`）。

## 安全边界

- 视图放在 `srcdoc` iframe 中，`sandbox` 只有 `allow-same-origin`：不允许脚本、表单、弹窗或顶层跳转。同源只用于宿主测量高度和接管链接点击；视图自身不能执行任何代码，因此无法利用同源。
- `document.ts` 先用 `DOMParser`（不执行脚本）解析模型输出，删除 `script`、`iframe`/`frame`、`object`/`embed`、`base`、`link`、`meta[http-equiv]` 与全部 `on*` 属性，再在 `<head>` 最前面注入 UTF-8 声明、视图专用 CSP（`default-src 'none'`，仅放行内联样式、`data:`/`blob:`/资产协议图片和 `data:` 字体）与主题基础样式，并统一输出 doctype。
- `srcdoc` 文档同时继承应用 CSP（`frame-src 'none'` 不拦截 `srcdoc`，已用 Edge 无头模式按生产策略实测）。外部样式、字体、图片与网络请求都被拦截。
- `http(s)` 链接由宿主拦截后交给系统浏览器打开；页内 `#锚点` 照常滚动；其它链接一律不跳转。
- `<img>` 的本机绝对路径（`C:/…`、`/home/…`、`file:///…`）经 `fileUrl` 改写为资产协议或 Web 模式的受限 `/file` 路由，与聊天内嵌图片同一权限范围。

## 主题

宿主把当前主题的应用变量解析为具体值，注入为 `--ccgui-fg`、`--ccgui-fg-muted`、`--ccgui-fg-subtle`、`--ccgui-surface`、`--ccgui-surface-alt`、`--ccgui-border`、`--ccgui-accent`、`--ccgui-positive`、`--ccgui-warning`、`--ccgui-danger`、`--ccgui-font`、`--ccgui-mono`，缺失时按明暗模式回落到固定色。根元素 `class`/`style`/`data-theme` 变化时重建视图。正文背景透明，默认字色跟随主题；视图自身的样式写在注入样式之后，优先级更高。

## 实现与验证

- `src/features/html-answer/document.ts`：围栏闭合判断、大小上限、主题读取与文档构建。
- `src/features/html-answer/HtmlAnswer.tsx`：沙箱 iframe、高度测量与缓存、链接接管、全屏对话框和源码入口。
- `src/features/html-answer/prompt.ts`：`supportsHtmlAnswer`（与后端 `PRESENTATION_ENGINES` 对齐）及旧 `/ui` 说明的历史清理。
- 移除 `src-tauri/src/interactive_answer_state.rs` 及其原生/Web 命令，以及 `@openuidev/*` 与 `zod` 依赖。既有的参数库文件不会被删除或迁移，只是不再读写。

```powershell
corepack pnpm exec vitest run src/features/html-answer src/features/chat/components/MessageTimeline.test.tsx src/features/chat/components/Markdown.test.tsx src/features/onboarding src/i18n
corepack pnpm build
# src-tauri 下
cargo test --lib host_instructions
cargo test --features test-harness --test send_path
```

浏览器验收页 `/tests/browser/html-answer.html`（`?theme=dark` 切深色）用生产 Markdown 与 `HtmlAnswer` 渲染合成方案，可核对自适应高度、主题变量、示例中的 `<script>` 不执行、全屏、源码与未闭合回退。

单元测试只能证明沙箱属性、清理规则和渲染分支；模型实际何时、以何种质量输出 HTML 视图，需要在真实会话中抽样核对。
