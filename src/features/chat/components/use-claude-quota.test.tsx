import { act } from "react";
import { createRoot, type Root } from "react-dom/client";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import { ipc, type ClaudeQuotaSnapshot } from "@/lib/ipc";
import { useClaudeQuota } from "./use-claude-quota";
vi.mock("@/lib/ipc", () => ({ ipc: { claudeQuotaRead: vi.fn() } }));
Object.assign(globalThis, { IS_REACT_ACT_ENVIRONMENT: true });
let controls: ReturnType<typeof useClaudeQuota>;
function Probe({ provider, path = "C:/project", visible = true }: { provider?: string; path?: string; visible?: boolean }) {
  controls = useClaudeQuota("claude", provider, visible, path);
  return <span>{controls.snapshot?.windows.fiveHour?.usedPercentage ?? "unknown"}</span>;
}
describe("Claude quota route isolation", () => {
  let container: HTMLDivElement;
  let root: Root;
  beforeEach(() => {
    vi.clearAllMocks();
    vi.mocked(ipc.claudeQuotaRead).mockResolvedValue({ status: "ready", windows: { fiveHour: { usedPercentage: 20 } } });
    container = document.createElement("div"); document.body.appendChild(container); root = createRoot(container);
  });
  afterEach(async () => { await act(async () => root.unmount()); container.remove(); });
  async function render(provider?: string, path?: string, visible = true) { await act(async () => root.render(<Probe provider={provider} path={path} visible={visible} />)); }
  it("does not query hidden popovers, custom channels or remote accounts", async () => {
    await render(undefined, undefined, false);
    await render("custom-api");
    await render(undefined, "wsl://Ubuntu/project");
    expect(ipc.claudeQuotaRead).not.toHaveBeenCalled();
  });
  it("rejects a late native response after selecting a custom channel", async () => {
    let finish!: (value: ClaudeQuotaSnapshot) => void;
    vi.mocked(ipc.claudeQuotaRead).mockReturnValueOnce(new Promise(resolve => { finish = resolve; }));
    await render(); await render("custom-api");
    await act(async () => finish({ status: "ready", windows: { fiveHour: { usedPercentage: 80 } } }));
    expect(container.textContent).toBe("unknown");
  });
  it("keeps a missing window unavailable and uses a real zero when provided", async () => {
    vi.mocked(ipc.claudeQuotaRead).mockResolvedValueOnce({ status: "unavailable", windows: {} });
    await render(); expect(container.textContent).toBe("unknown");
    vi.mocked(ipc.claudeQuotaRead).mockResolvedValueOnce({ status: "ready", windows: { fiveHour: { usedPercentage: 0 } } });
    await act(async () => controls.refresh(true)); expect(container.textContent).toBe("0");
  });
});
