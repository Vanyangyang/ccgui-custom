import { act } from "react";
import { createRoot, type Root } from "react-dom/client";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import i18n from "@/lib/i18n";
import { useHandoffStore, type PendingHandoffSession } from "../session-cleanup";
import { useChatStore, type ActiveSession } from "../store";
import { HandoffOverlayCard } from "./HandoffOverlayCard";

const mocks = vi.hoisted(() => ({
  compressionControlsProps: vi.fn(),
}));

vi.mock("@/lib/transport", () => ({
  invoke: vi.fn(),
  isWeb: false,
  listen: vi.fn(async () => () => {}),
}));

vi.mock("./HandoffCompressionControls", () => ({
  HandoffCompressionControls: (props: Record<string, unknown>) => {
    mocks.compressionControlsProps(props);
    return (
      <div
        data-testid="mock-compression-controls"
        data-compression-running={String(Boolean(props.compressionRunning))}
        data-show-quick-downgrade={String(Boolean(props.showQuickDowngrade))}
      />
    );
  },
}));

vi.mock("./HandoffChildrenControl", () => ({
  HandoffChildrenControl: () => null,
}));

vi.mock("./HandoffWorkspaceControl", () => ({
  HandoffWorkspaceControl: () => null,
}));

Object.assign(globalThis, { IS_REACT_ACT_ENVIRONMENT: true });

function makeEntry(overrides: Partial<PendingHandoffSession> = {}): PendingHandoffSession {
  return {
    id: "handoff-1",
    workspacePath: "/ws/demo",
    sourceEngine: "claude",
    sourceSessionId: "sess-12345678",
    sourceTitle: "Source Session",
    targetEngine: "claude",
    mode: "grok",
    compressionModel: "claude-opus-4-6",
    compressionSelection: { engine: "claude", model: "claude-opus-4-6" },
    compressionRunning: true,
    compressionStopped: false,
    queuedRerunPending: false,
    draftStructureDetached: false,
    preflight: null,
    preflightStatus: "idle",
    activeWorkflowWarning: false,
    targetClaudeUltracode: false,
    grokStatus: "running",
    grokSummary: null,
    grokError: null,
    grokStartedAt: Date.now(),
    grokDurationMs: null,
    archiveSourceOnSend: false,
    sourceArchived: false,
    createdAt: Date.now(),
    sending: false,
    ...overrides,
  };
}

const ACTIVE_CLAUDE: ActiveSession = {
  engine: "claude",
  sessionId: null,
  workspacePath: "/ws/demo",
};

describe("HandoffOverlayCard", () => {
  let container: HTMLDivElement;
  let root: Root;

  beforeEach(async () => {
    mocks.compressionControlsProps.mockClear();
    await i18n.changeLanguage("zh");
    useChatStore.setState({ activeEngine: "claude" });
    useHandoffStore.setState({ byWorkspace: {} });
    container = document.createElement("div");
    document.body.appendChild(container);
    root = createRoot(container);
  });

  afterEach(async () => {
    await act(async () => root.unmount());
    container.remove();
    useHandoffStore.setState({ byWorkspace: {} });
  });

  it("locks compression picker while actively running, and unlocks it immediately once compressionStopped is true", async () => {
    useHandoffStore.setState({
      byWorkspace: { "/ws/demo": makeEntry({ compressionRunning: true, compressionStopped: false, grokStatus: "running" }) },
    });
    await act(async () => {
      root.render(<HandoffOverlayCard active={ACTIVE_CLAUDE} model="claude-opus-4-6" effort="medium" />);
    });

    const controls = container.querySelector('[data-testid="mock-compression-controls"]');
    expect(controls?.getAttribute("data-compression-running")).toBe("true");
    expect(controls?.getAttribute("data-show-quick-downgrade")).toBe("true");
    const statusText = container.querySelector('[data-testid="handoff-grok-status"]')?.textContent ?? "";
    expect(statusText).not.toContain("10:00");

    // User clicks "Stop compression": native flight is still winding down (compressionRunning: true)
    // while compressionStopped flips true -> picker must unlock immediately.
    await act(async () => {
      useHandoffStore.setState({
        byWorkspace: {
          "/ws/demo": makeEntry({
            compressionRunning: true,
            compressionStopped: true,
            grokStatus: "idle",
            grokStartedAt: null,
          }),
        },
      });
    });

    expect(
      container.querySelector('[data-testid="mock-compression-controls"]')?.getAttribute("data-compression-running"),
    ).toBe("false");
    expect(container.querySelector('[data-testid="handoff-stopping-hint"]')).not.toBeNull();
  });

  it("only mounts on the pending tab matching entry.targetEngine", async () => {
    useHandoffStore.setState({
      byWorkspace: { "/ws/demo": makeEntry({ targetEngine: "claude" }) },
    });

    await act(async () => {
      root.render(
        <HandoffOverlayCard
          active={{ engine: "codex", sessionId: null, workspacePath: "/ws/demo" }}
          model="gpt-6"
        />,
      );
    });
    expect(container.querySelector('[data-testid="handoff-overlay-card"]')).toBeNull();

    await act(async () => {
      root.render(<HandoffOverlayCard active={ACTIVE_CLAUDE} model="claude-opus-4-6" />);
    });
    expect(container.querySelector('[data-testid="handoff-overlay-card"]')).not.toBeNull();
  });
});
