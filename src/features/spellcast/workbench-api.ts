import { invoke } from "@/lib/transport";
import type { RecordFilters, SpellcastHistory, SpellcastObject, SpellcastRecord } from "./api";

export interface ApiError { code: string; retryable: boolean; outcomeUnknown: boolean; requestId?: string }
export type ApiReply<T> = { ok: true; data: T } | { ok: false; error: ApiError };
export interface WorkbenchStatus { enabled: boolean; connected: boolean; environmentDisabled: boolean; connectionError?: string; recordWriteAvailable: boolean; sigilWriteAvailable: boolean; sigilClaimAvailable?: boolean; sigilRunAvailable?: boolean; writeState?: string; pinned?: boolean }
export interface ProjectSummary { id: string; name: string; revision: number; archived: boolean }
export type WorkbenchRead = { op: "projects" | "canvas" | "sigils" | "bubble_events" }
  | ({ op: "records"; projectId: string } & RecordFilters)
  | { op: "objects"; projectId: string }
  | { op: "record" | "history"; projectId: string; id: string }
  | { op: "sigil"; id: string }
  | { op: "mutation_status"; requestId: string };
export type CanvasContent = { type: "text"; title: string; text: string }
  | { type: "image"; title: string; src: string; alt: string }
  | { type: "shape"; title: string; shape: "rect" | "ellipse"; fill: string; text: string }
  | { type: "work_record"; project_id: string; record_id: string }
  | { type: "sigil"; sigil_id: string }
  | { type: "node" | "reply"; id: string }
  | { type: "unsupported" | "block" | "source_table" | "source_skeleton" };
export interface CanvasObject { id: string; content_revision: number; content: CanvasContent }
export interface CanvasPlacement { item_id: string; revision: number; x: number; y: number; z: number; width: number; height: number; removed: boolean; appearance: "plain" | "card" }
export type CanvasPlacementFields = Partial<Pick<CanvasPlacement, "x" | "y" | "z" | "width" | "height" | "removed" | "appearance">>;
export interface CanvasComposition { id: string; revision: number; title: string; description?: string; members: string[]; arrangement?: string }
export interface CanvasAnnotation { id: string; revision: number; text: string; removed: boolean; anchor: { object_id: string; content_revision: number } }
export interface CanvasSnapshot {
  canvas: { revision: number; objects: CanvasObject[]; items: CanvasPlacement[]; compositions: CanvasComposition[]; annotations: CanvasAnnotation[] };
  nodes: { id: string; title: string; body: string; revision?: number }[];
  replies: { id: string; title?: string }[];
}
export interface SigilStep { id: string; title: string; instructions: string; inputs: string[]; scope: string[]; checks: ({ kind: "manual"; label: string; description: string } | { kind: "command"; label: string; argv: string[]; timeout_s: number })[]; depends_on: string[]; stop_when: string[] }
export interface SigilPlan { title: string; goal: string; repository: string; base_ref: string; location: "worktree" | "in_place"; worktree_path: string; materials: { object_id: string; content_revision: number }[]; open_questions: string[]; steps: SigilStep[] }
export interface SigilSummary { id: string; title: string; state: string; revision: number; steps: number }
export interface SigilView { sigil: { id: string; plan: SigilPlan; state: string; revision: number; executor_epoch?: number | null }; lights: Record<string, string> }
export type RecordFields = Pick<SpellcastRecord, "title" | "goal" | "scope" | "status" | "result" | "boundaries" | "next_step" | "object_id" | "references">;
export type CanvasOperation = { op: "create"; id: string; content: CanvasContent; placement?: CanvasPlacementFields }
  | { op: "patch_content"; id: string; expected_revision: number; fields: { title?: string; text?: string; src?: string; alt?: string; fill?: string } }
  | { op: "place"; id: string; expected_revision: number; fields: CanvasPlacementFields }
  | { op: "compose"; id: string; expected_revision: number; title: string; description?: string; members: string[]; arrangement?: "free" | "side_by_side" | "figure_caption" | "sequence" }
  | { op: "annotate"; id: string; expected_revision: number; anchor: { object_id: string; content_revision: number }; text: string }
  | { op: "remove_annotation"; id: string; expected_revision: number; removed: boolean }
  | { op: "ungroup"; id: string; expected_revision: number };
export type WorkbenchMutation = { requestId: string } & (
  { op: "canvas_batch"; reads: { kind: "content" | "presentation" | "composition" | "annotation"; id: string; revision: number }[]; operations: CanvasOperation[] }
  | { op: "put_record"; projectId: string; id: string; expectedRevision: number; fields: RecordFields }
  | { op: "sigil_create"; plan: SigilPlan }
  | { op: "sigil_put_plan"; sigilId: string; expectedRevision: number; plan: SigilPlan }
  | { op: "sigil_claim"; sigilId: string; label?: string }
  | { op: "sigil_start_step"; sigilId: string; stepId: string; executorEpoch?: number }
  | { op: "sigil_report_step"; sigilId: string; stepId: string; executorEpoch?: number; summary?: string; evidence?: string[] }
  | { op: "sigil_execute"; sigilId: string; expectedRevision: number }
  | { op: "bubble_create"; fields: { tease: string; title?: string; body?: string; kind?: string; shape?: string; size?: string; node_id?: string } }
);
export type MutationInput = WorkbenchMutation extends infer T ? T extends { requestId: string } ? Omit<T, "requestId"> : never : never;
export const workbenchApi = {
  status: () => invoke<ApiReply<WorkbenchStatus>>("spellcast_workbench_status"),
  setEnabled: (enabled: boolean) => invoke<ApiReply<WorkbenchStatus>>("spellcast_workbench_set_enabled", { enabled }),
  read: <T,>(request: WorkbenchRead) => invoke<ApiReply<T>>("spellcast_workbench_read", { request }),
  mutate: (request: WorkbenchMutation) => invoke<ApiReply<unknown>>("spellcast_workbench_mutate", { request }),
};
export const workbenchProjectReader = {
  async records(projectId: string, filters: RecordFilters) {
    return unwrap(await workbenchApi.read<{ records: SpellcastRecord[] }>({ op: "records", projectId, ...filters }));
  },
  async objects(projectId: string) { return unwrap(await workbenchApi.read<{ objects: SpellcastObject[] }>({ op: "objects", projectId })); },
  async history(projectId: string, id: string) { return unwrap(await workbenchApi.read<{ history: SpellcastHistory[] }>({ op: "history", projectId, id })); },
};
export function unwrap<T>(reply: ApiReply<T>): T {
  if (reply.ok) return reply.data;
  throw new Error(`[spellcast:${reply.error.code}]`);
}
