import { invoke } from "@/lib/transport";

/** A separate, explicit desktop launch grant; not a Spellcast Agent write grant. */
export interface SpellcastAccessInfo {
  enabled: boolean;
  projects: { projectId: string; label: string }[];
}

export type RecordStatus = "planned" | "active" | "blocked" | "done" | "cancelled";
export const RECORD_STATUSES: RecordStatus[] = ["planned", "active", "blocked", "done", "cancelled"];
export interface SpellcastRecord {
  id: string;
  project_id: string;
  revision: number;
  archived: boolean;
  title: string;
  goal: string;
  scope: string;
  status: RecordStatus;
  result: string;
  boundaries: string;
  next_step: string;
  object_id?: string | null;
  references: { label: string; uri: string; version: string }[];
  created_at_ms: number;
  updated_at_ms: number;
}
export interface SpellcastObject {
  id: string;
  project_id: string;
  revision: number;
  archived: boolean;
  name: string;
  kind: string;
}
export interface SpellcastHistory {
  project_id: string;
  id: string;
  kind: "record";
  revision: number;
  at_ms: number;
  operation: string;
  snapshot: SpellcastRecord;
}
export interface RecordFilters { query?: string; status?: RecordStatus | ""; includeArchived?: boolean }
export const spellcastApi = {
  status: () => invoke<SpellcastAccessInfo>("spellcast_status"),
  records: (projectId: string, filters: RecordFilters) =>
    invoke<{ view: "records"; records: SpellcastRecord[] }>("spellcast_query", { request: { projectId, view: "records", ...filters } }),
  objects: (projectId: string) =>
    invoke<{ view: "objects"; objects: SpellcastObject[] }>("spellcast_query", { request: { projectId, view: "objects" } }),
  history: (projectId: string, id: string) =>
    invoke<{ view: "history"; history: SpellcastHistory[] }>("spellcast_query", { request: { projectId, view: "history", id } }),
};

/** Never display raw transport/upstream errors, which may include sensitive text. */
export function spellcastErrorKey(error: unknown): string {
  const code = String(error instanceof Error ? error.message : error).match(/^\[spellcast:([a-z_]+)\]$/)?.[1];
  const known = ["disabled", "invalid_config", "forbidden", "device_unauthorized", "invalid_request", "not_found", "upstream", "invalid_response", "response_too_large", "unavailable", "timeout"];
  return `spellcast.errors.${code && known.includes(code) ? code : "unavailable"}`;
}
