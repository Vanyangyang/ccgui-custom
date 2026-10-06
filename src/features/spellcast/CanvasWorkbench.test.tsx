import { act } from "react";
import { createRoot, type Root } from "react-dom/client";
import { beforeEach, afterEach, describe, expect, it, vi } from "vitest";
const read = vi.hoisted(() => ({ data: {
  canvas: { revision: 5, objects: [{ id: "card-1", content_revision: 4, content: { type: "text", title: "合成卡片", text: "保留原文" } }],
    items: [{ item_id: "card-1", revision: 7, x: 10, y: 20, z: 0, width: 220, height: 120, appearance: "card", removed: false }], compositions: [], annotations: [] }, nodes: [], replies: [],
}, error: "", loading: false, reload: vi.fn() }));
vi.mock("./WorkbenchSection", () => ({ useWorkbenchRead: () => read, ReadFeedback: () => null, JsonEditor: () => <div /> }));
vi.mock("@/components/base/select/select", () => ({ Select: () => null, SelectItem: () => null }));
vi.mock("@xyflow/react", async () => {
  const { useState } = await import("react");
  return {
    useNodesState: (initial: unknown[]) => { const [nodes, setNodes] = useState(initial); return [nodes, setNodes, vi.fn()]; },
    ReactFlow: ({ onNodeDragStop, nodesDraggable }: { onNodeDragStop: (event: object, node: { id: string; position: { x: number; y: number } }) => void; nodesDraggable: boolean }) =>
      <button disabled={!nodesDraggable} onClick={() => onNodeDragStop({}, { id: "card-1", position: { x: 30, y: 50 } })}>synthetic drag</button>,
    Background: () => null,
  };
});
import i18n from "@/lib/i18n";
import CanvasWorkbench from "./CanvasWorkbench";
import type { MutationController } from "./WorkbenchSection";
globalThis.IS_REACT_ACT_ENVIRONMENT = true;
describe("Canvas layout draft", () => {
  let root: Root; let container: HTMLDivElement; const send = vi.fn();
  const controller = (blocked = false): MutationController => ({ send, check: vi.fn(), busy: blocked, blocked, pending: null, error: null });
  beforeEach(async () => { send.mockReset(); send.mockResolvedValue(undefined); await i18n.changeLanguage("zh"); container = document.createElement("div"); document.body.appendChild(container); root = createRoot(container); });
  afterEach(async () => { await act(async () => root.unmount()); container.remove(); });
  it("dragging does not write until explicit save, which carries the presentation revision", async () => {
    await act(async () => root.render(<CanvasWorkbench mutation={controller()} />));
    const button = (text: string) => [...container.querySelectorAll("button")].find(button => button.textContent === text)!;
    expect(send).not.toHaveBeenCalled(); await act(async () => button("synthetic drag").click()); expect(send).not.toHaveBeenCalled();
    await act(async () => button("保存布局").click());
    expect(send).toHaveBeenCalledOnce(); expect(send.mock.calls[0][0]).toEqual({ op: "canvas_batch", reads: [], operations: [{ op: "place", id: "card-1", expected_revision: 7, fields: { x: 30, y: 50 } }] });
  });
  it("an uncertain pending write disables both dragging and layout save", async () => {
    await act(async () => root.render(<CanvasWorkbench mutation={controller(true)} />));
    expect([...container.querySelectorAll("button")].filter(button => ["synthetic drag", "保存布局"].includes(button.textContent ?? "")).every(button => button.disabled)).toBe(true);
    expect(send).not.toHaveBeenCalled();
  });
});
