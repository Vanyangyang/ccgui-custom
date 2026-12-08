import { describe, expect, it } from "vitest";
import { buildHtmlAnswerDocument, HTML_ANSWER_LIMIT_BYTES, htmlAnswerBytes, isClosedHtmlFence, readHtmlAnswerTheme, type HtmlAnswerTheme } from "./document";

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

  it("falls back per token and follows dark mode", () => {
    const html = buildHtmlAnswerDocument("<p>x</p>", { dark: true, tokens: {} });
    const style = parse(html).head.querySelector("style")!.textContent!;
    expect(style).toContain("color-scheme:dark");
    expect(style).toContain("--ccgui-fg:#e6edf3");
    expect(style).toContain("--ccgui-danger:#f85149");
  });

  it("never lets a token value break out of the style rule", () => {
    const html = buildHtmlAnswerDocument("<p>x</p>", { dark: false, tokens: { accent: "red;}</style><script>x</script>" } });
    const doc = parse(html);
    expect(doc.querySelectorAll("script").length).toBe(0);
    expect(doc.head.querySelector("style")!.textContent).toContain("--ccgui-accent:red/stylescriptx/script");
  });

  it("rewrites local absolute image paths through the host file URL and leaves others alone", () => {
    const html = buildHtmlAnswerDocument(
      '<img src="C:/work/a.png"><img src="file:///D:/art/b%20c.png"><img src="/home/u/d.png"><img src="data:image/png;base64,AA"><img src="https://x/e.png">',
      light,
      path => `asset:${path}`,
    );
    expect(Array.from(parse(html).images, img => img.getAttribute("src"))).toEqual([
      "asset:C:/work/a.png", "asset:D:/art/b c.png", "asset:/home/u/d.png", "data:image/png;base64,AA", "https://x/e.png",
    ]);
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
