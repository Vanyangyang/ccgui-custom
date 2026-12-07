import i18n from "@/lib/i18n";
import {
  archivedGroupBranches,
  leaderGroupBranches,
  leaderGroupRoot,
  sameIdentity,
  type LeaderBranch,
  type LeaderIdentity,
  type LeaderSnapshot,
} from "@/features/leader/types";

export interface HandoffChildrenDigest {
  heading: string;
  block: string;
  context: string;
  total: number;
  included: number;
  omitted: number;
  attention: number;
  omittedAttention: number;
}

export type HandoffChildRelation = "descendant" | "sibling";

export interface HandoffChildCandidate {
  branch: LeaderBranch;
  relation: HandoffChildRelation;
  defaultSelected: boolean;
}

export interface HandoffChildrenDiscovery {
  candidates: HandoffChildCandidate[];
  defaultSelectedIds: string[];
  initialDigest: HandoffChildrenDigest;
}

const length = (text: string) => Array.from(text).length;
const quote = (text: string) => text.split("\n").map((line) => `> ${line}`).join("\n");
export const isHandoffChildAttention = (branch: LeaderBranch) => branch.expired || branch.state !== "completed";
const needsAttention = isHandoffChildAttention;
const omittedText = () => i18n.t("chat.handoffChildrenExcerptOmitted");
// Preserve unusual identifiers losslessly without letting their newlines create
// Markdown structures inside the quoted digest.
const identifier = (value: string) => /[\r\n]/u.test(value) ? JSON.stringify(value) : value;

function metadata(branch: LeaderBranch): string {
  const state = branch.state === "completed"
    ? i18n.t("chat.handoffChildrenCompleted")
    : branch.state === "waiting"
      ? i18n.t("chat.handoffChildrenWaiting")
      : i18n.t(`leader.state.${branch.state}`);
  // This block can be copied straight into a continuing model's draft. Only
  // host routing metadata belongs here; reports return through the native ledger.
  const parts = [identifier(branch.id), state];
  if (branch.expired) parts.push(i18n.t("chat.handoffChildrenExpired"));
  if (branch.state === "running" || branch.state === "starting") parts.push(i18n.t("chat.handoffChildrenPartial"));
  // Identifiers are never truncated: a reference too large for the budget
  // causes this whole task to be omitted during selection.
  parts.push(branch.sessionId
    ? `${identifier(branch.engine)}/${identifier(branch.sessionId)}`
    : i18n.t("chat.handoffChildrenBranch", { id: identifier(branch.id) }));
  return parts.join(" | ");
}

function minimum(branch: LeaderBranch): string {
  return `${metadata(branch)}\n${omittedText()}`;
}

const sortForDigest = (branches: readonly LeaderBranch[]): LeaderBranch[] =>
  [...branches].sort((a, b) =>
    Number(needsAttention(b)) - Number(needsAttention(a))
    || b.updatedAt - a.updatedAt || (a.id < b.id ? -1 : a.id > b.id ? 1 : 0));

function renderDigestFromSorted(
  branches: readonly LeaderBranch[],
  observedAt: number,
): { digest: HandoffChildrenDigest; selectedIds: string[] } {
  const heading = i18n.t("chat.handoffChildrenHeading");
  const total = branches.length;
  const attention = branches.filter(needsAttention).length;
  const empty = { heading, block: "", context: "", total, included: 0, omitted: 0, attention, omittedAttention: 0 };
  if (!total) return { digest: empty, selectedIds: [] };
  const asOf = i18n.t("chat.handoffChildrenAsOf", { time: new Date(observedAt).toISOString() });
  const control = i18n.t("chat.handoffChildrenControl");
  const omission = (count: number, pending: number) =>
    i18n.t("chat.handoffChildrenOmitted", { count, attention: pending });
  // Reserve the largest possible count footer before selecting the shared set.
  const overhead = length(`${heading}\n\n${quote(asOf)}\n${quote(control)}\n${quote(omission(total, attention))}`);
  const selected: LeaderBranch[] = [];
  let occupied = overhead;
  for (const branch of branches) {
    const cost = length(quote(minimum(branch))) + 1;
    if (selected.length < 12 && occupied + cost <= 2400) {
      selected.push(branch);
      occupied += cost;
    }
  }
  const omitted = total - selected.length;
  const omittedAttention = attention - selected.filter(needsAttention).length;
  function render(): string {
    const items = selected.map(minimum);
    const body = [asOf, ...items, ...(omitted ? [omission(omitted, omittedAttention)] : []), control];
    return `${heading}\n\n${body.map(quote).join("\n")}`;
  }
  return {
    digest: {
      heading,
      block: render(),
      context: render(),
      total,
      included: selected.length,
      omitted,
      attention,
      omittedAttention,
    },
    selectedIds: selected.map((branch) => branch.id),
  };
}

function hiddenArchivedBranchIds(snapshot: LeaderSnapshot, source: LeaderIdentity): Set<string> {
  const hidden = new Set<string>();
  for (const group of snapshot.archivedGroups ?? []) {
    if (sameIdentity(group.root, source) || group.members.some((member) => sameIdentity(member, source))) continue;
    for (const branch of archivedGroupBranches(snapshot, group)) hidden.add(branch.id);
  }
  return hidden;
}

export function buildHandoffChildren(snapshot: LeaderSnapshot, source: LeaderIdentity, observedAt: number): HandoffChildrenDigest {
  const hidden = hiddenArchivedBranchIds(snapshot, source);
  const branches = sortForDigest(leaderGroupBranches(snapshot, source).filter((branch) => !hidden.has(branch.id)));
  return renderDigestFromSorted(branches, observedAt).digest;
}

export function discoverHandoffChildren(
  snapshot: LeaderSnapshot,
  source: LeaderIdentity,
  observedAt: number,
): HandoffChildrenDiscovery {
  const hidden = hiddenArchivedBranchIds(snapshot, source);
  const descendants = sortForDigest(leaderGroupBranches(snapshot, source).filter((branch) => !hidden.has(branch.id)));
  const { digest: initialDigest, selectedIds: defaultSelectedIds } = renderDigestFromSorted(descendants, observedAt);
  const defaultSet = new Set(defaultSelectedIds);
  const descendantIdSet = new Set(descendants.map((branch) => branch.id));

  const root = leaderGroupRoot(snapshot, source);
  const siblings = sameIdentity(root, source)
    ? []
    : sortForDigest(
        leaderGroupBranches(snapshot, root).filter(
          (branch) =>
            !hidden.has(branch.id) &&
            !descendantIdSet.has(branch.id) &&
            !(
              branch.sessionId !== null &&
              sameIdentity({ engine: branch.engine, sessionId: branch.sessionId, workspacePath: branch.workspacePath }, source)
            ),
        ),
      );

  const candidates: HandoffChildCandidate[] = [
    ...descendants.map((branch) => ({
      branch,
      relation: "descendant" as const,
      defaultSelected: defaultSet.has(branch.id),
    })),
    ...siblings.map((branch) => ({
      branch,
      relation: "sibling" as const,
      defaultSelected: false,
    })),
  ];

  return { candidates, defaultSelectedIds, initialDigest };
}

export function buildHandoffChildrenForSelection(
  candidates: readonly HandoffChildCandidate[],
  selectedIds: readonly string[],
  observedAt: number,
): HandoffChildrenDigest {
  const selectedSet = new Set(selectedIds);
  const chosen = sortForDigest(
    candidates.filter((candidate) => selectedSet.has(candidate.branch.id)).map((candidate) => candidate.branch),
  );
  return renderDigestFromSorted(chosen, observedAt).digest;
}
