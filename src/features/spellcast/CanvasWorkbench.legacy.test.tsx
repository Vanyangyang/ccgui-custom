import { act } from "react";
import { createRoot, type Root } from "react-dom/client";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import fixture from "../../../tests/fixtures/spellcast/legacy-global-canvas.json";
const reader = vi.hoisted(() => ({ data: null as unknown, error: "", loading: false, reload: vi.fn() }));
vi.mock("./WorkbenchSection", () => ({ useWorkbenchRead: () => reader, ReadFeedback: () => null, JsonEditor: () => null }));
vi.mock("@/components/base/select/select", () => ({ Select: () => null, SelectItem: () => null }));
vi.mock("@/components/base/input/textarea", () => ({ TextArea: ({ onChange }: { onChange: (value: string) => void }) => <button onClick={() => onChange("Synthetic annotation")}>synthetic annotation draft</button> }));
vi.mock("@xyflow/react", async () => {
  const { useState } = await import("react");
  type Node = { id: string; data: { label: string }; position: { x: number; y: number } };
  return {
    useNodesState: (initial: Node[]) => { const [nodes, setNodes] = useState(initial); return [nodes, setNodes, vi.fn()]; },
    ReactFlow: ({ nodes, onNodeClick, onNodeDragStop }: { nodes: Node[]; onNodeClick: (event: object, node: Node) => void; onNodeDragStop: (event: object, node: Node) => void }) => <>
      {nodes.map(node => <button key={node.id} onClick={() => onNodeClick({}, node)}>{node.data.label}</button>)}
      <button onClick={() => onNodeDragStop({}, { ...nodes[0], position: { x: 10, y: 20 } })}>synthetic drag</button>
    </>,
    Background: () => null,
  };
});
import i18n from "@/lib/i18n";
import CanvasWorkbench from "./CanvasWorkbench";
import type { MutationController } from "./WorkbenchSection";
globalThis.IS_REACT_ACT_ENVIRONMENT = true;
describe("legacy zero-revision Canvas UI", () => {
  let root: Root; let container: HTMLDivElement; const send = vi.fn();
  const button = (label: string) => Array.from(container.querySelectorAll("button")).find(node => node.textContent === label)!;
  beforeEach(async () => {
    await i18n.changeLanguage("en"); reader.data = structuredClone(fixture); send.mockReset(); send.mockResolvedValue(undefined);
    container = document.createElement("div"); document.body.appendChild(container); root = createRoot(container);
    const mutation: MutationController = { send, check: vi.fn(), busy: false, blocked: false, pending: null, error: null };
    await act(async () => root.render(<CanvasWorkbench mutation={mutation} />));
  });
  afterEach(async () => { await act(async () => root.unmount()); container.remove(); });
  it.each(["Synthetic legacy node", "Synthetic legacy reply"])("shows %s at its original revision but cannot submit a zero-version annotation", async title => {
    await act(async () => button(title).click());
    await act(async () => button("synthetic annotation draft").click());
    expect(container.textContent).toContain(i18n.t("spellcast.revision", { revision: 0 }));
    expect(container.textContent).toContain("content revision 0");
    if (title.endsWith("node")) expect(container.textContent).toContain("Synthetic node body");
    expect(button(i18n.t("spellcast.workbench.addAnnotation")).disabled).toBe(true);
    expect(send).not.toHaveBeenCalled();
    expect(container.querySelector("iframe, script")).toBeNull();
  });
  it("positive native content retains its annotation CAS", async () => {
    await act(async () => button("Synthetic text").click());
    await act(async () => button("synthetic annotation draft").click());
    const save = button(i18n.t("spellcast.workbench.addAnnotation")); expect(save.disabled).toBe(false);
    await act(async () => save.click());
    expect(send).toHaveBeenCalledOnce();
    expect(send.mock.calls[0][0].operations[0]).toMatchObject({ op: "annotate", expected_revision: 0, anchor: { object_id: "native-text-object", content_revision: 1 } });
  });
  it("legacy zero content retains independent positive placement CAS", async () => {
    await act(async () => button("synthetic drag").click());
    await act(async () => button(i18n.t("spellcast.workbench.saveLayout")).click());
    expect(send).toHaveBeenCalledExactlyOnceWith({ op: "canvas_batch", reads: [], operations: [{ op: "place", id: "legacy-node-object", expected_revision: 1, fields: { x: 10, y: 20 } }] });
  });
});
