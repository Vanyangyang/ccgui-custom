import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import type { DirEntry } from "@/lib/ipc";

const mocks = vi.hoisted(() => ({
  listDir: vi.fn(),
  readFile: vi.fn(async (_path: string) => ({ kind: "text", text: "", dataUrl: null, truncated: false })),
  gitTreeStatus: vi.fn(),
  gitRepositorySummaries: vi.fn(),
  gitFileColors: vi.fn(),
}));
const browserMock = vi.hoisted(() => ({ deactivate: vi.fn() }));
vi.mock("@/lib/ipc", () => ({ ipc: mocks }));
vi.mock("@/features/browser/store", () => ({
  useBrowserStore: { getState: () => browserMock },
}));
import { useGitStore } from "@/features/git/store";
import { resetMissionStore, useMissionStore } from "@/features/mission/store";
import { usePluginHubStore } from "@/features/plugins/hub/store";
import { usePluginTabsStore } from "@/features/plugins/runtime/center-tabs";
import {
  markOpenFilesCheckpointRestored,
  OPEN_FILES_KEY,
  readPersistedOpenFiles,
  resetOpenFilesRestoreStateForTest,
  useFilesStore,
} from "./store";

const entry = (name: string, isDir = false): DirEntry => ({ name, isDir, size: 0, mtimeMs: 0 });
const emptyStatus = () => ({ repositories: [], fileColors: {} });

describe("file tree Git refresh", () => {
  beforeEach(() => {
    vi.useRealTimers();
    vi.resetAllMocks();
    mocks.listDir.mockResolvedValue([entry("file.txt")]);
    mocks.gitTreeStatus.mockResolvedValue(emptyStatus());
    mocks.gitRepositorySummaries.mockResolvedValue([]);
    mocks.gitFileColors.mockResolvedValue({});
    useFilesStore.setState({ root: "/repo", roots: [], children: { "/repo": [], "/repo/sub": [] }, expanded: {}, loadingDirs: {}, dirErrors: {}, repositories: {}, fileColors: {}, refreshing: false });
  });

  it("loads distinct available project roots and ignores replies after switching", async () => {
    let finish!: (entries: DirEntry[]) => void;
    mocks.listDir.mockImplementation((path) => path === "/old" ? new Promise((resolve) => { finish = resolve; }) : Promise.resolve([entry("current.txt")]));
    const member = (path: string, status: "available" | "missing" = "available") => ({ path, label: path, role: "development" as const, status });
    useFilesStore.getState().setProjectRoots("/old", [member("/old"), member("/old/nested"), member("/gone", "missing")]);
    expect(mocks.listDir).toHaveBeenCalledTimes(1);
    useFilesStore.getState().setProjectRoots("/new", [member("/new"), member("/plan")]);
    await vi.waitFor(() => expect(useFilesStore.getState().children["/plan"]).toBeDefined());
    finish([entry("stale.txt")]);
    await Promise.resolve();
    expect(useFilesStore.getState().children["/old"]).toBeUndefined();
    expect(useFilesStore.getState().children["/new"]).toEqual([entry("current.txt")]);
    expect(mocks.listDir).not.toHaveBeenCalledWith("/gone");
  });

  it("keeps an available root usable when another root fails", async () => {
    mocks.listDir.mockImplementation((path) => path === "/broken" ? Promise.reject(new Error("missing directory")) : Promise.resolve([entry("usable.txt")]));
    useFilesStore.getState().setProjectRoots("/good", ["/broken", "/good"].map((path) => ({ path, label: path, role: "development", status: "available" })));
    await vi.waitFor(() => expect(useFilesStore.getState().dirErrors["/broken"]).toContain("missing directory"));
    expect(useFilesStore.getState().children["/good"]).toEqual([entry("usable.txt")]);
  });

  it("batches all loaded levels instead of requesting a scan per directory", async () => {
    await useFilesStore.getState().refreshTree();
    expect(mocks.gitTreeStatus).toHaveBeenCalledTimes(1);
    expect(mocks.gitTreeStatus).toHaveBeenCalledWith([
      { path: "/repo", files: ["file.txt"], directories: [] },
      { path: "/repo/sub", files: ["file.txt"], directories: [] },
    ]);
    expect(mocks.gitFileColors).not.toHaveBeenCalled();
    expect(mocks.gitRepositorySummaries).not.toHaveBeenCalled();
  });

  it("keeps refreshing true until Git settles and rejects duplicate refreshes", async () => {
    vi.useFakeTimers();
    let finish!: (value: ReturnType<typeof emptyStatus>) => void;
    const pending = new Promise<ReturnType<typeof emptyStatus>>((resolve) => { finish = resolve; });
    mocks.gitTreeStatus.mockReturnValue(pending);
    mocks.gitFileColors.mockReturnValue(pending);
    const refresh = useFilesStore.getState().refreshTree();
    await vi.advanceTimersByTimeAsync(600);
    expect(useFilesStore.getState().refreshing).toBe(true);
    await useFilesStore.getState().refreshTree();
    expect(mocks.listDir).toHaveBeenCalledTimes(2);
    finish(emptyStatus());
    await refresh;
    expect(useFilesStore.getState().refreshing).toBe(false);
  });

  it("removes obsolete repository badges and colors after a successful refresh", async () => {
    useFilesStore.setState({ repositories: { "/repo": { path: "/repo", branch: "main", changed: 1, untracked: 0 } }, fileColors: { "/repo": { "file.txt": "modified" } } });
    await useFilesStore.getState().refreshTree();
    expect(useFilesStore.getState().repositories).toEqual({});
    expect(useFilesStore.getState().fileColors["/repo"]).toEqual({});
  });

  it("awaits Git when invalidating a directory and recovers from Git failure", async () => {
    let fail!: (error: Error) => void;
    mocks.gitTreeStatus.mockReturnValue(new Promise((_, reject) => { fail = reject; }));
    let settled = false;
    const refresh = useFilesStore.getState().invalidateDir("/repo").then(() => { settled = true; });
    await vi.waitFor(() => expect(mocks.gitTreeStatus).toHaveBeenCalledTimes(1));
    expect(settled).toBe(false);
    fail(new Error("Git unavailable"));
    await refresh;
    expect(settled).toBe(true);
    expect(useFilesStore.getState().children["/repo"]).toEqual([entry("file.txt")]);
  });

  it("retains cached Git state on failure and allows a fresh retry", async () => {
    useFilesStore.setState({ fileColors: { "/repo": { "file.txt": "modified" } } });
    mocks.gitTreeStatus.mockRejectedValueOnce(new Error("Git unavailable"));
    await useFilesStore.getState().refreshTree();
    expect(useFilesStore.getState().refreshing).toBe(false);
    expect(useFilesStore.getState().fileColors["/repo"]).toEqual({ "file.txt": "modified" });
    await useFilesStore.getState().refreshTree();
    expect(mocks.gitTreeStatus).toHaveBeenCalledTimes(2);
    expect(useFilesStore.getState().fileColors["/repo"]).toEqual({});
  });

  it("discards old Git replies after switching away and back to the same root", async () => {
    let finish!: (value: { repositories: []; fileColors: Record<string, Record<string, string>> }) => void;
    mocks.gitTreeStatus.mockReturnValueOnce(new Promise((resolve) => { finish = resolve; }));
    const refresh = useFilesStore.getState().refreshTree();
    await vi.waitFor(() => expect(mocks.gitTreeStatus).toHaveBeenCalledTimes(1));
    useFilesStore.getState().setRoot("");
    useFilesStore.getState().setRoot("/repo");
    await vi.waitFor(() => expect(mocks.gitTreeStatus).toHaveBeenCalledTimes(2));
    finish({ repositories: [], fileColors: { "/repo": { "stale.txt": "modified" } } });
    await refresh;
    expect(useFilesStore.getState().fileColors["/repo"]).toEqual({});
  });
});

/** 文件抢到中心时，其余中心面（插件中心/插件页/工作台/差异/浏览器）要让位，
 *  否则编辑器页签亮了，画面还停在原来那一面。 */
describe("文件打开时的中心面互斥", () => {
  beforeEach(() => {
    vi.clearAllMocks();
    useFilesStore.setState({
      root: "/repo",
      children: {},
      expanded: {},
      loadingDirs: {},
      dirErrors: {},
      repositories: {},
      fileColors: {},
      refreshing: false,
      openFiles: [],
      fileStates: {},
      activeFilePath: null,
      dirtyPaths: {},
    });
    usePluginHubStore.setState({ open: true, active: true, view: "market" });
    usePluginTabsStore.setState({ tabs: ["plugin:demo:main"], activeId: "plugin:demo:main" });
    resetMissionStore();
    useMissionStore.setState({ open: true, active: true });
    useGitStore.setState({
      diffView: { workspacePath: "/repo", target: { file: "a.ts", staged: false } },
    });
  });

  afterEach(() => {
    usePluginHubStore.setState({ open: false, active: false, view: "market" });
    usePluginTabsStore.setState({ tabs: [], activeId: null });
    resetMissionStore();
    useGitStore.setState({ diffView: null });
  });

  function expectOnlyFileLeft() {
    expect(usePluginHubStore.getState().active).toBe(false);
    expect(usePluginTabsStore.getState().activeId).toBeNull();
    expect(useMissionStore.getState().active).toBe(false);
    expect(useGitStore.getState().diffView).toBeNull();
    expect(browserMock.deactivate).toHaveBeenCalled();
  }

  it("openFile（文件树/搜索/插件桥）让其他中心面靠边", async () => {
    await useFilesStore.getState().openFile("/repo/a.ts");
    expectOnlyFileLeft();
    expect(useFilesStore.getState().activeFilePath).toBe("/repo/a.ts");
  });

  it("activateFile（页签选择/已加载文件）同样清场", () => {
    useFilesStore.setState({
      fileStates: {
        "/repo/a.ts": {
          path: "/repo/a.ts",
          content: { kind: "text", text: "", dataUrl: null, truncated: false, readOnly: false },
          loading: false,
          error: null,
          loadNonce: 0,
        },
      },
    });
    useFilesStore.getState().activateFile("/repo/a.ts");
    expectOnlyFileLeft();
    expect(useFilesStore.getState().activeFilePath).toBe("/repo/a.ts");
  });
});

describe("已打开文件页签持久化与冷启动恢复", () => {
  beforeEach(() => {
    vi.clearAllMocks();
    localStorage.clear();
    resetOpenFilesRestoreStateForTest();
    mocks.readFile.mockResolvedValue({ kind: "text", text: "hello", dataUrl: null, truncated: false });
    useFilesStore.setState({
      openFiles: [],
      fileStates: {},
      activeFilePath: null,
      dirtyPaths: {},
    });
  });

  afterEach(() => {
    localStorage.clear();
    resetOpenFilesRestoreStateForTest();
  });

  it("记录打开的文件顺序与激活态，并在全部关闭后清除存储", async () => {
    await useFilesStore.getState().openFile("/repo/a.ts");
    await useFilesStore.getState().openFile("/repo/b.ts");
    expect(readPersistedOpenFiles()).toEqual({
      openFiles: ["/repo/a.ts", "/repo/b.ts"],
      activeFilePath: "/repo/b.ts",
    });

    useFilesStore.getState().clearActiveFile();
    expect(readPersistedOpenFiles()).toEqual({
      openFiles: ["/repo/a.ts", "/repo/b.ts"],
      activeFilePath: null,
    });

    useFilesStore.getState().moveOpenFile("/repo/b.ts", 0);
    expect(readPersistedOpenFiles().openFiles).toEqual(["/repo/b.ts", "/repo/a.ts"]);

    useFilesStore.getState().closeFile("/repo/a.ts");
    useFilesStore.getState().closeFile("/repo/b.ts");
    expect(localStorage.getItem(OPEN_FILES_KEY)).toBeNull();
  });

  it("冷启动恢复存在的文件并静默丢弃已删除文件", async () => {
    localStorage.setItem(
      OPEN_FILES_KEY,
      JSON.stringify({
        openFiles: ["/repo/keep.ts", "/repo/deleted.ts", "/repo/also.ts"],
        activeFilePath: "/repo/keep.ts",
      }),
    );
    mocks.readFile.mockImplementation(async (path: string) => {
      if (path === "/repo/deleted.ts") throw new Error("ENOENT");
      return { kind: "text", text: `content:${path}`, dataUrl: null, truncated: false };
    });

    await useFilesStore.getState().restoreOpenFiles();

    expect(useFilesStore.getState().openFiles).toEqual(["/repo/keep.ts", "/repo/also.ts"]);
    expect(useFilesStore.getState().activeFilePath).toBe("/repo/keep.ts");
    expect(useFilesStore.getState().fileStates["/repo/keep.ts"].content).toMatchObject({
      text: "content:/repo/keep.ts",
    });
    expect(readPersistedOpenFiles()).toEqual({
      openFiles: ["/repo/keep.ts", "/repo/also.ts"],
      activeFilePath: "/repo/keep.ts",
    });
  });

  it("热更新 checkpoint 已恢复时不再触发冷启动恢复", async () => {
    localStorage.setItem(
      OPEN_FILES_KEY,
      JSON.stringify({ openFiles: ["/repo/stale.ts"], activeFilePath: "/repo/stale.ts" }),
    );
    markOpenFilesCheckpointRestored();

    await useFilesStore.getState().restoreOpenFiles();
    expect(useFilesStore.getState().openFiles).toEqual([]);
    expect(mocks.readFile).not.toHaveBeenCalled();
  });
});
