import { useEffect, useMemo, useState } from "react";
import { useTranslation } from "react-i18next";
import { ReactFlow, Background, useNodesState, type Node } from "@xyflow/react";
import "@xyflow/react/dist/style.css";
import { Button } from "@/components/base/buttons/button";
import { Input } from "@/components/base/input/input";
import { TextArea } from "@/components/base/input/textarea";
import { Select, SelectItem } from "@/components/base/select/select";
import { JsonEditor, ReadFeedback, useWorkbenchRead, type MutationController } from "./WorkbenchSection";
import type { CanvasContent, CanvasOperation, CanvasSnapshot } from "./workbench-api";

function contentLabel(content: CanvasContent, snapshot: CanvasSnapshot): string {
  if ("title" in content) return content.title;
  if (content.type === "work_record") return `${content.project_id} / ${content.record_id}`;
  if (content.type === "sigil") return content.sigil_id;
  if (content.type === "node") return snapshot.nodes.find(node => node.id === content.id)?.title ?? content.id;
  if (content.type === "reply") return snapshot.replies.find(reply => reply.id === content.id)?.title ?? content.id;
  return content.type;
}

export default function CanvasWorkbench({ mutation }: { mutation: MutationController }) {
  const { t } = useTranslation();
  const read = useWorkbenchRead<CanvasSnapshot>({ op: "canvas" });
  const [nodes, setNodes, onNodesChange] = useNodesState<Node>([]);
  const [moves, setMoves] = useState<Record<string, { x: number; y: number }>>({});
  const [selected, setSelected] = useState("");
  const [members, setMembers] = useState<string[]>([]);
  const [title, setTitle] = useState("");
  const [text, setText] = useState("");
  const [annotation, setAnnotation] = useState("");
  useEffect(() => {
    if (!read.data) return;
    const snapshot = read.data;
    const visible = snapshot.canvas.items.filter(item => !item.removed);
    setNodes(visible.flatMap(item => {
      const object = snapshot.canvas.objects.find(object => object.id === item.item_id);
      return object ? [{ id: object.id, position: { x: item.x, y: item.y }, data: { label: contentLabel(object.content, snapshot) },
        style: { width: Math.min(Math.max(item.width, 120), 600), background: "var(--color-background-primary-default)", color: "var(--color-text-primary)", borderColor: "var(--color-border-primary)" } }] : [];
    }));
    setMoves({}); setMembers([]); setSelected("");
  }, [read.data, setNodes]);
  const object = read.data?.canvas.objects.find(object => object.id === selected);
  const positionOperations = useMemo<CanvasOperation[]>(() => Object.entries(moves).flatMap(([id, fields]) => {
    const item = read.data?.canvas.items.find(item => item.item_id === id);
    return item ? [{ op: "place" as const, id, expected_revision: item.revision, fields }] : [];
  }), [moves, read.data]);
  const send = (operations: CanvasOperation[]) => mutation.send({ op: "canvas_batch", reads: [], operations });
  return <div className="space-y-3">
    <ReadFeedback {...read} />
    <p className="text-caption-1-regular text-text-tertiary">{t("spellcast.workbench.canvasHint")}</p>
    {read.data && <>
      <div className="h-[360px] rounded-lg border border-border-primary" role="region" aria-label={t("spellcast.workbench.canvas")}>
        <ReactFlow nodes={nodes} onNodesChange={onNodesChange} nodesDraggable={!mutation.blocked} nodesConnectable={false} edgesFocusable={false}
          fitView minZoom={0.1} maxZoom={2} proOptions={{ hideAttribution: true }} onNodeClick={(_, node) => setSelected(node.id)}
          onNodeDragStop={(_, node) => setMoves(current => ({ ...current, [node.id]: node.position }))}>
          <Background color="var(--color-border-button-default)" />
        </ReactFlow>
      </div>
      <Button size="small" variant="secondary" disabled={mutation.blocked || !positionOperations.length} onClick={() => void send(positionOperations)}>{t("spellcast.workbench.saveLayout")}</Button>
      <Select aria-label={t("spellcast.workbench.selectObject")} selectedKey={selected || null} onSelectionChange={key => setSelected(String(key))}>
        {read.data.canvas.objects.map(object => <SelectItem key={object.id} id={object.id}>{contentLabel(object.content, read.data!)}</SelectItem>)}
      </Select>
      {object && <div className="space-y-2 rounded-lg border border-border-primary p-3">
        <p className="text-body-medium">{contentLabel(object.content, read.data)} · {t("spellcast.revision", { revision: object.content_revision })}</p>
        {object.content.type === "text" && <JsonEditor key={`${object.id}:${object.content_revision}`} label={t("spellcast.workbench.editCard")}
          initial={{ title: object.content.title, text: object.content.text }} disabled={mutation.blocked}
          onSave={fields => send([{ op: "patch_content", id: object.id, expected_revision: object.content_revision, fields }])} />}
        {object.content.type === "image" && /^data:image\/(png|jpeg|webp|gif);base64,/.test(object.content.src) && <img className="max-h-64 max-w-full object-contain" src={object.content.src} alt={object.content.alt} />}
        {object.content.type === "node" && <p className="whitespace-pre-wrap break-words">{read.data.nodes.find(node => node.id === (object.content as { id: string }).id)?.body}</p>}
        {object.content.type !== "text" && <p className="text-caption-1-regular text-text-tertiary">{t("spellcast.workbench.otherContent")}</p>}
        <TextArea label={t("spellcast.workbench.annotation")} value={annotation} onChange={setAnnotation} />
        {object.content_revision === 0 && <p className="text-caption-1-regular text-text-tertiary">{t("spellcast.workbench.legacyAnnotationUnavailable")}</p>}
        <Button size="small" variant="secondary" disabled={mutation.blocked || !annotation.trim() || object.content_revision === 0}
          onClick={() => void send([{ op: "annotate", id: crypto.randomUUID(), expected_revision: 0, anchor: { object_id: object.id, content_revision: object.content_revision }, text: annotation }])}>{t("spellcast.workbench.addAnnotation")}</Button>
      </div>}
      <form className="space-y-2" onSubmit={event => { event.preventDefault(); if (!mutation.blocked && title.trim()) void send([{ op: "create", id: crypto.randomUUID(), content: { type: "text", title, text }, placement: { x: 0, y: 0 } }]); }}>
        <Input label={t("spellcast.workbench.cardTitle")} value={title} onChange={setTitle} />
        <TextArea label={t("spellcast.workbench.cardText")} value={text} onChange={setText} />
        <Button type="submit" size="small" variant="secondary" disabled={mutation.blocked || !title.trim()}>{t("spellcast.workbench.createCard")}</Button>
      </form>
      <div className="space-y-2">
        <p>{t("spellcast.workbench.groupSelection")}</p>
        {read.data.canvas.objects.map(object => <label key={object.id} className="flex items-center gap-2 text-caption-1-regular">
          <input type="checkbox" checked={members.includes(object.id)} onChange={event => setMembers(current => event.target.checked ? [...current, object.id] : current.filter(id => id !== object.id))} />{contentLabel(object.content, read.data!)}
        </label>)}
        <Button size="small" variant="secondary" disabled={mutation.blocked || !members.length} onClick={() => void send([{ op: "compose", id: crypto.randomUUID(), expected_revision: 0, title: title || t("spellcast.workbench.group"), members, arrangement: "free" }])}>{t("spellcast.workbench.createGroup")}</Button>
        <ul>{read.data.canvas.compositions.map(composition => <li key={composition.id}>{composition.title} · {composition.members.length}</li>)}</ul>
        <ul>{read.data.canvas.annotations.filter(note => !note.removed).map(note => <li key={note.id} className="whitespace-pre-wrap break-words">{note.text}</li>)}</ul>
      </div>
      <JsonEditor label={t("spellcast.workbench.advancedCanvas")} initial={{ reads: [], operations: [] } as { reads: { kind: "content" | "presentation" | "composition" | "annotation"; id: string; revision: number }[]; operations: CanvasOperation[] }}
        disabled={mutation.blocked} onSave={batch => mutation.send({ ...batch, op: "canvas_batch" })} />
    </>}
  </div>;
}
