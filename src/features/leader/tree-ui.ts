import { create } from "zustand";

const STORAGE_KEY = "ccgui.leader.expanded.v1";
function initial(): Set<string> {
  try {
    const value: unknown = JSON.parse(localStorage.getItem(STORAGE_KEY) ?? "[]");
    return new Set(Array.isArray(value) ? value.filter((s): s is string => typeof s === "string") : []);
  } catch { return new Set(); }
}
function persist(expanded: Set<string>) {
  try { localStorage.setItem(STORAGE_KEY, JSON.stringify([...expanded])); } catch { /* Persistence is optional. */ }
}
export const useLeaderTreeUI = create<{
  expanded: Set<string>;
  manuallyCollapsed: Set<string>;
  toggle: (id: string, currentlyExpanded?: boolean) => void;
  reveal: (id: string) => void;
}>((set) => ({
  expanded: initial(),
  manuallyCollapsed: new Set(),
  toggle: (id, currentlyExpanded) => set((s) => {
    const isCurrentlyExpanded = currentlyExpanded ?? s.expanded.has(id);
    const expanded = new Set(s.expanded);
    const manuallyCollapsed = new Set(s.manuallyCollapsed);
    if (isCurrentlyExpanded) {
      expanded.delete(id);
      manuallyCollapsed.add(id);
    } else {
      expanded.add(id);
      manuallyCollapsed.delete(id);
    }
    persist(expanded);
    return { expanded, manuallyCollapsed };
  }),
  reveal: (id) => set((s) => {
    if (s.expanded.has(id) && !s.manuallyCollapsed.has(id)) return s;
    const expanded = new Set(s.expanded).add(id);
    const manuallyCollapsed = new Set(s.manuallyCollapsed);
    manuallyCollapsed.delete(id);
    persist(expanded);
    return { expanded, manuallyCollapsed };
  }),
}));
