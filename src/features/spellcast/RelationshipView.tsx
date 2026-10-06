import { useMemo } from "react";
import { useTranslation } from "react-i18next";
import { ReactFlow, Background, BackgroundVariant, type Node, type Edge } from "@xyflow/react";
import "@xyflow/react/dist/style.css";
import type { SpellcastObject, SpellcastRecord } from "./api";

const GRAPH_LIMIT = 160;

/** Only relationships in the selected, validated project snapshot. No additional reads. */
export function relationshipGraph(records: SpellcastRecord[], objects: SpellcastObject[], projectId: string, label: string) {
  const visible = records.filter(record => record.project_id === projectId).slice(0, GRAPH_LIMIT);
  const linked = new Set(visible.map(record => record.object_id).filter(Boolean));
  const related = objects.filter(object => object.project_id === projectId && linked.has(object.id));
  const objectIds = new Set(related.map(object => object.id));
  const style = { background: "var(--color-background-primary-default)", color: "var(--color-text-primary)", borderColor: "var(--color-border-primary)", width: 220 };
  const nodes: Node[] = [{ id: "project", position: { x: 0, y: 0 }, data: { label }, style }];
  const edges: Edge[] = [];
  related.forEach((object, index) => {
    nodes.push({ id: `object:${object.id}`, position: { x: 280, y: index * 110 }, data: { label: object.name }, style });
    edges.push({ id: `project:${object.id}`, source: "project", target: `object:${object.id}` });
  });
  visible.forEach((record, index) => {
    nodes.push({ id: `record:${record.id}`, position: { x: 560, y: index * 100 }, data: { label: record.title } , style });
    edges.push({ id: `record:${record.id}`, source: record.object_id && objectIds.has(record.object_id) ? `object:${record.object_id}` : "project", target: `record:${record.id}` });
  });
  return { nodes, edges, count: visible.length };
}

export default function RelationshipView({ records, objects, projectId, label, onSelect }: {
  records: SpellcastRecord[]; objects: SpellcastObject[]; projectId: string; label: string; onSelect: (id: string) => void;
}) {
  const { t } = useTranslation();
  const graph = useMemo(() => relationshipGraph(records, objects, projectId, label), [records, objects, projectId, label]);
  return <div className="space-y-2">
    <p className="text-caption-1-regular text-text-tertiary">{t("spellcast.graphHint", { count: graph.count, total: records.length })}</p>
    <div className="h-[360px] overflow-hidden rounded-lg border border-border-primary" role="region" aria-label={t("spellcast.relationships")}>
      <ReactFlow nodes={graph.nodes} edges={graph.edges} nodesDraggable={false} nodesConnectable={false}
        edgesFocusable={false} elementsSelectable={false} nodesFocusable={false} fitView
        fitViewOptions={{ padding: 0.2, minZoom: 0.15, maxZoom: 1 }} minZoom={0.1} maxZoom={2}
        proOptions={{ hideAttribution: true }}
        onNodeClick={(_, node) => { if (node.id.startsWith("record:")) onSelect(node.id.slice(7)); }}>
        <Background variant={BackgroundVariant.Dots} color="var(--color-border-button-default)" />
      </ReactFlow>
    </div>
  </div>;
}
