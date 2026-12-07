import { useCallback, useMemo, useState } from "react";
import { useTranslation } from "react-i18next";
import { Button } from "@/components/base/buttons/button";
import { ipc, type QuestionSpec } from "@/lib/ipc";
import { useChatStore, type ActiveSession } from "@/features/chat/store";
import { useLeaderStore } from "../store";
import { isDirectChild, type LeaderBranch, type PendingChildQuestion } from "../types";

interface PendingItem {
  branch: LeaderBranch;
  lineage: string[];
  question: PendingChildQuestion;
  specs: QuestionSpec[];
}

function parseSpecs(raw: unknown): QuestionSpec[] {
  if (!Array.isArray(raw)) return [];
  return raw
    .filter((item): item is Record<string, unknown> => Boolean(item && typeof item === "object"))
    .map((item) => ({
      question: typeof item.question === "string" ? item.question : "",
      header: typeof item.header === "string" ? item.header : "",
      multiSelect: Boolean(item.multiSelect),
      allowOther: item.allowOther === undefined ? true : Boolean(item.allowOther),
      options: Array.isArray(item.options)
        ? item.options
            .filter((opt): opt is Record<string, unknown> => Boolean(opt && typeof opt === "object" && typeof opt.label === "string"))
            .map((opt) => ({
              label: opt.label as string,
              description: typeof opt.description === "string" ? opt.description : undefined,
            }))
        : [],
    }))
    .filter((spec) => spec.question.trim().length > 0);
}

/**
 * Aggregates pending questions / approval prompts from direct child tasks into
 * the parent conversation rail. Non-approval questions can be answered inline;
 * approval cards strictly navigate to the child chat for explicit human review.
 */
export function ChildPendingQuestionsBar({ active, className }: { active: ActiveSession | null; className?: string }) {
  const { t } = useTranslation();
  const branches = useLeaderStore((s) => s.snapshot.branches);
  const refreshLeader = useLeaderStore((s) => s.refresh);
  const selectSession = useChatStore((s) => s.selectSession);
  const [expandedKey, setExpandedKey] = useState<string | null>(null);
  const [submittingKey, setSubmittingKey] = useState<string | null>(null);
  const [selections, setSelections] = useState<Record<string, Record<string, string | string[]>>>({});
  const [freeText, setFreeText] = useState<Record<string, Record<string, string>>>({});
  const [errorText, setErrorText] = useState<string | null>(null);

  const items = useMemo<PendingItem[]>(() => {
    if (!active?.sessionId) return [];
    const root = { engine: active.engine, sessionId: active.sessionId, workspacePath: active.workspacePath };
    const result: PendingItem[] = [];
    const TERMINAL_STATES = new Set(["completed", "failed", "stopped", "unknown", "reclaimed", "handed_off"]);
    const visited = new Set<string>();
    const queue: Array<{ parent: typeof root; ancestors: string[] }> = [{ parent: root, ancestors: [] }];
    while (queue.length > 0) {
      const current = queue.shift()!;
      for (const branch of branches) {
        if (visited.has(branch.id) || TERMINAL_STATES.has(branch.state) || !isDirectChild(branch, current.parent)) continue;
        visited.add(branch.id);
        const label = branch.title || branch.engine;
        const lineage = [...current.ancestors, label];
        for (const question of branch.pendingQuestions ?? []) {
          result.push({ branch, lineage, question, specs: parseSpecs(question.questions) });
        }
        if (branch.sessionId) {
          queue.push({
            parent: { engine: branch.engine, sessionId: branch.sessionId, workspacePath: branch.workspacePath },
            ancestors: lineage,
          });
        }
      }
    }
    return result;
  }, [active, branches]);

  const openChild = useCallback((branch: LeaderBranch) => {
    if (!branch.sessionId) return;
    void selectSession(branch.engine, branch.sessionId, branch.workspacePath);
  }, [selectSession]);

  const toggleOption = useCallback((itemKey: string, qText: string, label: string, multi: boolean) => {
    setFreeText((prev) => ({ ...prev, [itemKey]: { ...(prev[itemKey] ?? {}), [qText]: "" } }));
    setSelections((prev) => {
      const currentMap = prev[itemKey] ?? {};
      const current = currentMap[qText];
      let nextValue: string | string[];
      if (multi) {
        const list = Array.isArray(current) ? current : [];
        nextValue = list.includes(label) ? list.filter((x) => x !== label) : [...list, label];
      } else {
        nextValue = current === label ? "" : label;
      }
      return { ...prev, [itemKey]: { ...currentMap, [qText]: nextValue } };
    });
  }, []);

  const submitAnswer = useCallback(async (item: PendingItem, itemKey: string, dismiss = false) => {
    if (submittingKey === itemKey || item.question.isApproval) return;
    const targetSession = item.branch.runId ?? item.branch.sessionId;
    if (!targetSession) return;
    let payload: Record<string, string | string[]> | null = null;
    if (!dismiss) {
      const picked = selections[itemKey] ?? {};
      const typed = freeText[itemKey] ?? {};
      payload = {};
      for (const spec of item.specs) {
        const custom = (typed[spec.question] ?? "").trim();
        const val = custom || picked[spec.question];
        if (!val || (Array.isArray(val) && val.length === 0)) return;
        payload[spec.question] = val;
      }
    }
    setSubmittingKey(itemKey);
    setErrorText(null);
    try {
      await ipc.answerQuestion(targetSession, item.question.requestId, payload);
      setExpandedKey((cur) => (cur === itemKey ? null : cur));
      void refreshLeader();
    } catch (error) {
      setErrorText(error instanceof Error ? error.message : String(error));
      void refreshLeader();
    } finally {
      setSubmittingKey(null);
    }
  }, [freeText, refreshLeader, selections, submittingKey]);

  if (items.length === 0) return null;

  return (
    <section
      className={className}
      data-testid="child-pending-questions-bar"
      aria-label={t("leader.childPendingQuestionsTitle", { count: items.length })}
    >
      <div className="flex max-h-[42vh] flex-col gap-2 overflow-y-auto rounded-xl border border-border-secondary bg-background-secondary-default p-2.5">
        <div className="flex items-center justify-between gap-2">
          <h3 className="text-caption-1-medium text-text-primary">
            {t("leader.childPendingQuestionsTitle", { count: items.length })}
          </h3>
        </div>
        {errorText && (
          <p role="alert" className="text-caption-1-regular text-text-error">
            {errorText}
          </p>
        )}
        <div className="flex flex-col gap-2">
          {items.map((item) => {
            const itemKey = `${item.branch.id}:${item.question.requestId}`;
            const expanded = expandedKey === itemKey;
            const busy = submittingKey === itemKey;
            const firstPrompt = item.specs[0]?.question || t("leader.childPendingQuestionFallback");
            const picked = selections[itemKey] ?? {};
            const typed = freeText[itemKey] ?? {};
            const canSubmit = !item.question.isApproval && item.specs.length > 0 && item.specs.every((spec) => {
              const custom = (typed[spec.question] ?? "").trim();
              const val = custom || picked[spec.question];
              return Array.isArray(val) ? val.length > 0 : Boolean(val);
            });

            return (
              <div
                key={itemKey}
                data-testid="child-pending-question-item"
                className="flex flex-col gap-1.5 rounded-lg border border-border-tertiary bg-background-primary-default p-2 text-caption-1-regular text-text-secondary"
              >
                <div className="flex flex-wrap items-center justify-between gap-2">
                  <div className="min-w-0 flex-1">
                    <span className="font-medium text-text-primary">{item.lineage.join(" › ")}</span>
                    <span className="ml-1.5 text-text-tertiary">
                      · {item.question.isApproval ? t("leader.childApprovalBadge") : t("leader.childQuestionBadge")}
                    </span>
                    <p className="mt-0.5 truncate text-text-secondary">{firstPrompt}</p>
                  </div>
                  <div className="flex shrink-0 items-center gap-1">
                    {!item.question.isApproval && item.specs.length > 0 && (
                      <Button
                        size="xs"
                        onClick={() => setExpandedKey(expanded ? null : itemKey)}
                        disabled={busy}
                      >
                        {expanded ? t("leader.childQuestionCollapse") : t("leader.childQuestionAnswerInline")}
                      </Button>
                    )}
                    {item.branch.sessionId && (
                      <Button size="xs" color="secondary" onClick={() => openChild(item.branch)}>
                        {item.question.isApproval ? t("leader.childOpenForApproval") : t("leader.childOpenChat")}
                      </Button>
                    )}
                  </div>
                </div>
                {expanded && !item.question.isApproval && (
                  <div className="mt-1 flex flex-col gap-2 border-t border-border-tertiary pt-2">
                    {item.specs.map((spec) => {
                      const val = picked[spec.question];
                      const custom = typed[spec.question] ?? "";
                      return (
                        <div key={spec.question} className="flex flex-col gap-1">
                          <p className="text-caption-1-medium text-text-primary [overflow-wrap:anywhere]">{spec.question}</p>
                          {spec.options.length > 0 && (
                            <div className="flex flex-wrap gap-1">
                              {spec.options.map((opt) => {
                                const selected = spec.multiSelect
                                  ? Array.isArray(val) && val.includes(opt.label)
                                  : val === opt.label;
                                return (
                                  <button
                                    key={opt.label}
                                    type="button"
                                    disabled={busy}
                                    aria-pressed={selected}
                                    onClick={() => toggleOption(itemKey, spec.question, opt.label, Boolean(spec.multiSelect))}
                                    className={`rounded-md border px-2 py-1 text-left text-caption-1-regular transition-colors duration-150 focus-visible:outline-none focus-visible:ring-2 focus-visible:ring-border-focus-ring disabled:cursor-not-allowed disabled:opacity-50 motion-reduce:transition-none ${
                                      selected
                                        ? "border-border-focus-ring bg-background-secondary-default text-text-primary font-medium"
                                        : "border-border-secondary bg-transparent text-text-secondary hover:bg-background-secondary-default"
                                    }`}
                                  >
                                    {opt.label}
                                  </button>
                                );
                              })}
                            </div>
                          )}
                          {spec.allowOther !== false && (
                            <input
                              type="text"
                              value={custom}
                              disabled={busy}
                              placeholder={t("leader.childQuestionCustomPlaceholder")}
                              onChange={(e) => {
                                const next = e.target.value;
                                setFreeText((prev) => ({ ...prev, [itemKey]: { ...(prev[itemKey] ?? {}), [spec.question]: next } }));
                                if (next.trim()) {
                                  setSelections((prev) => ({ ...prev, [itemKey]: { ...(prev[itemKey] ?? {}), [spec.question]: "" } }));
                                }
                              }}
                              className="w-full rounded-md border border-border-secondary bg-background-secondary-default px-2 py-1 text-caption-1-regular text-text-primary outline-none focus:border-border-focus-ring disabled:cursor-not-allowed disabled:opacity-50"
                            />
                          )}
                        </div>
                      );
                    })}
                    <div className="flex items-center justify-end gap-1.5 pt-1">
                      <Button size="xs" color="secondary" disabled={busy} onClick={() => void submitAnswer(item, itemKey, true)}>
                        {t("leader.childQuestionDismiss")}
                      </Button>
                      <Button size="xs" disabled={busy || !canSubmit} onClick={() => void submitAnswer(item, itemKey, false)}>
                        {t("leader.childQuestionSubmit")}
                      </Button>
                    </div>
                  </div>
                )}
              </div>
            );
          })}
        </div>
      </div>
    </section>
  );
}
