import { describe, expect, it } from "vitest";
import type { SessionMeta } from "@/lib/ipc";
import {
  formatChatLinkTarget,
  isChatLinkUrl,
  normalizeChatLink,
  parseChatLink,
  resolveChatLinkInList,
  toChatLink,
} from "./chatLinks";

function makeSession(
  engine: string,
  sessionId: string,
  workspacePath: string,
  title = "Test Chat",
): SessionMeta {
  return {
    engine,
    sessionId,
    workspacePath,
    filePath: "",
    fileSize: 0,
    fileMtimeMs: 0,
    title,
    preview: "",
    createdAt: null,
    updatedAt: null,
    messageCount: 1,
    pinned: false,
    customTitle: null,
  };
}

describe("ccgui://chat internal links", () => {
  it("builds canonical ccgui://chat/<engine>/<session_id> URLs", () => {
    expect(toChatLink("Claude", "cc3a5d69-1234-5678-90ab-cdef12345678")).toBe(
      "ccgui://chat/claude/cc3a5d69-1234-5678-90ab-cdef12345678",
    );
    expect(toChatLink("codex", "sess:a!b", "G:/VibeProj/game")).toBe(
      "ccgui://chat/codex/sess%3Aa%21b?workspace=G%3A%2FVibeProj%2Fgame",
    );
  });

  it.each([
    [
      "ccgui://chat/claude/cc3a5d69-1234-5678-90ab-cdef12345678",
      { engine: "claude", sessionId: "cc3a5d69-1234-5678-90ab-cdef12345678" },
      "ccgui://chat/claude/cc3a5d69-1234-5678-90ab-cdef12345678",
    ],
    [
      "CCGUI://SESSION/Codex/01a2098c",
      { engine: "codex", sessionId: "01a2098c" },
      "ccgui://chat/codex/01a2098c",
    ],
    [
      "ccgui://chat/c1cc53be-9999-4444-8888-111111111111",
      { sessionId: "c1cc53be-9999-4444-8888-111111111111" },
      "ccgui://chat/c1cc53be-9999-4444-8888-111111111111",
    ],
    [
      "ccgui://chat/agy/fbcb6653-f8f6-4dae-8c1d-999eb1d86a1d?workspace=G%3A%2FVibeProj%2Fccgui-custom",
      {
        engine: "agy",
        sessionId: "fbcb6653-f8f6-4dae-8c1d-999eb1d86a1d",
        workspacePath: "G:/VibeProj/ccgui-custom",
      },
      "ccgui://chat/agy/fbcb6653-f8f6-4dae-8c1d-999eb1d86a1d?workspace=G%3A%2FVibeProj%2Fccgui-custom",
    ],
  ])("parses and normalizes %s", (url, expected, normalized) => {
    expect(isChatLinkUrl(url)).toBe(true);
    expect(parseChatLink(url)).toEqual(expected);
    expect(normalizeChatLink(url)).toBe(normalized);
  });

  it.each([
    "ccgui://settings/general",
    "ccgui://chat/",
    "ccgui://chat/claude/",
    "ccgui://chat//abc12345",
    "ccgui://chat/claude/abc/extra",
    "ccgui://chat/claude/a%2Fb",
    "ccgui://chat/claude/a%5Cb",
    "ccgui://chat/claude/a%00b",
    "ccgui://chat/claude/bad%ZZ",
    "ccgui://user:pass@chat/claude/abc12345",
    "ccgui://chat:80/claude/abc12345",
    "ccgui:chat/claude/abc12345",
    "ccgui:///chat/claude/abc12345",
    "ccgui://chat/claude/abc12345?workspace=",
    "ccgui://chat/claude/abc12345\n",
    "https://example.com/chat/claude/abc12345",
  ])("rejects unsupported or malformed link %s", (url) => {
    expect(parseChatLink(url)).toBeNull();
    expect(normalizeChatLink(url)).toBeNull();
  });

  it("resolves exact IDs, >=8-char unique prefixes, workspace filters, and ambiguity", () => {
    const s1 = makeSession("claude", "cc3a5d69-aaaa-bbbb-cccc-000000000001", "G:\\VibeProj\\ai-studio-collab", "AI Studio");
    const s2 = makeSession("claude", "c1cc53be-aaaa-bbbb-cccc-000000000002", "G:/VibeProj/VESPERIX-refactor-plan", "全景图");
    const s3 = makeSession("codex", "01a2098c-1111-2222-3333-000000000003", "G:/VibeProj/VESPERIX-refactor-plan/game", "白盒评估");
    const s4 = makeSession("codex", "01a2098c-9999-8888-7777-000000000004", "G:/VibeProj/VESPERIX-refactor-plan/game", "另一会话");
    const list = [s1, s2, s3, s4];

    // Exact match
    expect(resolveChatLinkInList(parseChatLink(toChatLink("claude", s1.sessionId))!, list)).toEqual({
      kind: "found",
      session: s1,
    });
    // Unique >=8-char prefix with engine
    expect(resolveChatLinkInList(parseChatLink("ccgui://chat/claude/c1cc53be")!, list)).toEqual({
      kind: "found",
      session: s2,
    });
    // Unique >=8-char prefix without engine
    expect(resolveChatLinkInList(parseChatLink("ccgui://chat/cc3a5d69")!, list)).toEqual({
      kind: "found",
      session: s1,
    });
    // Short prefix (<8 chars) does not fuzzy-match
    expect(resolveChatLinkInList(parseChatLink("ccgui://chat/claude/c1cc53")!, list)).toEqual({
      kind: "not_found",
    });
    // Ambiguous prefix reports ambiguity instead of picking arbitrarily
    expect(resolveChatLinkInList(parseChatLink("ccgui://chat/codex/01a2098c")!, list)).toEqual({
      kind: "ambiguous",
      matches: [s3, s4],
    });
    // Windows drive-letter, separator, and trailing-slash normalization on ?workspace= filter
    expect(
      resolveChatLinkInList(
        parseChatLink(`ccgui://chat/claude/cc3a5d69?workspace=${encodeURIComponent("g:/VibeProj/ai-studio-collab/")}`)!,
        list,
      ),
    ).toEqual({
      kind: "found",
      session: s1,
    });
    // Directory casing is preserved (matches workspaceCatalogPathKey contract)
    expect(
      resolveChatLinkInList(
        parseChatLink(`ccgui://chat/claude/cc3a5d69?workspace=${encodeURIComponent("g:/vibeproj/ai-studio-collab/")}`)!,
        list,
      ),
    ).toEqual({
      kind: "not_found",
    });
    expect(formatChatLinkTarget({ engine: "claude", sessionId: s1.sessionId })).toBe("claude · cc3a5d69");
  });
});
