import { useState } from "react";
import { createRoot } from "react-dom/client";
import "../../src/index.css";
import Markdown from "../../src/features/chat/components/Markdown";
import { Button } from "../../src/components/base/buttons/button";

// Synthetic plan in the shape the capability instructions ask for: summary in
// text, the reviewable structure in one ccgui-html view. No model call.
const plan = `分批提交方案如下，第 8 批需要你决定。

\`\`\`ccgui-html
<style>
  .lead{display:flex;gap:12px;flex-wrap:wrap;margin:0 0 14px}
  .stat{flex:1 1 140px;padding:10px 12px;border:1px solid var(--ccgui-border);border-radius:10px;background:var(--ccgui-surface-alt)}
  .stat b{display:block;font-size:20px}
  .stat span{color:var(--ccgui-fg-muted);font-size:12px}
  .badge{display:inline-block;padding:1px 8px;border-radius:999px;font-size:12px;border:1px solid currentColor}
  .ok{color:var(--ccgui-positive)} .ask{color:var(--ccgui-warning)} .no{color:var(--ccgui-danger)}
  .callout{border-left:3px solid var(--ccgui-warning);padding:8px 12px;background:var(--ccgui-surface-alt);border-radius:6px}
</style>
<h2>分批提交方案</h2>
<div class="lead">
  <div class="stat"><b>7</b><span>可直接执行的批次</span></div>
  <div class="stat"><b>1</b><span>待你决定</span></div>
  <div class="stat"><b>约 135 MB</b><span>本次入库体积</span></div>
</div>
<table>
  <tr><th>批</th><th>内容</th><th>体积</th><th>状态</th></tr>
  <tr><td>1</td><td>体检与调用说明</td><td>很小</td><td><span class="badge ok">就绪</span></td></tr>
  <tr><td>3</td><td>5 棒回执与引用截图</td><td>约 37 MB</td><td><span class="badge ok">就绪</span></td></tr>
  <tr><td>5</td><td>概念图目录</td><td>约 61 MB</td><td><span class="badge ok">就绪</span></td></tr>
  <tr><td>8</td><td>PoC 资产存档</td><td>约 93 MB</td><td><span class="badge ask">待决定</span></td></tr>
</table>
<svg viewBox="0 0 320 90" width="320" role="img" aria-label="各批体积">
  <g fill="var(--ccgui-accent)"><rect x="0" y="6" width="80" height="14"/><rect x="0" y="28" width="132" height="14"/><rect x="0" y="50" width="200" height="14" fill="var(--ccgui-warning)"/></g>
  <g fill="var(--ccgui-fg-muted)" font-size="11"><text x="86" y="17">批 3 · 37 MB</text><text x="138" y="39">批 5 · 61 MB</text><text x="206" y="61">批 8 · 93 MB</text></g>
</svg>
<p class="callout">第 8 批：代码引用了 9 处未入库资产，干净检出无法运行。建议存档提交。</p>
<details><summary>不提交的内容</summary><ul><li>15 张未被回执引用的历史截图（约 46 MB）</li><li>实验缓存目录 <code>_cache/</code></li></ul></details>
<p><a href="https://example.com/">外部链接在系统浏览器打开</a></p>
<script>document.body.innerHTML = "SCRIPT RAN"</script>
\`\`\`

关键结论：1–7 批可以直接执行；第 8 批等你决定。`;

const broken = "文字说明仍然保留。\n\n```ccgui-html\n<h2>没有闭合的视图";

function Fixture() {
  const [scenario, setScenario] = useState<"plan" | "broken">("plan");
  const [replay, setReplay] = useState<string | null>(null);
  const [dark, setDark] = useState(() => document.documentElement.classList.contains("dark"));
  const source = replay ?? (scenario === "broken" ? broken : plan);
  const stream = () => {
    setScenario("plan"); setReplay(""); let offset = 0;
    const timer = setInterval(() => {
      offset += 120;
      if (offset >= plan.length) { clearInterval(timer); setReplay(null); }
      else setReplay(plan.slice(0, offset));
    }, 30);
  };
  return <main className="min-h-dvh bg-background-primary-default px-3 py-6 text-text-primary">
    <div className="mx-auto max-w-[760px]">
      <header className="mb-4 flex flex-wrap gap-2">
        <Button size="small" variant="secondary" onClick={() => { setScenario("plan"); setReplay(null); }}>方案示例</Button>
        <Button size="small" variant="secondary" onClick={() => { setScenario("broken"); setReplay(null); }}>未闭合回退</Button>
        <Button size="small" variant="secondary" onClick={stream} disabled={replay !== null}>回放生成过程</Button>
        <Button size="small" variant="secondary" onClick={() => { document.documentElement.classList.toggle("dark", !dark); setDark(!dark); }}>{dark ? "浅色" : "深色"}</Button>
      </header>
      <Markdown text={source} workspacePath="/html-answer-fixture" streaming={replay !== null} htmlViews />
    </div>
  </main>;
}
createRoot(document.getElementById("fixture")!).render(<Fixture />);
