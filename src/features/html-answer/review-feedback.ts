import { insertSideAnswer } from "@/features/sidechat/insert-answer";
import type {
  HtmlAnnotation,
  HtmlAnnotationKind,
  HtmlDecisionChoice,
  HtmlDecisionVerdict,
} from "./workbench-store";

export interface ReviewFeedbackInput {
  viewTitle: string;
  verdict: HtmlDecisionVerdict;
  decisions: readonly HtmlDecisionChoice[];
  annotations: readonly HtmlAnnotation[];
}

export interface ReviewFeedbackLabels {
  header: string;
  verdictApproveRecommended: string;
  verdictApproveWithNotes: string;
  verdictRequestChanges: string;
  decisionsHeading: string;
  annotationsHeading: string;
  kindComment: string;
  kindQuestion: string;
  kindChange: string;
}

/**
 * Normalize untrusted/user text to safe single-line plain text so embedded
 * newlines or fence delimiters (``` / ~~~) cannot break the surrounding
 * Markdown structure when inserted into the chat draft.
 */
function sanitizePlainText(value: string): string {
  return value
    .replace(/\r\n|\r|\n/g, " ")
    .replace(/`{3,}|~{3,}/g, (run) =>
      Array.from(run)
        .map((ch) => `\\${ch}`)
        .join(""),
    )
    .replace(/\s+/g, " ")
    .trim();
}

function resolveVerdictLabel(
  verdict: HtmlDecisionVerdict,
  labels: ReviewFeedbackLabels,
): string {
  switch (verdict) {
    case "approve_recommended":
      return labels.verdictApproveRecommended;
    case "approve_with_notes":
      return labels.verdictApproveWithNotes;
    case "request_changes":
      return labels.verdictRequestChanges;
  }
}

function resolveKindLabel(
  kind: HtmlAnnotationKind,
  labels: ReviewFeedbackLabels,
): string {
  switch (kind) {
    case "comment":
      return labels.kindComment;
    case "question":
      return labels.kindQuestion;
    case "change":
      return labels.kindChange;
  }
}

export function formatReviewFeedbackMarkdown(
  input: ReviewFeedbackInput,
  labels: ReviewFeedbackLabels,
): string {
  const header = sanitizePlainText(labels.header);
  const title = sanitizePlainText(input.viewTitle);
  const verdict = sanitizePlainText(resolveVerdictLabel(input.verdict, labels));

  const headerWithTitle =
    title && !header.includes(title) ? `${header} (${title})` : header;
  const sections: string[] = [`**${headerWithTitle}** — ${verdict}`];

  if (input.decisions.length > 0) {
    const decisionLines = input.decisions.map((decision) => {
      const id = sanitizePlainText(decision.decisionId);
      const decisionTitle = decision.decisionTitle
        ? sanitizePlainText(decision.decisionTitle)
        : "";
      const option = sanitizePlainText(decision.optionLabel || decision.optionId);
      const label = decisionTitle ? `${id}（${decisionTitle}）` : id;
      return `- **${label}**：选择「${option}」`;
    });
    sections.push(
      `### ${sanitizePlainText(labels.decisionsHeading)}\n${decisionLines.join("\n")}`,
    );
  }

  if (input.annotations.length > 0) {
    const annotationLines = input.annotations.map((annotation, index) => {
      const kind = sanitizePlainText(resolveKindLabel(annotation.kind, labels));
      const section = annotation.sectionTitle
        ? sanitizePlainText(annotation.sectionTitle)
        : "";
      const quote = sanitizePlainText(annotation.quote);
      const note = sanitizePlainText(annotation.note);

      const prefix = `${index + 1}. **[${kind}]**`;
      const parts: string[] = [];

      if (quote) {
        parts.push(section ? `${prefix} ${section}` : prefix);
        parts.push(`   > "${quote}"`);
        if (note) {
          parts.push(`   ${note}`);
        }
      } else if (section) {
        parts.push(note ? `${prefix} ${section} — ${note}` : `${prefix} ${section}`);
      } else {
        parts.push(note ? `${prefix} ${note}` : prefix);
      }

      return parts.join("\n");
    });
    sections.push(
      `### ${sanitizePlainText(labels.annotationsHeading)}\n${annotationLines.join("\n")}`,
    );
  }

  return sections.join("\n\n");
}

/**
 * Append formatted review feedback into the active chat draft without sending.
 * Supports draft-only `new:...` sessions as long as `sessionKey` is non-empty.
 */
export function submitReviewFeedbackToDraft(
  sessionKey: string,
  markdown: string,
): boolean {
  if (!sessionKey.trim() || !markdown.trim()) return false;
  insertSideAnswer(sessionKey, markdown);
  return true;
}
