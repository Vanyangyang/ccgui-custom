import { useCallback, useEffect, useRef, useState } from "react";
import { createRoot } from "react-dom/client";
import "../../src/index.css";
import { Button } from "../../src/components/base/buttons/button";
import Markdown from "../../src/features/chat/components/Markdown";
import { sessionKey, useChatStore } from "../../src/features/chat/store";
import { HtmlAnswerSidePanel } from "../../src/features/html-answer/HtmlAnswerSidePanel";
import {
  registerSidePanelOpener,
  useHtmlWorkbenchStore,
} from "../../src/features/html-answer/workbench-store";

const FIXTURE_SESSION = {
  engine: "claude" as const,
  sessionId: "html-workbench-fixture",
  workspacePath: "/html-answer-fixture",
};

const FIXTURE_SESSION_KEY = sessionKey(
  FIXTURE_SESSION.engine,
  FIXTURE_SESSION.sessionId,
  FIXTURE_SESSION.workspacePath,
);

// Initialize isolated chat store session synchronously before first render so
// HtmlAnswer and HtmlAnswerSidePanel bind to the exact same sessionKey.
useChatStore.setState({
  active: FIXTURE_SESSION,
  drafts: {},
});

// Self-contained SVG image data URL for native ImageLightbox verification.
// Uses high-contrast neutral card colors so it stays crisp in both light & dark themes.
const STORAGE_BREAKDOWN_IMG = `data:image/svg+xml;charset=utf-8,${encodeURIComponent(`<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 640 200" width="640" height="200">
  <rect width="640" height="200" rx="12" fill="#0f172a"/>
  <text x="24" y="34" fill="#f8fafc" font-family="system-ui, -apple-system, sans-serif" font-size="14" font-weight="600">仓库存储体积归属对比（单位：MB · 审阅总计 191.0 MB）</text>
  <text x="24" y="68" fill="#94a3b8" font-family="system-ui, sans-serif" font-size="12">全量直推（基线）</text>
  <rect x="160" y="54" width="382" height="20" rx="5" fill="#ef4444" opacity="0.88"/>
  <text x="552" y="69" fill="#fca5a5" font-family="ui-monospace, monospace" font-size="12" font-weight="600">191.0 MB</text>
  <text x="24" y="112" fill="#94a3b8" font-family="system-ui, sans-serif" font-size="12">推荐方案（LFS + 精简）</text>
  <rect x="160" y="98" width="219" height="20" rx="5" fill="#3b82f6"/>
  <rect x="383" y="98" width="128" height="20" rx="5" fill="#10b981"/>
  <rect x="515" y="98" width="35" height="20" rx="5" fill="#475569" stroke="#94a3b8" stroke-dasharray="3 2"/>
  <text x="168" y="112" fill="#ffffff" font-family="ui-monospace, monospace" font-size="11" font-weight="600">主库 109.5 MB</text>
  <text x="391" y="112" fill="#ffffff" font-family="ui-monospace, monospace" font-size="11" font-weight="600">LFS 64.0 MB</text>
  <text x="24" y="156" fill="#94a3b8" font-family="system-ui, sans-serif" font-size="12">另行清理未引用项</text>
  <rect x="160" y="142" width="128" height="20" rx="5" fill="#f59e0b" opacity="0.85"/>
  <text x="298" y="157" fill="#fcd34d" font-family="ui-monospace, monospace" font-size="12">64.2 MB（46.0 MB 旧图 + 18.2 MB 缓存）</text>
  <g font-family="system-ui, sans-serif" font-size="11" fill="#cbd5e1">
    <rect x="160" y="176" width="10" height="10" rx="2" fill="#3b82f6"/><text x="176" y="185">Git 对象库 109.5 MB</text>
    <rect x="310" y="176" width="10" height="10" rx="2" fill="#10b981"/><text x="326" y="185">Git LFS 托管 64.0 MB</text>
    <rect x="466" y="176" width="10" height="10" rx="2" fill="#475569"/><text x="482" y="185">裁剪旧基准 17.5 MB</text>
  </g>
</svg>`)}`;

// Publication-grade three-layer plan strictly following capability-instructions.txt:
// Layer 1 (3s BLUF): .cc-tldr + .cc-kpi-row with 100% self-consistent numbers
// Layer 2 (30s compare): 5-dimension comparison matrix + viewBox SVG flow + D1/D2 decision cards
// Layer 3 (3m details): collapsed <details> sections + code block + lightbox image + blocked <script>
const planV1 = `已完成 8 批待入库资产盘点与体积核算，完整可交互方案已生成如下（可在右侧方案工作台对照阅读、拍板或划词批注）：

\`\`\`ccgui-html
<article>
  <h1>资源库分批提交与体积治理方案</h1>

  <section class="cc-tldr">
    <div class="cc-tldr-label">结论先行 · BLUF</div>
    <p><strong>一句话结论：</strong>建议立即顺序推送<strong>第 1–6 批（101.0 MB）</strong>；对 <strong>D1（批 7 PoC 资产 64.0 MB）</strong>启用 Git LFS，对 <strong>D2（批 8 回归基线 26.0 MB）</strong>仅保留近 2 版压缩基线（8.5 MB），可将 Git 主对象库净增从 <strong>191.0 MB</strong> 压降至 <strong>109.5 MB（-42.7%）</strong>。</p>
    <p>待拍板项：<a href="#decision-d1">D1 · 批 7 资产托管方式</a> 与 <a href="#decision-d2">D2 · 批 8 基准包保留策略</a>（直接点击下方选项卡片即可记录选择并回填到草稿输入框）。</p>
  </section>

  <div class="cc-kpi-row">
    <div class="cc-kpi">
      <div class="cc-kpi-value">6 / 8 批</div>
      <div class="cc-kpi-label">可直接执行（101.0 MB）</div>
    </div>
    <div class="cc-kpi">
      <div class="cc-kpi-value">2 项</div>
      <div class="cc-kpi-label">待拍板（D1 64.0 + D2 26.0 MB）</div>
    </div>
    <div class="cc-kpi">
      <div class="cc-kpi-value">109.5 MB</div>
      <div class="cc-kpi-label">推荐方案主库净增（审阅总量 191.0 MB）</div>
    </div>
    <div class="cc-kpi">
      <div class="cc-kpi-value">-42.7%</div>
      <div class="cc-kpi-label">主库体积降幅（减少 81.5 MB）</div>
    </div>
  </div>

  <h2 id="sec-compare">核心方案对比矩阵</h2>
  <p>聚焦主库膨胀、干净检出可用性、CI 克隆耗时与回滚成本四个关键维度对比三条路径，推荐路径以高亮列标出。</p>
  <table>
    <thead>
      <tr>
        <th>评估维度</th>
        <th>方案 A · 全量直推（基线）</th>
        <th class="cc-col-rec">方案 B · LFS + 精简基线（推荐）</th>
        <th>方案 C · 最小入库（剥离 PoC）</th>
      </tr>
    </thead>
    <tbody>
      <tr class="cc-row-diff">
        <td><strong>Git 主对象库净增</strong></td>
        <td>191.0 MB（全部进入主库）</td>
        <td class="cc-col-rec"><strong>109.5 MB</strong>（-81.5 MB / -42.7%）</td>
        <td>101.0 MB（不含批 7/8）</td>
      </tr>
      <tr class="cc-row-diff">
        <td><strong>干净检出编译/测试</strong></td>
        <td><span class="cc-badge cc-badge-ok">100% 通过</span></td>
        <td class="cc-col-rec"><span class="cc-badge cc-badge-ok">100% 通过</span>（需 <code>git-lfs</code>）</td>
        <td><span class="cc-badge cc-badge-danger">阻断</span>（9 处 PoC 资产引用缺失）</td>
      </tr>
      <tr>
        <td><strong>CI 首次浅克隆耗时</strong></td>
        <td>约 48 s</td>
        <td class="cc-col-rec">约 24 s（按需拉取 LFS）</td>
        <td>约 22 s</td>
      </tr>
      <tr class="cc-row-diff">
        <td><strong>回归基线可用性</strong></td>
        <td>保留全部 5 个历史版本（26.0 MB）</td>
        <td class="cc-col-rec">保留近 2 版压缩基线（8.5 MB）</td>
        <td>无基线，需人工重建</td>
      </tr>
      <tr>
        <td><strong>实施与回滚成本</strong></td>
        <td><span class="cc-badge cc-badge-warn">中</span>（历史大对象难清洗）</td>
        <td class="cc-col-rec"><span class="cc-badge cc-badge-ok">低</span>（独立提交，单步 revert）</td>
        <td><span class="cc-badge cc-badge-warn">高</span>（需改写 9 处业务引用）</td>
      </tr>
    </tbody>
  </table>

  <h2 id="sec-flow">分批流向与体积归属架构</h2>
  <p>下图按 191.0 MB 待审总量精确守恒拆解（101.0 + 64.0 + 26.0 = 191.0 MB → 主库 109.5 + LFS 64.0 + 裁剪 17.5 MB），另单独清理 64.2 MB 未引用本地文件。点击下方架构图可在原生灯箱放大检视。</p>

  <figure class="cc-wide">
    <svg viewBox="0 0 720 232" width="100%" role="img" aria-label="8 批待审资产的分流与体积守恒流向图">
      <defs>
        <marker id="cc-arrow" viewBox="0 0 10 10" refX="8" refY="5" markerWidth="6" markerHeight="6" orient="auto-start-reverse">
          <path d="M 1 1.5 L 8.5 5 L 1 8.5 z" fill="var(--ccgui-fg-subtle)"/>
        </marker>
      </defs>

      <!-- Column Titles -->
      <text x="20" y="20" fill="var(--ccgui-fg-subtle)" font-size="11" font-weight="600">源批次盘点（待审 191.0 MB）</text>
      <text x="276" y="20" fill="var(--ccgui-fg-subtle)" font-size="11" font-weight="600">决策分流节点</text>
      <text x="500" y="20" fill="var(--ccgui-fg-subtle)" font-size="11" font-weight="600">目标归属（精确守恒）</text>

      <!-- Row 1: Batch 1-6 -->
      <rect x="20" y="34" width="206" height="40" rx="8" fill="var(--ccgui-surface-alt)" stroke="var(--ccgui-positive-border)"/>
      <text x="34" y="52" fill="var(--ccgui-fg)" font-size="12" font-weight="600">批 1–6 · 就绪代码与文档</text>
      <text x="34" y="66" fill="var(--ccgui-positive)" font-size="11">6 批合计 101.0 MB</text>

      <line x1="226" y1="54" x2="270" y2="54" stroke="var(--ccgui-fg-subtle)" stroke-width="1.5" marker-end="url(#cc-arrow)"/>
      <rect x="276" y="36" width="174" height="36" rx="8" fill="var(--ccgui-positive-soft)" stroke="var(--ccgui-positive-border)"/>
      <text x="290" y="58" fill="var(--ccgui-fg)" font-size="12" font-weight="600">顺序直推主分支</text>

      <line x1="450" y1="54" x2="494" y2="54" stroke="var(--ccgui-fg-subtle)" stroke-width="1.5" marker-end="url(#cc-arrow)"/>
      <rect x="500" y="34" width="200" height="58" rx="8" fill="var(--ccgui-accent-soft)" stroke="var(--ccgui-accent-border)"/>
      <text x="514" y="56" fill="var(--ccgui-fg)" font-size="12" font-weight="700">Git 主对象库净增</text>
      <text x="514" y="76" fill="var(--ccgui-accent)" font-size="12" font-weight="600">109.5 MB（101.0 + 8.5）</text>

      <!-- Row 2: Batch 7 (D1) -->
      <rect x="20" y="88" width="206" height="40" rx="8" fill="var(--ccgui-surface-alt)" stroke="var(--ccgui-warning-border)"/>
      <text x="34" y="106" fill="var(--ccgui-fg)" font-size="12" font-weight="600">批 7 · PoC 演示资产（D1）</text>
      <text x="34" y="120" fill="var(--ccgui-warning)" font-size="11">9 处代码引用 · 64.0 MB</text>

      <line x1="226" y1="108" x2="270" y2="108" stroke="var(--ccgui-fg-subtle)" stroke-width="1.5" marker-end="url(#cc-arrow)"/>
      <rect x="276" y="90" width="174" height="36" rx="8" fill="var(--ccgui-warning-soft)" stroke="var(--ccgui-warning-border)"/>
      <text x="290" y="112" fill="var(--ccgui-fg)" font-size="12" font-weight="600">D1 推荐：Git LFS 指针</text>

      <line x1="450" y1="112" x2="494" y2="124" stroke="var(--ccgui-fg-subtle)" stroke-width="1.5" marker-end="url(#cc-arrow)"/>
      <rect x="500" y="104" width="200" height="44" rx="8" fill="var(--ccgui-positive-soft)" stroke="var(--ccgui-positive-border)"/>
      <text x="514" y="123" fill="var(--ccgui-fg)" font-size="12" font-weight="700">Git LFS 对象存储</text>
      <text x="514" y="139" fill="var(--ccgui-positive)" font-size="11">64.0 MB（主库仅 +12 KB）</text>

      <!-- Row 3: Batch 8 (D2) -->
      <rect x="20" y="142" width="206" height="40" rx="8" fill="var(--ccgui-surface-alt)" stroke="var(--ccgui-warning-border)"/>
      <text x="34" y="160" fill="var(--ccgui-fg)" font-size="12" font-weight="600">批 8 · 回归基准包（D2）</text>
      <text x="34" y="174" fill="var(--ccgui-warning)" font-size="11">5 版历史快照 · 26.0 MB</text>

      <line x1="226" y1="162" x2="270" y2="162" stroke="var(--ccgui-fg-subtle)" stroke-width="1.5" marker-end="url(#cc-arrow)"/>
      <rect x="276" y="144" width="174" height="36" rx="8" fill="var(--ccgui-warning-soft)" stroke="var(--ccgui-warning-border)"/>
      <text x="290" y="166" fill="var(--ccgui-fg)" font-size="12" font-weight="600">D2 推荐：留 8.5 / 裁 17.5</text>

      <!-- Split arrow from D2 to Git main (8.5 MB) and Pruned (17.5 MB) -->
      <path d="M 450 156 C 474 156, 474 78, 494 78" fill="none" stroke="var(--ccgui-accent)" stroke-width="1.5" stroke-dasharray="4 3" marker-end="url(#cc-arrow)"/>
      <line x1="450" y1="170" x2="494" y2="178" stroke="var(--ccgui-fg-subtle)" stroke-width="1.5" marker-end="url(#cc-arrow)"/>

      <!-- Row 4: Excluded -->
      <rect x="20" y="192" width="206" height="32" rx="8" fill="var(--ccgui-surface-alt)" stroke="var(--ccgui-border)"/>
      <text x="34" y="212" fill="var(--ccgui-fg-muted)" font-size="11">不提交项 · 旧图与 _cache（64.2 MB）</text>
      <line x1="226" y1="208" x2="494" y2="202" stroke="var(--ccgui-border)" stroke-width="1.5" stroke-dasharray="4 3" marker-end="url(#cc-arrow)"/>

      <rect x="500" y="160" width="200" height="60" rx="8" fill="var(--ccgui-surface-alt)" stroke="var(--ccgui-border)"/>
      <text x="514" y="180" fill="var(--ccgui-fg)" font-size="12" font-weight="600">不进主库 · 释放 81.7 MB</text>
      <text x="514" y="196" fill="var(--ccgui-fg-muted)" font-size="11">裁剪过期基准 17.5 MB</text>
      <text x="514" y="211" fill="var(--ccgui-fg-muted)" font-size="11">排除旧图与缓存 64.2 MB</text>
    </svg>
    <figcaption>图 1：191.0 MB 待审批次精确分流（109.5 + 64.0 + 17.5 = 191.0 MB），另清理 64.2 MB 未引用项。</figcaption>
  </figure>

  <h2 id="sec-decisions">待拍板决策项（点击即选）</h2>
  <p>以下 2 项决策已绑定宿主零脚本拍板能力：点击任意选项卡片即可高亮勾选，并可配合划词批注一键写入左侧草稿框。</p>

  <section id="decision-d1" class="cc-decision" data-decision="D1" data-decision-title="批 7 PoC 资产托管方式">
    <h3>D1 · 批 7 PoC 演示资产（64.0 MB，被 9 处代码引用）如何入库？</h3>
    <div class="cc-grid">
      <div class="cc-card" data-option="lfs" data-option-label="启用 Git LFS 托管 64.0 MB 资产（推荐）" data-recommended="true">
        <p><strong>选项 A · Git LFS 托管</strong> <span class="cc-badge cc-badge-ok">推荐</span></p>
        <p>主库仅增加 12 KB 指针文件，干净检出配合 <code>git lfs pull</code> 100% 可编译运行，且 CI 可按需跳过大资产。</p>
      </div>
      <div class="cc-card" data-option="direct" data-option-label="直接普通 Git 提交（+64.0 MB）">
        <p><strong>选项 B · 普通 Git 直推</strong> <span class="cc-badge cc-badge-warn">体积 +64 MB</span></p>
        <p>零额外工具依赖，但会将 64.0 MB 二进制永久写入 Git 历史，所有成员克隆耗时显著增加。</p>
      </div>
      <div class="cc-card" data-option="strip" data-option-label="暂缓入库并重构移除 9 处引用">
        <p><strong>选项 C · 剥离 PoC 引用</strong> <span class="cc-badge cc-badge-danger">需改代码</span></p>
        <p>彻底不提交 PoC 资产，但需额外重构 9 处源码引用与回归测试，预计增加 0.5 天工期。</p>
      </div>
    </div>
  </section>

  <section id="decision-d2" class="cc-decision" data-decision="D2" data-decision-title="批 8 历史回归基准包保留策略">
    <h3>D2 · 批 8 回归基准包（26.0 MB，含 5 版历史快照）如何收敛？</h3>
    <div class="cc-grid">
      <div class="cc-card" data-option="prune" data-option-label="仅保留近 2 版压缩基线 8.5 MB（推荐）" data-recommended="true">
        <p><strong>选项 A · 精简至近 2 版基线（8.5 MB）</strong> <span class="cc-badge cc-badge-ok">推荐</span></p>
        <p>满足 CI 回归比对需求，直接裁剪 3 版过期快照节省 17.5 MB，主库最终净增稳定在 109.5 MB。</p>
      </div>
      <div class="cc-card" data-option="keep-all" data-option-label="保留全部 5 版快照（26.0 MB）">
        <p><strong>选项 B · 全量保留 26.0 MB</strong></p>
        <p>支持跨大版本离线溯源比对，但主库净增升至 127.0 MB。</p>
      </div>
    </div>
  </section>

  <h2 id="sec-details">实施明细与回滚预案（按需展开）</h2>

  <details>
    <summary>分批清单明细（第 1–8 批逐项体积核对，总计 191.0 MB）</summary>
    <table>
      <thead>
        <tr><th>批次</th><th>目录与内容说明</th><th>原始体积</th><th>推荐归属</th><th>状态</th></tr>
      </thead>
      <tbody>
        <tr><td>批 1</td><td>体检脚本与工具调用说明</td><td>0.4 MB</td><td>Git 主库</td><td><span class="cc-badge cc-badge-ok">就绪</span></td></tr>
        <tr><td>批 2</td><td>核心配置与 TypeScript 类型声明</td><td>0.8 MB</td><td>Git 主库</td><td><span class="cc-badge cc-badge-ok">就绪</span></td></tr>
        <tr><td>批 3</td><td>5 份验收回执与正文引用截图</td><td>36.8 MB</td><td>Git 主库</td><td><span class="cc-badge cc-badge-ok">就绪</span></td></tr>
        <tr><td>批 4</td><td>双语 i18n 词条与契约单测</td><td>1.2 MB</td><td>Git 主库</td><td><span class="cc-badge cc-badge-ok">就绪</span></td></tr>
        <tr><td>批 5</td><td>产品概念图资产目录</td><td>60.8 MB</td><td>Git 主库</td><td><span class="cc-badge cc-badge-ok">就绪</span></td></tr>
        <tr><td>批 6</td><td>架构规范文档与门禁脚本</td><td>1.0 MB</td><td>Git 主库</td><td><span class="cc-badge cc-badge-ok">就绪</span></td></tr>
        <tr class="cc-row-diff"><td>批 7</td><td>PoC 演示资产存档（9 处引用）</td><td>64.0 MB</td><td>Git LFS（D1）</td><td><span class="cc-badge cc-badge-warn">待决定</span></td></tr>
        <tr class="cc-row-diff"><td>批 8</td><td>历史回归基准包（保留 8.5 / 裁 17.5）</td><td>26.0 MB</td><td>精简入主库（D2）</td><td><span class="cc-badge cc-badge-warn">待决定</span></td></tr>
      </tbody>
    </table>
  </details>

  <details>
    <summary>分批执行命令与 CI 校验脚本（支持右上角一键复制）</summary>
    <pre><code># 1. 顺序提交第 1-6 批（101.0 MB）
git add docs/ scripts/ src/ && git commit -m "chore: land verified batches 1-6 (101.0 MB)"

# 2. 按 D1 推荐配置 Git LFS 托管批 7 PoC 资产（64.0 MB）
git lfs install --local
git lfs track "assets/poc/**"
git add .gitattributes assets/poc/ && git commit -m "chore(lfs): archive batch 7 PoC assets"

# 3. 按 D2 推荐保留近 2 版回归基线（8.5 MB）
node scripts/prune-regression-baselines.mjs --keep 2 --verify
git add tests/baselines/ && git commit -m "test: retain latest 2 regression baselines (8.5 MB)"</code></pre>
  </details>

  <details>
    <summary>回滚预案与明确不提交项（共清理 64.2 MB）</summary>
    <div class="cc-callout cc-callout-info">
      <p><strong>单步回滚：</strong>批 1–6、批 7（LFS）、批 8 拆分为 3 个独立提交，任意批次异常均可直接 <code>git revert &lt;sha&gt;</code> 回退而不影响已合并代码。</p>
    </div>
    <ul>
      <li><strong>15 张未被任何回执引用的旧截图</strong>（46.0 MB）— 保持在工作区外归档，不入 Git。</li>
      <li><strong>本地实验缓存目录 <code>_cache/</code></strong>（18.2 MB）— 已确认写入 <code>.gitignore</code>。</li>
    </ul>
    <p>相关规范参考：<a href="https://git-lfs.com/">Git LFS 官方说明</a>（点击将在系统浏览器打开）。</p>
  </details>

  <figure>
    <img src="${STORAGE_BREAKDOWN_IMG}" alt="仓库存储体积归属对比预览图" />
    <figcaption>图 2：静态数据对比图（点击图片验证 CCGUI 原生 ImageLightbox 缩放与关闭）。</figcaption>
  </figure>

  <script>document.body.innerHTML = "SCRIPT RAN"</script>
</article>
\`\`\`

如需直接按推荐方案推进，或在右侧对 D1/D2 调整选项与划词批注后回填到输入框，我收到后会按最终拍板顺序执行。`;

const planV2 = `已根据初步反馈补充一版精简修订草案（用于验证右侧工作台多方案 v1 / v2 切换器）：

\`\`\`ccgui-html
<article>
  <h1>分批提交修订版（v2 · 纯增量执行清单）</h1>
  <section class="cc-tldr">
    <p><strong>修订重点：</strong>将第 1–6 批拆成「代码优先（3.4 MB）」与「静态图包（97.6 MB）」两轮 PR，代码先行合入免受大文件评审阻塞。</p>
  </section>
  <div class="cc-kpi-row">
    <div class="cc-kpi"><div class="cc-kpi-value">3.4 MB</div><div class="cc-kpi-label">首轮纯代码 PR（批 1/2/4/6）</div></div>
    <div class="cc-kpi"><div class="cc-kpi-value">97.6 MB</div><div class="cc-kpi-label">次轮图包 PR（批 3/5）</div></div>
    <div class="cc-kpi"><div class="cc-kpi-value">101.0 MB</div><div class="cc-kpi-label">两轮合计（与 v1 严格一致）</div></div>
  </div>
  <h2>首轮与次轮拆分策略</h2>
  <p>先合入 3.4 MB 业务逻辑与门禁脚本，随后在独立 PR 补齐 97.6 MB 验收截图与概念图，Review 耗时可减少 60%。</p>
</article>
\`\`\``;

const brokenPlan = "前面的文字说明仍然完整保留，不会被未闭合 HTML 围栏吞掉。\n\n```ccgui-html\n<h1>未闭合的方案草稿</h1>\n<p>模型输出中断时应显示明确提示并保留查看源码入口";

function WorkbenchFixture() {
  const [scenario, setScenario] = useState<"plan" | "broken">("plan");
  const [replay, setReplay] = useState<string | null>(null);
  const [includeV2, setIncludeV2] = useState(false);
  const [dark, setDark] = useState(() => document.documentElement.classList.contains("dark"));
  const [sidePanelOpen, setSidePanelOpen] = useState(true);
  const [panelWidth, setPanelWidth] = useState(640);

  const replayTimerRef = useRef<number | null>(null);
  const autoOpenedRef = useRef(false);
  const draggingRef = useRef(false);

  const draft = useChatStore((s) => s.drafts[FIXTURE_SESSION_KEY] ?? "");
  const sessionIds = useHtmlWorkbenchStore((s) => s.sessionOrder[FIXTURE_SESSION_KEY]);
  const activeViewId = useHtmlWorkbenchStore((s) => s.activeViewId);

  // Connect HtmlAnswer "侧栏展开" button to this fixture's right-hand panel.
  useEffect(() => {
    useChatStore.setState({ active: FIXTURE_SESSION });
    return registerSidePanelOpener(() => setSidePanelOpen(true));
  }, []);

  // Auto-select the first registered plan into the side panel on initial load so
  // both columns are immediately active for side-by-side review & screenshots.
  useEffect(() => {
    if (autoOpenedRef.current) return;
    const firstId = sessionIds?.[0];
    if (firstId && !activeViewId) {
      autoOpenedRef.current = true;
      useHtmlWorkbenchStore.getState().selectView(firstId);
    }
  }, [sessionIds, activeViewId]);

  useEffect(
    () => () => {
      if (replayTimerRef.current !== null) window.clearInterval(replayTimerRef.current);
    },
    [],
  );

  const stopReplay = useCallback(() => {
    if (replayTimerRef.current !== null) {
      window.clearInterval(replayTimerRef.current);
      replayTimerRef.current = null;
    }
    setReplay(null);
  }, []);

  const startReplay = useCallback(() => {
    stopReplay();
    setScenario("plan");
    setReplay("");
    let offset = 0;
    replayTimerRef.current = window.setInterval(() => {
      offset += 180;
      if (offset >= planV1.length) {
        stopReplay();
      } else {
        setReplay(planV1.slice(0, offset));
      }
    }, 28);
  }, [stopReplay]);

  const toggleTheme = useCallback(() => {
    setDark((prev) => {
      const next = !prev;
      document.documentElement.classList.toggle("dark", next);
      return next;
    });
  }, []);

  const updateDraft = useCallback((nextText: string) => {
    useChatStore.setState((state) => ({
      drafts: { ...state.drafts, [FIXTURE_SESSION_KEY]: nextText },
    }));
  }, []);

  const handleDividerPointerDown = useCallback((event: React.PointerEvent<HTMLDivElement>) => {
    event.preventDefault();
    draggingRef.current = true;
    const startX = event.clientX;
    const startWidth = panelWidth;
    const onMove = (moveEvent: PointerEvent) => {
      if (!draggingRef.current) return;
      const delta = startX - moveEvent.clientX;
      const maxAllowed = Math.max(420, Math.min(880, window.innerWidth - 380));
      setPanelWidth(Math.max(380, Math.min(maxAllowed, startWidth + delta)));
    };
    const onUp = () => {
      draggingRef.current = false;
      window.removeEventListener("pointermove", onMove);
      window.removeEventListener("pointerup", onUp);
    };
    window.addEventListener("pointermove", onMove);
    window.addEventListener("pointerup", onUp);
  }, [panelWidth]);

  const source = replay ?? (scenario === "broken" ? brokenPlan : planV1);

  return (
    <div className="flex h-dvh flex-col overflow-hidden bg-background-primary-default text-text-primary">
      {/* Top Acceptance Control Bar */}
      <header className="flex shrink-0 flex-wrap items-center justify-between gap-3 border-b border-separator-border bg-background-secondary-default px-4 py-2">
        <div className="flex items-center gap-2.5">
          <span className="rounded-md border border-border-accent-default/40 bg-background-primary-default px-2 py-0.5 text-caption-2-semibold text-text-primary">
            CCGUI Workbench QA
          </span>
          <h1 className="m-0 text-body-2-semibold text-text-primary">
            HTML 方案工作台 · 双栏并排审阅验收页
          </h1>
        </div>

        <div className="flex flex-wrap items-center gap-1.5">
          <Button
            size="xs"
            variant={scenario === "plan" && replay === null ? "primary" : "secondary"}
            onClick={() => {
              stopReplay();
              setScenario("plan");
            }}
          >
            完整方案
          </Button>
          <Button
            size="xs"
            variant={scenario === "broken" && replay === null ? "primary" : "secondary"}
            onClick={() => {
              stopReplay();
              setScenario("broken");
            }}
          >
            未闭合回退
          </Button>
          <Button
            size="xs"
            variant={replay !== null ? "primary" : "secondary"}
            onClick={startReplay}
            disabled={replay !== null}
          >
            流式回放
          </Button>
          <Button
            size="xs"
            variant={includeV2 ? "primary" : "secondary"}
            onClick={() => setIncludeV2((v) => !v)}
          >
            {includeV2 ? "隐藏 v2 修订" : "追加 v2 修订"}
          </Button>
          <Button
            size="xs"
            variant="secondary"
            onClick={() => setSidePanelOpen((v) => !v)}
          >
            {sidePanelOpen ? "收起右侧工作台" : "展开右侧工作台"}
          </Button>
          <Button size="xs" variant="secondary" onClick={toggleTheme}>
            {dark ? "切浅色主题" : "切深色主题"}
          </Button>
        </div>
      </header>

      {/* Dual-Column Workspace: Left Chat Stream + Draft Composer | Right Resizable Workbench */}
      <main className="flex min-h-0 flex-1 overflow-hidden">
        {/* Left Column: Conversation Timeline + Bound Draft Composer */}
        <section
          aria-label="左侧对话流与草稿输入框"
          className="flex min-h-0 min-w-[360px] flex-1 flex-col bg-background-primary-default"
        >
          <div className="min-h-0 flex-1 overflow-y-auto px-5 py-4">
            <div className="mx-auto max-w-[740px] space-y-4">
              {/* Synthetic User Message */}
              <div className="flex justify-end">
                <div className="max-w-[85%] rounded-2xl border border-border-component-detail-container bg-background-secondary-default px-4 py-2.5 text-body-2-regular text-text-primary shadow-xs">
                  请盘点当前 8 批待入库资产与 PoC 文件，给出可执行、数据严格自洽的分批提交与体积治理方案，并标出需要我拍板的决策项。
                </div>
              </div>

              {/* Assistant Turn with HtmlAnswer Card */}
              <div className="min-w-0">
                <div className="mb-1.5 flex items-center gap-2 text-caption-1-medium text-text-tertiary">
                  <span className="inline-block size-2 rounded-full bg-emerald-500" aria-hidden />
                  <span>Assistant · 方案卡片（点击「侧栏展开」同步至右侧）</span>
                </div>
                <Markdown
                  text={source}
                  workspacePath={FIXTURE_SESSION.workspacePath}
                  streaming={replay !== null}
                  htmlViews
                />
              </div>

              {/* Optional Second Turn to Exercise Multi-Plan Switcher (v1/v2) */}
              {includeV2 && scenario === "plan" && replay === null && (
                <div className="min-w-0 border-t border-separator-border pt-4">
                  <div className="mb-1.5 flex items-center gap-2 text-caption-1-medium text-text-tertiary">
                    <span className="inline-block size-2 rounded-full bg-sky-500" aria-hidden />
                    <span>Assistant · v2 修订方案</span>
                  </div>
                  <Markdown
                    text={planV2}
                    workspacePath={FIXTURE_SESSION.workspacePath}
                    streaming={false}
                    htmlViews
                  />
                </div>
              )}
            </div>
          </div>

          {/* Bottom Mock Composer Draft Area bound to useChatStore.drafts[sessionKey] */}
          <div className="shrink-0 border-t border-separator-border bg-background-secondary-default/80 px-5 py-3">
            <div className="mx-auto max-w-[740px]">
              <div className="mb-1.5 flex flex-wrap items-center justify-between gap-2">
                <div className="flex items-center gap-2">
                  <label
                    htmlFor="fixture-draft-input"
                    className="text-caption-1-semibold text-text-primary"
                  >
                    模拟输入框草稿
                  </label>
                  <span className="rounded-full border border-separator-border bg-background-primary-default px-2 py-0.5 text-caption-2-regular text-text-tertiary">
                    已绑定 useChatStore.drafts · 仅回填绝不自动发送
                  </span>
                </div>
                <div className="flex items-center gap-2">
                  <span
                    data-testid="draft-length"
                    className="text-caption-2-regular tabular-nums text-text-tertiary"
                  >
                    {draft.length} 字
                  </span>
                  {draft.length > 0 && (
                    <Button size="xs" variant="secondary" onClick={() => updateDraft("")}>
                      清空草稿
                    </Button>
                  )}
                </div>
              </div>
              <textarea
                id="fixture-draft-input"
                rows={4}
                value={draft}
                onChange={(e) => updateDraft(e.target.value)}
                placeholder="在右侧工作台勾选 D1/D2 待决项或划词添加行内批注，点击底部「按推荐通过 / 带意见填入输入框」即可在此实时查看结构化 Markdown 草稿……"
                className="block w-full resize-none rounded-xl border border-border-component-detail-container bg-background-primary-default px-3 py-2 font-mono text-caption-1-regular text-text-primary placeholder:font-sans placeholder:text-text-tertiary focus:outline-none focus:ring-1 focus:ring-border-accent-default"
              />
            </div>
          </div>
        </section>

        {/* Resizable Split Handle & Right-hand HtmlAnswerSidePanel */}
        {sidePanelOpen && (
          <>
            <div
              role="separator"
              aria-orientation="vertical"
              aria-label="调整右侧方案工作台宽度"
              onPointerDown={handleDividerPointerDown}
              className="w-1.5 shrink-0 cursor-col-resize bg-separator-border/60 transition-colors hover:bg-border-accent-default/70"
            />
            <aside
              aria-label="右侧方案工作台"
              style={{ width: panelWidth }}
              className="flex min-h-0 shrink-0 flex-col bg-background-primary-default"
            >
              <HtmlAnswerSidePanel />
            </aside>
          </>
        )}
      </main>
    </div>
  );
}

createRoot(document.getElementById("fixture")!).render(<WorkbenchFixture />);
