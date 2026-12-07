import { normalizeOmpServiceTier, type OmpServiceTier } from "./omp-service-tier";

export type CodexServiceTier = OmpServiceTier | "ultrafast";
export type CodexAcceleratedTier = Exclude<CodexServiceTier, "default">;

export function normalizeCodexServiceTier(value: unknown): CodexServiceTier {
  return value === "ultrafast" ? value : normalizeOmpServiceTier(value);
}
