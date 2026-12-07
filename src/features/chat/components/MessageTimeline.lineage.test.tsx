import { act } from "react";
import { createRoot, type Root } from "react-dom/client";
import { afterEach, beforeEach, describe, expect, it, vi, type MockInstance } from "vitest";
import i18n from "@/lib/i18n";
import { ipc, type SessionHandoffLineage } from "@/lib/ipc";
import { HandoffLineageBanner } from "./MessageTimeline";

vi.mock("@/lib/transport", () => ({
  invoke: vi.fn(),
  isWeb: false,
  listen: vi.fn(async () => () => {}),
}));

Object.assign(globalThis, { IS_REACT_ACT_ENVIRONMENT: true });

describe("HandoffLineageBanner live lineage event", () => {
  let container: HTMLDivElement;
  let root: Root;
  let getLineage: MockInstance<typeof ipc.getSessionHandoffLineage>;

  beforeEach(async () => {
    await i18n.changeLanguage("zh");
    getLineage = vi.spyOn(ipc, "getSessionHandoffLineage");
    container = document.createElement("div");
    document.body.appendChild(container);
    root = createRoot(container);
  });

  afterEach(async () => {
    await act(async () => root.unmount());
    container.remove();
    vi.restoreAllMocks();
  });

  it("refetches and renders immediately when ccgui:handoff-lineage-recorded matches targetSessionId or sourceSessionId, ignores unrelated events, and cleans up listener on unmount", async () => {
    const emptyLineage: SessionHandoffLineage = { from: null, to: [] };
    const populatedLineage: SessionHandoffLineage = {
      from: {
        sessionId: "src-1",
        engine: "claude",
        workspacePath: "/ws/app",
        title: "Original Session",
        createdAt: 1,
      },
      to: [],
    };
    getLineage.mockResolvedValueOnce(emptyLineage);

    await act(async () => {
      root.render(<HandoffLineageBanner sessionKey="claude/dst-1" messageCount={1} />);
    });
    expect(getLineage).toHaveBeenCalledTimes(1);
    expect(getLineage).toHaveBeenLastCalledWith("dst-1");
    expect(container.querySelector('[data-testid="handoff-lineage-banner"]')).toBeNull();

    // Unrelated session event must not trigger a refetch.
    await act(async () => {
      window.dispatchEvent(
        new CustomEvent("ccgui:handoff-lineage-recorded", {
          detail: { sourceSessionId: "other-src", targetSessionId: "other-dst" },
        }),
      );
    });
    expect(getLineage).toHaveBeenCalledTimes(1);

    // Matching targetSessionId triggers immediate refetch and displays predecessor link.
    getLineage.mockResolvedValueOnce(populatedLineage);
    await act(async () => {
      window.dispatchEvent(
        new CustomEvent("ccgui:handoff-lineage-recorded", {
          detail: { sourceSessionId: "src-1", targetSessionId: "dst-1" },
        }),
      );
    });
    expect(getLineage).toHaveBeenCalledTimes(2);
    expect(container.querySelector('[data-testid="handoff-lineage-from-btn"]')?.textContent).toContain(
      "Original Session",
    );

    // Matching sourceSessionId also triggers immediate refetch (for successor link updates).
    getLineage.mockResolvedValueOnce({
      ...populatedLineage,
      to: [
        {
          sessionId: "dst-2",
          engine: "codex",
          workspacePath: "/ws/app",
          title: "Next Handoff",
          createdAt: 2,
        },
      ],
    });
    await act(async () => {
      window.dispatchEvent(
        new CustomEvent("ccgui:handoff-lineage-recorded", {
          detail: { sourceSessionId: "dst-1", targetSessionId: "dst-2" },
        }),
      );
    });
    expect(getLineage).toHaveBeenCalledTimes(3);
    expect(container.querySelector('[data-testid="handoff-lineage-to-btn"]')?.textContent).toContain(
      "Next Handoff",
    );

    // Unmount removes listener cleanly.
    await act(async () => root.unmount());
    await act(async () => {
      window.dispatchEvent(
        new CustomEvent("ccgui:handoff-lineage-recorded", {
          detail: { sourceSessionId: "src-1", targetSessionId: "dst-1" },
        }),
      );
    });
    expect(getLineage).toHaveBeenCalledTimes(3);
  });
});
