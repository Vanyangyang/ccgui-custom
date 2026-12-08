# HTML 视图与方案工作台

2026-12-08 起，聊天内的结构化展示由 Intelligence UI 交互卡改为 HTML 视图，并升级为完整的 **HTML 方案工作台**：在保持零脚本、零外网强沙箱的前提下，结合出版级内置 Design System、三层阅读提示词宪法、对话流限高预览卡、右侧可调宽「方案」工作台、顶层 Portal 专注全屏、系统浏览器打开/导出，以及零 JS 宿主划词批注与声明式待决拍板回填草稿，满足用户边看方案边拍板回复的核心工作流。

## 提示词宪法与三层阅读结构

普通本地 Codex、Claude 与 AGY 对话（`PRESENTATION_ENGINES`）收到 `src/features/html-answer/capability-instructions.txt` 的能力说明：展示方案、提案、选项对比、分批或分阶段计划、带取舍的决策、架构或流程概览、评审汇总等需要用户查看或拍板的结构化结果时，输出一个 ```` ```ccgui-html ```` 围栏，同时用文字写出关键结论和待决事项；问候、简短事实、状态汇报和用户指定纯文字时不出视图。说明注入渠道保持不变：Codex 经线程开发者上下文，Claude 经 `--append-system-prompt-file`，AGY 经每次运行的临时宿主插件 `rules/AGENTS.md`；协作会话只保留 `Images`、`Task labels` 与 `Chat links` 三条公共约定。

提示词明确要求文档遵循**三层人类阅读结构**：

1. **3 秒扫读层**：顶部使用 `.cc-tldr` 给出 BLUF 一句话结论、推荐方案及编号待决项（`D1` / `D2`）。
2. **30 秒对比层**：使用 3–5 个决胜维度的对比表（`.cc-col-rec` 标推荐列、`.cc-row-diff` 标关键差异行）或带 `viewBox` 的清晰内联 SVG 架构/流程图。
3. **3 分钟按需展开层**：实施细节、长代码片段与边缘风险默认收进 `<details><summary>`，避免大段文字墙。

提示词同时约束单段不超过 5 行、数字等宽对齐、克制用色、兼容窄侧栏与全屏双宽幅、不编造指标；模型只需按声明式属性标注待决项（`data-decision` / `data-decision-title` 与 `data-option` / `data-option-label` / `data-recommended="true"`），无需 `<form>` 或脚本，宿主会自动将其增强为可点击勾选的拍板项。

## 出版级内置 Design System 与文档构建

`src/features/html-answer/document.ts` 负责围栏闭合判断、256 KiB 上限检查、主题读取、DOM 清洗与文档增强：

- **主题 Token 与派生色**：保留 12 个 `--ccgui-*` 核心变量（`--ccgui-fg`、`--ccgui-fg-muted`、`--ccgui-fg-subtle`、`--ccgui-surface`、`--ccgui-surface-alt`、`--ccgui-border`、`--ccgui-accent`、`--ccgui-positive`、`--ccgui-warning`、`--ccgui-danger`、`--ccgui-font`、`--ccgui-mono`），提升 `--ccgui-fg-subtle` 回退对比度至 WCAG AA，扩展中文清晰字体栈，并在 `:root` 通过 `color-mix(in srgb, ...)` 派生 `--ccgui-{accent,positive,warning,danger}-{soft,border}` 与 `--ccgui-radius`、`--ccgui-radius-sm`、`--ccgui-measure`。
- **中文出版级排版基线**：移除 `overflow-wrap: anywhere` 防止表格竖排断字，启用 `calc(15px * var(--ccgui-zoom, 1))` 字号与 `1.7` 行高，支持 `html[data-width="measure"|"full"]` 阅读宽/全幅切换、`#ccgui-doc-root` 容器查询、`:target` 高亮、`prefers-reduced-motion` 与 `@media print` 友善打印。
- **内置语义组件与原生元素美化**：提供 `.cc-tldr`、`.cc-kpi-row` / `.cc-kpi`、`.cc-grid` / `.cc-card`、`.cc-badge`（`-ok` / `-warn` / `-danger` / `-accent`）、`.cc-callout`（`-info` / `-ok` / `-warn` / `-danger`）、`.cc-diff-add` / `.cc-diff-del`、`.cc-timeline`、`.cc-decision` 与 `[data-decision] [data-option][data-cc-selected="true"]` 勾选态样式；原生 `table`（自动包裹 `.cc-table-wrap`、粘性表头、等宽数字）、`<details>` / `<summary>`、`<code>` / `<pre>` / `<kbd>`、`<blockquote>`、`<figure>`、`<mark>` 均具备明暗适配样式。
- **DOM 结构增强与导出构建**：
  - 将 `body` 节点统一包入 `<div id="ccgui-doc-root">`，使宿主可精准测量展开和收起后的真实高度（彻底解决高度只涨不缩）。
  - 为缺少 `id` 的 `h1`–`h3` 自动分配 `cc-sec-1`、`cc-sec-2`…，为未包裹的 `table` 自动套 `.cc-table-wrap`。
  - 重写本机绝对路径 `img[src]` 时保留 `data-cc-local-path` 原路径，并同步重写 SVG `image[href]` / `image[xlink:href]`。
  - 导出 `extractHtmlAnswerMeta` 提取标题、摘要、待决数与章节数；导出 `buildStandaloneHtmlExport` 生成独立可打开/可保存的静态 `.html` 文档。

## 四形态阅读工作台与宿主增强

`Markdown.tsx` 仅对三引擎 assistant 消息的完整 `ccgui-html` 围栏渲染 `HtmlAnswer`（透传 `workspacePath`）；生成中显示已接收大小，未闭合或超过 256 KiB 显示提示并保留源码入口，其余引擎与普通 `html` 围栏仍按代码块显示。旧消息里的 `ccgui-ui` 围栏按普通代码块显示，旧 `/ui` 附带说明仍由 `prompt.ts` 从历史中隐藏。

1. **对话流内限高预览卡（`HtmlAnswer.tsx`）**
   - 顶部展示文档标题、待拍板数与章节数徽章，主入口为「侧栏展开」（已在右侧栏激活时高亮「侧栏查看中」），次操作提供「流内完整展开 / 收起预览」、「全屏」、「浏览器打开」、「复制源码」、「查看源码」。
   - 默认内容区采用 `380px` 限高预览，超出高度时底部显示柔和渐隐遮罩与展开提示，避免长方案冲爆对话流；虚拟列表卸载或历史重载时按内容哈希复用测得高度，减少跳动。
2. **右侧 `ChatSidePanel`「方案」工作台（`HtmlAnswerSidePanel.tsx`）**
   - 在 `panel-tabs.tsx` 注册内置 `plan` 页签，在 `use-layout-panels.ts` 将右侧栏最大宽度放宽至 `960px`（受聊天列最小宽度保护），由 `ChatPage.tsx` 注册 `registerSidePanelOpener`，点「侧栏展开」自动打开右侧栏并切到「方案」页签，支持边看方案边在左侧输入回复。
   - 顶部双行工具栏支持同会话多方案切换（单会话保留最近 50 份）、可折叠目录大纲 TOC、一键展开/折叠全部 `<details>`、阅读宽/全幅宽切换、`A-` / `100%` / `A+` 字号缩放（`0.9` / `1` / `1.1` / `1.25`，与宽幅偏好持久化到 `localStorage`）。宽幅、字号与待决勾选态均直接同步到 iframe 文档属性，**不重建 iframe**，保留滚动位置与折叠状态。
3. **顶层 Portal 专注全屏**
   - 通过 `createPortal(..., document.body)` 挂载与侧栏一致的完整工作台，避免消息流虚拟列表卸载时销毁全屏视口；在 iframe 内外按 `Escape` 均可退出全屏。
4. **系统浏览器打开与独立 `.html` 导出（`export-html.ts`、`platform.ts`、`src-tauri/src/open_app.rs`）**
   - 桌面端经 Tauri 命令 `open_html_preview` 写入系统临时目录 `ccgui-html-preview/plan-<16hex>.html`（自动滚动清理超 24 份旧文件）并唤起系统默认浏览器；Web 端经 Blob URL 在新标签页打开；另支持一键导出下载 `.html` 文件。
5. **原生图片 / SVG 灯箱与代码块复制（`HtmlFrame.tsx`）**
   - 点击内嵌 `<img>`（非超链接内）或双击/点击较大 `<svg>`（序列化为 `data:image/svg+xml`）时，经宿主 `createPortal` 打开 CCGUI 原生 `ImageLightbox` 高清缩放查看；含 `data-cc-local-path` 的本地非 SVG 图片同步接入原生圈画批注。
   - 宿主在每个 `<pre>` 绑定纯宿主复制按钮，无需文档脚本即可一键复制代码。

## 零 JS 宿主批注与声明式拍板回填草稿

所有审阅与拍板状态由 `workbench-store.ts`（Zustand）管理，Markdown 格式化与草稿回填由 `review-feedback.ts` 完成：

- **声明式待决项勾选**：点击 `[data-decision] [data-option]` 时，宿主仅读取纯文本白名单属性（`data-decision`、`data-decision-title`、`data-option`、`data-option-label`）切换勾选态（重复点击同一选项可取消勾选），并由宿主同步 `data-cc-selected="true"`。
- **划词行内批注**：在侧栏或全屏模式选中 2–240 字文本时，宿主定位所属最近 `h1`–`h3` 章节并弹出轻量批注条，支持选择「批注 / 提问 / 需修改」类型，裁剪空白与超长文本后保存（单视图上限 100 条）。
- **结构化回填原会话草稿（绝不自动发送）**：底部审阅条支持「按推荐通过」、「附意见通过」、「退回修改」，将勾选结果与批注列表格式化为纯文本结构化 Markdown（清洗换行、防围栏注入），经 `insertSideAnswer` 追加到原会话输入框草稿，并给出「已填入输入框草稿（未自动发送）」提示，由用户复核后手动发送。

## 安全边界

- **严格零脚本沙箱**：视图放在 `srcdoc` iframe 中，`sandbox` 始终只有 `allow-same-origin`，禁止脚本、表单、弹窗与顶层跳转。同源仅用于宿主测量高度、接管链接/灯箱、同步阅读样式与读取白名单纯文本属性；文档自身无法执行任何脚本。
- **清洗与 CSP 纵深防御**：`document.ts` 先用无脚本 `DOMParser` 解析模型输出，删除 `script`、`iframe` / `frame`、`object` / `embed`、`base`、`link`、`meta[http-equiv]` 与全部 `on*` 属性，再在 `<head>` 最前面注入 UTF-8 声明、严格 CSP（`default-src 'none'`，仅放行内联样式、`data:` / `blob:` / 资产协议图片与 `data:` 字体）与主题基础样式。独立导出的静态 HTML 仍保持 `default-src 'none'` 零脚本零网络 CSP（仅 `img-src` 额外允许 `file:` 以显示本机图片）。
- **Rust 端浏览器打开二次校验**：`open_html_preview` 在写入临时文件前再次校验内容非空、总长不超过 `512 KiB`、必须包含 `Content-Security-Policy` 且不区分大小写不含 `<script`。
- **链接与本地资源隔离**：`http(s)` 链接由宿主拦截后交给系统浏览器打开；页内 `#锚点` 平滑滚动到对应标题；其它链接一律拦截。本地绝对路径 `img[src]` 与 SVG `<image>` 经 `fileUrl` 改写为资产协议或受限 `/file` 路由，与聊天内嵌图共享同一权限边界。
- **主题实时同步**：宿主 `MutationObserver` 同步观察根元素 `class`、`style`、`data-theme`、`data-theme-preset` 与 `data-accent`，切换明暗、预设主题或强调色时即时重建同步。

## 实现清单与验证

- `src/features/html-answer/document.ts`：出版级 Design System、DOM 清洗与结构增强、元数据提取与独立导出构建。
- `src/features/html-answer/capability-instructions.txt`：三层阅读与声明式待决项提示词宪法。
- `src/features/html-answer/workbench-store.ts`：多方案登记、阅读偏好、划词批注与待决项勾选状态管理。
- `src/features/html-answer/review-feedback.ts`：审阅意见结构化 Markdown 生成与草稿回填（不自动发送）。
- `src/features/html-answer/export-html.ts`、`src/lib/platform.ts`、`src-tauri/src/open_app.rs`：系统浏览器打开（含 Rust 纵深校验与临时目录清理）及独立 `.html` 导出。
- `src/features/html-answer/HtmlFrame.tsx`：统一零 JS 沙箱阅读内核（可缩回精准测高、主题监听、Esc 透传、平滑锚点、原生图片/SVG 灯箱、TOC 扫描、代码块复制、划词与待决项白名单交互）。
- `src/features/html-answer/HtmlAnswer.tsx`：对话流内限高预览卡与顶层 Portal 专注全屏。
- `src/features/html-answer/HtmlAnswerSidePanel.tsx`：右侧 `ChatSidePanel`「方案」工作台与复用审阅界面，接入 `panel-tabs.tsx`、`use-layout-panels.ts` 与 `ChatPage.tsx`。
- `src/features/html-answer/prompt.ts`：`supportsHtmlAnswer`（与后端 `PRESENTATION_ENGINES` 对齐）及旧 `/ui` 说明历史清理。

```powershell
corepack pnpm exec vitest run src/features/html-answer src/features/chat/components/MessageTimeline.test.tsx src/features/chat/components/Markdown.test.tsx src/features/onboarding src/i18n
corepack pnpm run test:contracts
corepack pnpm build
# src-tauri 下
cargo test --lib host_instructions
cargo test --lib open_app
cargo test --features test-harness --test send_path
```

浏览器验收页 `/tests/browser/html-answer.html`（`?theme=dark` 切深色、`&lang=en` 切英文）用生产 Markdown、`HtmlAnswer` 与工作台组件渲染合成方案，可核对流内限高预览与展开、侧栏方案工作台（TOC/折叠/宽幅/字号）、Portal 全屏与 Esc 退出、原生图片/SVG 灯箱、零 JS 划词批注与待决勾选回填草稿、主题变量、`<script>` 不执行、源码查看、未闭合回退及流式回放。

单元测试与浏览器验收页仅证明沙箱边界、样式构建与前端交互路径；模型实际何时、以何种信息质量输出三层 HTML 方案视图，仍需在真实会话中抽样核对。
