import { describe, expect, it } from "vitest";
import {
  buildHtmlAnswerDocument,
  buildStandaloneHtmlExport,
  extractHtmlAnswerMeta,
  HTML_ANSWER_LIMIT_BYTES,
  htmlAnswerBytes,
  isClosedHtmlFence,
  readHtmlAnswerTheme,
  type HtmlAnswerTheme,
} from "./document";

const light: HtmlAnswerTheme = { dark: false, tokens: { fg: "rgb(1, 2, 3)" } };
const parse = (html: string) => new DOMParser().parseFromString(html, "text/html");

describe("isClosedHtmlFence", () => {
  it("requires an opening ccgui-html fence and a matching closing fence", () => {
    expect(isClosedHtmlFence("```ccgui-html\n<p>x</p>\n```")).toBe(true);
    expect(isClosedHtmlFence("~~~~ccgui-html\r\n<p>x</p>\r\n~~~~")).toBe(true);
    expect(isClosedHtmlFence("```ccgui-html\n<p>x</p>")).toBe(false);
    expect(isClosedHtmlFence("````ccgui-html\n<p>x</p>\n```")).toBe(false);
    expect(isClosedHtmlFence("```html\n<p>x</p>\n```")).toBe(false);
    expect(isClosedHtmlFence("```ccgui-html")).toBe(false);
  });
});

describe("buildHtmlAnswerDocument", () => {
  it("strips active and fetching elements and inline handlers", () => {
    const html = buildHtmlAnswerDocument(
      '<script>alert(1)</script><iframe src="https://x"></iframe><object data="x"></object><embed src="x">'
      + '<link rel="stylesheet" href="https://cdn/x.css"><link rel="dns-prefetch" href="//evil"><base href="https://evil/">'
      + '<meta http-equiv="refresh" content="0;url=https://evil"><p onclick="x()" onmouseover="y()">keep</p>',
      light,
    );
    const doc = parse(html);
    expect(doc.querySelectorAll("script, iframe, object, embed, link, base").length).toBe(0);
    expect(doc.querySelector('meta[http-equiv="refresh"]')).toBeNull();
    expect(doc.querySelector("p")?.textContent).toBe("keep");
    expect(doc.querySelector("p")?.getAttributeNames()).toEqual([]);
  });

  it("emits a standards-mode document with charset, CSP and theme first so view styles still win", () => {
    const html = buildHtmlAnswerDocument("<!DOCTYPE html><html><head><style>body{color:red}</style></head><body><h1>t</h1></body></html>", light);
    expect(html.startsWith("<!doctype html><html>")).toBe(true);
    const head = parse(html).head.children;
    expect(head[0].getAttribute("charset")).toBe("utf-8");
    expect(head[1].getAttribute("http-equiv")).toBe("Content-Security-Policy");
    expect(head[1].getAttribute("content")).toContain("default-src 'none'");
    expect(head[1].getAttribute("content")).not.toContain("script-src");
    expect(head[2].textContent).toContain("--ccgui-fg:rgb(1, 2, 3)");
    expect(head[2].textContent).toContain("color-scheme:light");
    expect(head[3].textContent).toBe("body{color:red}");
  });

  it("falls back per token with WCAG AA subtle colors, CJK fonts, derived color-mix tokens and dark mode", () => {
    const lightStyle = parse(buildHtmlAnswerDocument("<p>x</p>", { dark: false, tokens: {} })).head.querySelector("style")!.textContent!;
    expect(lightStyle).toContain("color-scheme:light");
    expect(lightStyle).toContain("--ccgui-fg-subtle:#656d76");
    expect(lightStyle).toContain("'PingFang SC'");
    expect(lightStyle).toContain("'Noto Sans CJK SC'");
    expect(lightStyle).toContain("'Microsoft YaHei UI'");
    expect(lightStyle).toContain("--ccgui-accent-soft:color-mix(in srgb,var(--ccgui-accent) 12%,transparent)");
    expect(lightStyle).toContain("--ccgui-danger-border:color-mix(in srgb,var(--ccgui-danger) 32%,transparent)");
    expect(lightStyle).toContain("--ccgui-radius:10px");
    expect(lightStyle).toContain("--ccgui-radius-sm:6px");
    expect(lightStyle).toContain("--ccgui-measure:42em");

    const darkStyle = parse(buildHtmlAnswerDocument("<p>x</p>", { dark: true, tokens: {} })).head.querySelector("style")!.textContent!;
    expect(darkStyle).toContain("color-scheme:dark");
    expect(darkStyle).toContain("--ccgui-fg:#e6edf3");
    expect(darkStyle).toContain("--ccgui-fg-subtle:#8b949e");
    expect(darkStyle).toContain("--ccgui-danger:#f85149");
  });

  it("never lets a token value break out of the style rule", () => {
    const html = buildHtmlAnswerDocument("<p>x</p>", { dark: false, tokens: { accent: "red;}</style><script>x</script>" } });
    const doc = parse(html);
    expect(doc.querySelectorAll("script").length).toBe(0);
    expect(doc.head.querySelector("style")!.textContent).toContain("--ccgui-accent:red/stylescriptx/script");
  });

  it("wraps body content in #ccgui-doc-root and uses break-word typography without overflow-wrap:anywhere", () => {
    const html = buildHtmlAnswerDocument("<h1>标题</h1><p>段落</p>", light);
    const doc = parse(html);
    const root = doc.body.querySelector("#ccgui-doc-root");
    expect(root).not.toBeNull();
    expect(doc.body.children.length).toBe(1);
    expect(doc.body.firstElementChild).toBe(root);
    expect(root?.querySelector("h1")?.textContent).toBe("标题");
    expect(root?.querySelector("p")?.textContent).toBe("段落");

    const style = doc.head.querySelector("style")!.textContent!;
    expect(style).not.toMatch(/overflow-wrap\s*:\s*anywhere/i);
    expect(style).toContain("overflow-wrap:break-word");
    expect(style).toContain("container-type:inline-size");
    expect(style).toContain("minmax(min(100%,124px),1fr)");
    expect(style).toContain("minmax(min(100%,120px),1fr)");
    expect(style).toContain("@container (max-width:503px){.cc-kpi-row{grid-template-columns:repeat(auto-fit,minmax(min(100%,164px),1fr))}}");
    expect(style).toContain('html[data-width="measure"]');
    expect(style).toContain('html[data-width="full"]');
    expect(style).toContain('[data-cc-selected="true"]');
    expect(style).toContain("@media (prefers-reduced-motion:reduce)");
    expect(style).toContain("@media print");

    // Does not double-wrap when already rooted in #ccgui-doc-root.
    const alreadyRooted = parse(buildHtmlAnswerDocument('<div id="ccgui-doc-root"><p>once</p></div>', light));
    expect(alreadyRooted.querySelectorAll("#ccgui-doc-root").length).toBe(1);
  });

  it("rewrites local absolute image paths through the host file URL, saves data-cc-local-path, and leaves others alone", () => {
    const html = buildHtmlAnswerDocument(
      '<img src="C:/work/a.png"><img src="file:///D:/art/b%20c.png"><img src="/home/u/d.png"><img src="data:image/png;base64,AA"><img src="https://x/e.png">',
      light,
      path => `asset:${path}`,
    );
    const images = Array.from(parse(html).images);
    expect(images.map(img => img.getAttribute("src"))).toEqual([
      "asset:C:/work/a.png", "asset:D:/art/b c.png", "asset:/home/u/d.png", "data:image/png;base64,AA", "https://x/e.png",
    ]);
    expect(images.map(img => img.getAttribute("data-cc-local-path"))).toEqual([
      "C:/work/a.png", "D:/art/b c.png", "/home/u/d.png", null, null,
    ]);
  });

  it("rewrites SVG image href and xlink:href local paths and preserves data-cc-local-path", () => {
    const html = buildHtmlAnswerDocument(
      '<svg viewBox="0 0 200 100">'
      + '<image href="C:/work/flow.png" width="50" height="50" />'
      + '<image xlink:href="file:///D:/art/snap%201.png" width="50" height="50" />'
      + '<image href="/home/u/chart.svg" width="50" height="50" />'
      + '<image href="data:image/png;base64,AA" width="10" height="10" />'
      + '<image href="https://x/remote.png" width="10" height="10" />'
      + "</svg>",
      light,
      path => `asset:${path}`,
    );
    const svgImages = Array.from(parse(html).querySelectorAll("svg image"));
    expect(svgImages.length).toBe(5);
    expect(svgImages[0].getAttribute("href")).toBe("asset:C:/work/flow.png");
    expect(svgImages[0].getAttribute("data-cc-local-path")).toBe("C:/work/flow.png");
    expect(svgImages[1].getAttribute("xlink:href")).toBe("asset:D:/art/snap 1.png");
    expect(svgImages[1].getAttribute("data-cc-local-path")).toBe("D:/art/snap 1.png");
    expect(svgImages[2].getAttribute("href")).toBe("asset:/home/u/chart.svg");
    expect(svgImages[2].getAttribute("data-cc-local-path")).toBe("/home/u/chart.svg");
    expect(svgImages[3].getAttribute("href")).toBe("data:image/png;base64,AA");
    expect(svgImages[3].getAttribute("data-cc-local-path")).toBeNull();
    expect(svgImages[4].getAttribute("href")).toBe("https://x/remote.png");
    expect(svgImages[4].getAttribute("data-cc-local-path")).toBeNull();
  });

  it("assigns cc-sec-* IDs to h1-h3 without IDs while avoiding collisions", () => {
    const html = buildHtmlAnswerDocument(
      '<div id="cc-sec-1">anchor</div>'
      + "<h1>概览</h1>"
      + '<h2 id="custom-id">自定义</h2>'
      + '<h2 id="cc-sec-3">占用</h2>'
      + "<h3>细节 A</h3>"
      + "<h3>细节 B</h3>"
      + "<h4>四级不编号</h4>",
      light,
    );
    const doc = parse(html);
    expect(doc.querySelector("h1")?.getAttribute("id")).toBe("cc-sec-2");
    const h2s = doc.querySelectorAll("h2");
    expect(h2s[0].getAttribute("id")).toBe("custom-id");
    expect(h2s[1].getAttribute("id")).toBe("cc-sec-3");
    const h3s = doc.querySelectorAll("h3");
    expect(h3s[0].getAttribute("id")).toBe("cc-sec-4");
    expect(h3s[1].getAttribute("id")).toBe("cc-sec-5");
    expect(doc.querySelector("h4")?.getAttribute("id")).toBeNull();
  });

  it("wraps bare tables in .cc-table-wrap without double-wrapping wrapped or nested tables", () => {
    const html = buildHtmlAnswerDocument(
      "<table><tr><td>bare</td></tr></table>"
      + '<div class="cc-table-wrap"><table><tr><td>already</td></tr></table></div>'
      + "<table><tr><td>outer<table><tr><td>inner</td></tr></table></td></tr></table>",
      light,
    );
    const doc = parse(html);
    const wraps = doc.querySelectorAll(".cc-table-wrap");
    expect(wraps.length).toBe(3);
    expect(wraps[0].querySelector("table")?.textContent).toContain("bare");
    expect(wraps[1].querySelector("table")?.textContent).toContain("already");
    expect(wraps[1].parentElement?.classList.contains("cc-table-wrap")).toBe(false);
    expect(wraps[2].querySelectorAll(".cc-table-wrap").length).toBe(0);
    expect(wraps[2].querySelectorAll("table").length).toBe(2);
  });
});

describe("extractHtmlAnswerMeta", () => {
  it("extracts title, TL;DR summary, decision count and heading count", () => {
    const meta = extractHtmlAnswerMeta(`
      <style>.secret { content: "ignore me"; }</style>
      <h1>API 迁移方案</h1>
      <section class="cc-tldr">
        <div class="cc-tldr-label">3 秒结论</div>
        <p><strong>推荐方案 B</strong>：零停机切换，需确认 D1 和 D2。</p>
      </section>
      <h2>对比</h2>
      <h3>细节</h3>
      <section data-decision="D1"><div data-option="a">A</div></section>
      <section data-decision="D2"><div data-option="x">X</div></section>
      <section data-decision="D1"><div data-option="a">duplicate id</div></section>
      <h4>不计入 TOC</h4>
    `);
    expect(meta).toEqual({
      title: "API 迁移方案",
      summary: "推荐方案 B：零停机切换，需确认 D1 和 D2。",
      decisionCount: 2,
      headingCount: 3,
    });
  });

  it("falls back cleanly across heading/title/paragraph sources and ignores scripts", () => {
    const fromTitle = extractHtmlAnswerMeta(
      "<!doctype html><html><head><title>架构评审报告</title><style>body{color:red}</style></head>"
      + "<body><script>evil()</script><details><p>细节内段落</p></details><p>顶层摘要段落</p></body></html>",
    );
    expect(fromTitle).toEqual({
      title: "架构评审报告",
      summary: "顶层摘要段落",
      decisionCount: 0,
      headingCount: 0,
    });

    const fromH2 = extractHtmlAnswerMeta('<h2>批次计划</h2><div class="cc-tldr">纯文本摘要内容</div>');
    expect(fromH2).toEqual({
      title: "批次计划",
      summary: "纯文本摘要内容",
      decisionCount: 0,
      headingCount: 1,
    });

    expect(extractHtmlAnswerMeta("")).toEqual({
      title: "",
      summary: "",
      decisionCount: 0,
      headingCount: 0,
    });
  });
});

describe("buildStandaloneHtmlExport", () => {
  it("emits a safe zero-script standalone document with measure width, solid surface and file: image support", () => {
    const html = buildStandaloneHtmlExport(
      '<script>alert(1)</script><h1 onclick="bad()">发布计划</h1>'
      + '<img src="C:/work/my shot.png">'
      + '<svg viewBox="0 0 10 10"><image href="/home/u/a b.png" /></svg>',
      { dark: true, tokens: {} },
      "自定义导出标题",
    );
    const doc = parse(html);
    expect(doc.documentElement.getAttribute("data-width")).toBe("measure");
    expect(doc.head.querySelector("title")?.textContent).toBe("自定义导出标题");
    expect(doc.querySelectorAll("script").length).toBe(0);
    expect(doc.querySelector("h1")?.getAttribute("onclick")).toBeNull();

    const csp = doc.head.querySelector('meta[http-equiv="Content-Security-Policy"]')?.getAttribute("content") ?? "";
    expect(csp).toContain("default-src 'none'");
    expect(csp).not.toContain("script-src");
    expect(csp).toContain("img-src");
    expect(csp).toContain("file:");

    const style = doc.head.querySelector("style")!.textContent!;
    expect(style).toContain("background:var(--ccgui-surface)");
    expect(style).not.toMatch(/overflow-wrap\s*:\s*anywhere/i);

    const img = doc.querySelector("img")!;
    expect(img.getAttribute("src")).toBe("file:///C:/work/my%20shot.png");
    expect(img.getAttribute("data-cc-local-path")).toBe("C:/work/my shot.png");

    const svgImage = doc.querySelector("svg image")!;
    expect(svgImage.getAttribute("href")).toBe("file:///home/u/a%20b.png");
    expect(svgImage.getAttribute("data-cc-local-path")).toBe("/home/u/a b.png");
  });

  it("derives the document title from the source when no explicit title is supplied", () => {
    const doc = parse(buildStandaloneHtmlExport("<h1>自动标题</h1><p>内容</p>", light));
    expect(doc.head.querySelector("title")?.textContent).toBe("自动标题");
  });
});

describe("theme and size helpers", () => {
  it("reads resolved app tokens from the root element", () => {
    const root = document.createElement("div");
    root.style.setProperty("--color-text-primary", "rgb(9, 9, 9)");
    root.classList.add("dark");
    document.body.append(root);
    const theme = readHtmlAnswerTheme(root);
    root.remove();
    expect(theme.dark).toBe(true);
    expect(theme.tokens.fg).toBe("rgb(9, 9, 9)");
  });

  it("measures UTF-8 bytes for the size limit", () => {
    expect(htmlAnswerBytes("中文")).toBe(6);
    expect(HTML_ANSWER_LIMIT_BYTES).toBe(256 * 1024);
  });
});
