/**
 * Antigravity CLI (`/swarm`) live board UI state & shared lightweight snapshot cache.
 *
 * - `useSwarmBoardStore` controls the singleton live-board overlay (`/swarm board`,
 *   `Alt+S`, RunStatusStrip Swarm pill, or inline assistant message cue).
 * - `useSwarmSnapshotCache` shares fetched `SwarmSnapshot` results by `sessionId`
 *   across RunStatusStrip, inline message banners, and the open board so opening
 *   the board is instant and never duplicates IPC requests.
 */
import { create } from "zustand";
import { ipc, type SwarmSnapshot } from "@/lib/ipc";

export interface SwarmBoardTarget {
  sessionId: string | null;
  workspacePath?: string | null;
  engine?: string | null;
}

interface SwarmBoardState {
  open: boolean;
  /** Explicit target session when opened from a specific message/pane;
   *  null falls back to the currently focused active chat session. */
  targetSessionId: string | null;
  targetWorkspacePath: string | null;
  targetEngine: string | null;
  openBoard(target?: SwarmBoardTarget): void;
  toggleBoard(target?: SwarmBoardTarget): void;
  closeBoard(): void;
}

export const useSwarmBoardStore = create<SwarmBoardState>((set) => ({
  open: false,
  targetSessionId: null,
  targetWorkspacePath: null,
  targetEngine: null,
  openBoard: (target) =>
    set({
      open: true,
      targetSessionId: target?.sessionId ?? null,
      targetWorkspacePath: target?.workspacePath ?? null,
      targetEngine: target?.engine ?? null,
    }),
  toggleBoard: (target) =>
    set((state) => {
      if (state.open) {
        return {
          open: false,
          targetSessionId: null,
          targetWorkspacePath: null,
          targetEngine: null,
        };
      }
      return {
        open: true,
        targetSessionId: target?.sessionId ?? null,
        targetWorkspacePath: target?.workspacePath ?? null,
        targetEngine: target?.engine ?? null,
      };
    }),
  closeBoard: () =>
    set({
      open: false,
      targetSessionId: null,
      targetWorkspacePath: null,
      targetEngine: null,
    }),
}));

interface CachedSwarmEntry {
  snapshot: SwarmSnapshot | null;
  fetchedAt: number;
  error: string | null;
}

interface SwarmCacheState {
  bySessionId: Record<string, CachedSwarmEntry>;
  refresh(sessionId: string): Promise<SwarmSnapshot | null>;
  clear(sessionId: string): void;
}

const inflightBySession = new Map<string, Promise<SwarmSnapshot | null>>();

export const useSwarmSnapshotCache = create<SwarmCacheState>((set) => ({
  bySessionId: {},
  refresh: async (sessionId: string) => {
    const sid = sessionId.trim();
    if (!sid) return null;
    const existing = inflightBySession.get(sid);
    if (existing) return existing;
    if (typeof ipc.agySwarmSnapshot !== "function") return null;
    const req = ipc
      .agySwarmSnapshot(sid)
      .then((snapshot) => {
        set((state) => ({
          bySessionId: {
            ...state.bySessionId,
            [sid]: { snapshot, fetchedAt: Date.now(), error: null },
          },
        }));
        return snapshot;
      })
      .catch((err: unknown) => {
        const message = err instanceof Error ? err.message : String(err);
        set((state) => ({
          bySessionId: {
            ...state.bySessionId,
            [sid]: {
              snapshot: state.bySessionId[sid]?.snapshot ?? null,
              fetchedAt: Date.now(),
              error: message,
            },
          },
        }));
        throw err;
      })
      .finally(() => {
        if (inflightBySession.get(sid) === req) {
          inflightBySession.delete(sid);
        }
      });
    inflightBySession.set(sid, req);
    return req;
  },
  clear: (sessionId: string) =>
    set((state) => {
      if (!(sessionId in state.bySessionId)) return state;
      const next = { ...state.bySessionId };
      delete next[sessionId];
      return { bySessionId: next };
    }),
}));

/** Matches AGY CLI's native `open_board` line emitted by swarm coordinators
 *  (e.g. `Run /swarm board (default shortcut alt+s) to open the live board.`).
 *  Also matches a standalone `/swarm board` command line. Does NOT match
 *  ordinary prose merely mentioning `/swarm` in general. */
const SWARM_OPEN_BOARD_CUE_RE =
  /(?:^|\n)\s*(?:Run\s+`?\/swarm\s+board`?(?:\s*\([^)\n]*\))?\s+to\s+open\s+the\s+live\s+board\.?|`?\/swarm\s+board`?)\s*(?:$|\n)/i;

export function hasSwarmBoardCue(text: string): boolean {
  if (!text || !text.toLowerCase().includes("/swarm board")) return false;
  return SWARM_OPEN_BOARD_CUE_RE.test(text);
}
