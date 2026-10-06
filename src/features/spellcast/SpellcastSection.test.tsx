import { act, type ReactNode } from "react";
import { createRoot, type Root } from "react-dom/client";
import { beforeEach, afterEach, describe, expect, it, vi } from "vitest";
const invoke = vi.hoisted(() => vi.fn());
vi.mock("@/lib/transport", () => ({ invoke }));
vi.mock("@/components/base/select/select", () => ({
  Select: ({ children, selectedKey, onSelectionChange, ...props }: { children: ReactNode; selectedKey: string; onSelectionChange: (value: string) => void; "aria-label": string }) =>
    <select aria-label={props["aria-label"]} value={selectedKey} onChange={event => onSelectionChange(event.target.value)}>{children}</select>,
  SelectItem: ({ id, children }: { id: string; children: ReactNode }) => <option value={id}>{children}</option>,
}));
vi.mock("@/components/base/input/input", () => ({ Input: ({ label, value, onChange }: { label: string; value: string; onChange: (value: string) => void }) => <label>{label}<input value={value} onChange={event => onChange(event.target.value)} /></label> }));
vi.mock("@xyflow/react", () => ({ ReactFlow: () => <div />, Background: () => null, BackgroundVariant: { Dots: "dots" } }));
import i18n from "@/lib/i18n";
import { SpellcastSection } from "./SpellcastSection";
import { relationshipGraph } from "./RelationshipView";
import type { SpellcastRecord } from "./api";
globalThis.IS_REACT_ACT_ENVIRONMENT = true;
const A = "00000000-0000-4000-8000-000000000001";
const B = "00000000-0000-4000-8000-000000000002";
const record = (project = A, title = "中文🙂 原文"): SpellcastRecord => ({ id: "note-1", project_id: project, revision: 2, archived: false,
  title, goal: "目标", scope: "边界", status: "active", result: "<script>unsafe()</script>", boundaries: "待验证", next_step: "继续", object_id: "object-1", references: [{ label: "引用", uri: "file:///private/example", version: "v1" }], created_at_ms: 1, updated_at_ms: 2 });
describe("Spellcast project reads", () => {
  let container: HTMLDivElement; let root: Root;
  beforeEach(async () => {
    invoke.mockReset(); await i18n.changeLanguage("zh");
    container = document.createElement("div"); document.body.appendChild(container); root = createRoot(container);
  });
  afterEach(async () => { await act(async () => root.unmount()); container.remove(); });
  async function mount() { await act(async () => root.render(<SpellcastSection />)); }
  const queries = () => invoke.mock.calls.filter(([command]) => command === "spellcast_query");
  function defaults() {
    invoke.mockImplementation(async (command: string, args?: { request: { view: string; projectId: string } }) => {
      if (command === "spellcast_status") return { enabled: true, projects: [{ projectId: A, label: "项目 A" }, { projectId: B, label: "项目 B" }] };
      if (args?.request.view === "objects") return { view: "objects", objects: [] };
      return { view: "records", records: [record(args?.request.projectId)] };
    });
  }
  it("disabled does not query any project or fetch local URLs", async () => {
    invoke.mockResolvedValue({ enabled: false, projects: [] });
    const fetch = vi.spyOn(globalThis, "fetch");
    await mount(); expect(container.textContent).toContain("连接已关闭"); expect(queries()).toHaveLength(0); expect(fetch).not.toHaveBeenCalled(); fetch.mockRestore();
  });
  it("renders escaped original content and references without opening originals", async () => {
    defaults(); await mount();
    const button = [...container.querySelectorAll("button")].find(button => button.textContent?.includes("中文🙂"))!;
    await act(async () => button.click());
    expect(container.textContent).toContain("<script>unsafe()</script>"); expect(container.querySelector("script")).toBeNull();
    expect(container.textContent).toContain("file:///private/example"); expect(container.querySelector("a[href]" )).toBeNull();
  });
  it("an unavailable/forbidden response is visible and never exposes raw error text", async () => {
    defaults(); invoke.mockImplementation(async (command: string) => {
      if (command === "spellcast_status") return { enabled: true, projects: [{ projectId: A, label: "项目 A" }] };
      throw new Error("credential=synthetic-do-not-display");
    });
    await mount(); expect(container.querySelector('[role="alert"]')?.textContent).toContain("无法读取"); expect(container.textContent).not.toContain("synthetic-do-not-display");
  });
  it("repeated submit while reading sends only one pair of project GET commands", async () => {
    defaults(); await mount();
    let resolve: (value: unknown) => void = () => {};
    invoke.mockImplementation((_command: string, args: { request: { view: string } }) => args.request.view === "records" ? new Promise(value => { resolve = value; }) : Promise.resolve({ view: "objects", objects: [] }));
    const before = queries().length;
    await act(async () => { container.querySelector("form")!.dispatchEvent(new Event("submit", { bubbles: true, cancelable: true })); container.querySelector("form")!.dispatchEvent(new Event("submit", { bubbles: true, cancelable: true })); });
    expect(queries().length - before).toBe(2);
    await act(async () => resolve({ view: "records", records: [] }));
  });
  it("late project A response cannot appear after switching to project B", async () => {
    let resolveA: (value: unknown) => void = () => {};
    defaults(); invoke.mockImplementation((command: string, args?: { request: { view: string; projectId: string } }) => {
      if (command === "spellcast_status") return Promise.resolve({ enabled: true, projects: [{ projectId: A, label: "项目 A" }, { projectId: B, label: "项目 B" }] });
      if (args?.request.view === "objects") return Promise.resolve({ view: "objects", objects: [] });
      return args?.request.projectId === A ? new Promise(value => { resolveA = value; }) : Promise.resolve({ view: "records", records: [record(B, "仅 B")] });
    });
    await mount(); await act(async () => { const select = container.querySelector<HTMLSelectElement>('select[aria-label="已授权项目"]')!; select.value = B; select.dispatchEvent(new Event("change", { bubbles: true })); });
    await act(async () => resolveA({ view: "records", records: [record(A, "A 的迟到记录")] }));
    expect(container.textContent).toContain("仅 B"); expect(container.textContent).not.toContain("A 的迟到记录");
  });
  it("the graph never connects another project's objects with a matching local ID", () => {
    const graph = relationshipGraph([record(A), record(B, "秘密 B")], [{ id: "object-1", project_id: B, name: "对象 B", kind: "feature", revision: 1, archived: false }], A, "项目 A");
    expect(graph.nodes.map(node => node.data.label)).not.toContain("秘密 B"); expect(graph.nodes.map(node => node.data.label)).not.toContain("对象 B");
    expect(graph.edges[0].source).toBe("project");
  });
});
