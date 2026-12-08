// @vitest-environment jsdom
import { beforeEach, describe, expect, it, vi } from "vitest";
import {
  formatReviewFeedbackMarkdown,
  submitReviewFeedbackToDraft,
  type ReviewFeedbackLabels,
} from "./review-feedback";

const insertSideAnswerMock = vi.fn();

vi.mock("@/features/sidechat/insert-answer", () => ({
  insertSideAnswer: (...args: unknown[]) => insertSideAnswerMock(...args),
}));

const ZH_LABELS: ReviewFeedbackLabels = {
  header: "方案审阅意见",
  verdictApproveRecommended: "按推荐通过",
  verdictApproveWithNotes: "带意见通过",
  verdictRequestChanges: "退回修改",
  decisionsHeading: "待决项选择",
  annotationsHeading: "批注与修改意见",
  kindComment: "批注",
  kindQuestion: "提问",
  kindChange: "需修改",
};

describe("formatReviewFeedbackMarkdown", () => {
  it("formats verdict-only feedback cleanly for all verdict states", () => {
    const approved = formatReviewFeedbackMarkdown(
      {
        viewTitle: "数据库迁移方案",
        verdict: "approve_recommended",
        decisions: [],
        annotations: [],
      },
      ZH_LABELS,
    );
    expect(approved).toBe("**方案审阅意见 (数据库迁移方案)** — 按推荐通过");

    const changes = formatReviewFeedbackMarkdown(
      {
        viewTitle: "数据库迁移方案",
        verdict: "request_changes",
        decisions: [],
        annotations: [],
      },
      {
        ...ZH_LABELS,
        header: "对「数据库迁移方案」的审阅反馈",
      },
    );
    // Avoid duplicating title when labels.header already embeds it.
    expect(changes).toBe("**对「数据库迁移方案」的审阅反馈** — 退回修改");
  });

  it("formats structured decisions and numbered annotations with quotes and sections", () => {
    const md = formatReviewFeedbackMarkdown(
      {
        viewTitle: "网关改造方案",
        verdict: "approve_with_notes",
        decisions: [
          {
            decisionId: "D1",
            decisionTitle: "限流存储",
            optionId: "redis",
            optionLabel: "Redis 滑动窗口",
          },
          {
            decisionId: "D2",
            optionId: "canary",
            optionLabel: "按 10% 灰度放量",
          },
        ],
        annotations: [
          {
            id: "a1",
            sectionId: "cc-sec-1",
            sectionTitle: "回滚方案",
            quote: "直接切回旧实例",
            kind: "change",
            note: "请补充数据库双写兼容说明",
            createdAt: 100,
          },
          {
            id: "a2",
            quote: "P99 延迟 < 30ms",
            kind: "question",
            note: "是否包含跨机房调用？",
            createdAt: 200,
          },
          {
            id: "a3",
            sectionTitle: "监控指标",
            quote: "",
            kind: "comment",
            note: "建议加上 429 命中率看板",
            createdAt: 300,
          },
        ],
      },
      ZH_LABELS,
    );

    expect(md).toBe(
      [
        "**方案审阅意见 (网关改造方案)** — 带意见通过",
        "",
        "### 待决项选择",
        "- **D1（限流存储）**：选择「Redis 滑动窗口」",
        "- **D2**：选择「按 10% 灰度放量」",
        "",
        "### 批注与修改意见",
        "1. **[需修改]** 回滚方案",
        '   > "直接切回旧实例"',
        "   请补充数据库双写兼容说明",
        "2. **[提问]**",
        '   > "P99 延迟 < 30ms"',
        "   是否包含跨机房调用？",
        "3. **[批注]** 监控指标 — 建议加上 429 命中率看板",
      ].join("\n"),
    );
  });

  it("flattens newlines and neutralizes markdown code fences in user text", () => {
    const md = formatReviewFeedbackMarkdown(
      {
        viewTitle: "Plan\n```ts\nboom\n```",
        verdict: "request_changes",
        decisions: [
          {
            decisionId: "D1",
            decisionTitle: "Line1\nLine2",
            optionId: "opt",
            optionLabel: "~~~evil~~~",
          },
        ],
        annotations: [
          {
            id: "a1",
            sectionTitle: "Sec\r\nBreak",
            quote: "line one\n```html\n<script>",
            kind: "change",
            note: "first line\n\n```js\nalert(1)\n```\n~~~end~~~",
            createdAt: 1,
          },
        ],
      },
      ZH_LABELS,
    );

    expect(md).not.toContain("```");
    expect(md).not.toContain("~~~");
    expect(md).toContain("Line1 Line2");
    expect(md).toContain("Sec Break");
    expect(md).toContain("first line");
  });
});

describe("submitReviewFeedbackToDraft", () => {
  beforeEach(() => {
    insertSideAnswerMock.mockReset();
  });

  it("inserts into regular and new: draft sessions without sending", () => {
    expect(submitReviewFeedbackToDraft("session-42", "feedback body")).toBe(true);
    expect(insertSideAnswerMock).toHaveBeenCalledWith("session-42", "feedback body");

    expect(submitReviewFeedbackToDraft("new:draft-1", "draft feedback")).toBe(true);
    expect(insertSideAnswerMock).toHaveBeenCalledWith("new:draft-1", "draft feedback");
  });

  it("rejects empty session keys or empty markdown", () => {
    expect(submitReviewFeedbackToDraft("", "feedback")).toBe(false);
    expect(submitReviewFeedbackToDraft("   ", "feedback")).toBe(false);
    expect(submitReviewFeedbackToDraft("session-42", "")).toBe(false);
    expect(submitReviewFeedbackToDraft("session-42", "  \n\t ")).toBe(false);
    expect(insertSideAnswerMock).not.toHaveBeenCalled();
  });
});
