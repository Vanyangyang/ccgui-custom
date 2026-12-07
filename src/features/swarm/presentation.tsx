import CheckCircle2 from "lucide-react/dist/esm/icons/check-circle-2";
import Eye from "lucide-react/dist/esm/icons/eye";
import { BreathingDot } from "@/features/chat/components/RunStatusStrip";
import type { SwarmMemberSnapshot, SwarmPost, SwarmSnapshot } from "@/lib/ipc";

export type SwarmMemberStateLabelKey =
  | "working"
  | "done"
  | "standby"
  | "waiting"
  | "stopped"
  | "killed";

export type SwarmMemberUnreadTone = "none" | "muted" | "warning";

export interface SwarmMemberUnreadInfo {
  count: number;
  readToSeq: number;
  tone: SwarmMemberUnreadTone;
}

/**
 * Resolve the semantic status label key for a swarm member so icon and text
 * never contradict each other (e.g. a completed worker shows "done" rather than
 * a checkmark next to "waiting", and auxiliary roles like monitor show "standby").
 */
export function getMemberStateLabelKey(
  member: Pick<SwarmMemberSnapshot, "state" | "isDone" | "isAuxiliaryRole">,
): SwarmMemberStateLabelKey {
  if (member.state === "working") return "working";
  if (member.state === "killed") return "killed";
  if (member.state === "stopped") return "stopped";
  if (member.isDone) return "done";
  if (member.isAuxiliaryRole) return "standby";
  return "waiting";
}

/**
 * Unified status icon shared between SwarmOverview chips and the Roster pane.
 * Auxiliary roles (monitor / narrator) use a neutral Eye icon while standing by
 * so they do not visually read as pending/warning tasks alongside completed work.
 */
export function SwarmMemberStatusIcon({
  member,
  size = "md",
}: {
  member: Pick<SwarmMemberSnapshot, "state" | "isDone" | "isAuxiliaryRole"> | undefined;
  size?: "sm" | "md";
}) {
  const iconSize = size === "sm" ? "size-3" : "size-3.5";
  const dotBoxSize = size === "sm" ? "size-2" : "size-2.5";

  if (!member) {
    return (
      <span
        aria-hidden
        data-member-indicator="unknown"
        className={`inline-flex ${dotBoxSize} shrink-0 items-center justify-center`}
      >
        <span className="size-1.5 rounded-full bg-text-tertiary" />
      </span>
    );
  }
  if (member.state === "working") {
    return <BreathingDot active={true} />;
  }
  if (member.isDone) {
    return (
      <CheckCircle2
        aria-hidden
        data-member-indicator="done"
        className={`${iconSize} shrink-0 text-[var(--color-status-unseen)]`}
      />
    );
  }
  if (member.state === "killed" || member.state === "stopped") {
    return (
      <span
        aria-hidden
        data-member-indicator={member.state}
        className={`inline-flex ${dotBoxSize} shrink-0 items-center justify-center`}
      >
        <span className="size-1.5 rounded-sm bg-text-tertiary/60" />
      </span>
    );
  }
  if (member.isAuxiliaryRole) {
    return (
      <Eye
        aria-hidden
        data-member-indicator="auxiliary"
        className={`${iconSize} shrink-0 text-foreground-icon-tertiary`}
      />
    );
  }
  return (
    <span
      aria-hidden
      data-member-indicator="waiting"
      className={`inline-flex ${dotBoxSize} shrink-0 items-center justify-center`}
    >
      <span className="size-1.5 rounded-full bg-amber-500/80" />
    </span>
  );
}

function postDirectlyAddressesMember(
  post: Pick<SwarmPost, "mentions">,
  member: Pick<SwarmMemberSnapshot, "name">,
): boolean {
  const memberLower = member.name.toLowerCase();
  return post.mentions.some((mention) => mention.toLowerCase() === memberLower);
}

function postBroadcastsToMember(
  post: Pick<SwarmPost, "mentions">,
  member: Pick<SwarmMemberSnapshot, "channels">,
): boolean {
  const memberChannels = new Set(member.channels.map((ch) => ch.toLowerCase()));
  return post.mentions.some((mention) => {
    const lower = mention.toLowerCase();
    if (lower === "all") return true;
    if (lower.startsWith("#")) {
      return memberChannels.has(lower.slice(1));
    }
    return false;
  });
}

/**
 * Compute meaningful unread state for a swarm member.
 *
 * - Reports actual lagging post count (with `readToSeq` for tooltips) instead of
 *   inverting "read to #N" as "unread to #N".
 * - Strictly distinguishes direct point-to-point `@member` mentions from
 *   broadcast mentions (`@all`, `@#channel`):
 *   - Direct `@member` mentions always surface as `warning` (e.g. rework asks
 *     or unconsumed reports to `@coordinator`).
 *   - Once the entire swarm is done, broadcast and ambient posts stay silent so
 *     closing announcements (`@all [done]`, `@#channel`) never break done-state
 *     noise suppression.
 *   - While the swarm is active, broadcast mentions warn unfinished regular
 *     workers, downgrade to `muted` for already-`[done]` members (unless the
 *     broadcast itself is a `[done]` notice), and stay silent for auxiliary
 *     roles unless directly addressed.
 */
export function getMemberUnreadInfo(
  member: SwarmMemberSnapshot,
  snapshot: SwarmSnapshot,
): SwarmMemberUnreadInfo {
  const latestSeq = snapshot.summary.latestSeq;
  if (
    latestSeq === 0 ||
    member.killed ||
    member.state === "stopped" ||
    member.lastReadSeq >= latestSeq
  ) {
    return { count: 0, readToSeq: member.lastReadSeq, tone: "none" };
  }

  const unreadPosts = snapshot.posts.filter(
    (p) => p.seq > member.lastReadSeq && p.agent.toLowerCase() !== member.name.toLowerCase(),
  );
  const gapBeyondWindow =
    snapshot.postsTruncated &&
    snapshot.posts.length > 0 &&
    snapshot.posts[0].seq > member.lastReadSeq;
  const count = gapBeyondWindow
    ? Math.max(0, latestSeq - member.lastReadSeq)
    : unreadPosts.length;

  if (count === 0) {
    return { count: 0, readToSeq: member.lastReadSeq, tone: "none" };
  }

  const hasDirectMention = unreadPosts.some((p) => postDirectlyAddressesMember(p, member));
  if (hasDirectMention) {
    return { count, readToSeq: member.lastReadSeq, tone: "warning" };
  }

  // Whole swarm is complete: never let broadcasts or ambient posts break noise suppression.
  if (snapshot.summary.isDone) {
    return { count: 0, readToSeq: member.lastReadSeq, tone: "none" };
  }

  // Auxiliary roles (monitor / narrator) only alert on direct point-to-point mentions.
  if (member.isAuxiliaryRole) {
    return { count: 0, readToSeq: member.lastReadSeq, tone: "none" };
  }

  const hasActionableBroadcast = unreadPosts.some(
    (p) => !p.isDone && postBroadcastsToMember(p, member),
  );

  if (member.isDone) {
    // Already-finished worker during an active swarm: never escalate broadcasts to warning.
    return hasActionableBroadcast
      ? { count, readToSeq: member.lastReadSeq, tone: "muted" }
      : { count: 0, readToSeq: member.lastReadSeq, tone: "none" };
  }

  if (hasActionableBroadcast) {
    return { count, readToSeq: member.lastReadSeq, tone: "warning" };
  }
  return { count, readToSeq: member.lastReadSeq, tone: "muted" };
}

const LEADING_MENTION_RE = /^@#?[A-Za-z0-9_-]+(?:\s+|[:：,，]\s*|$)/;
const LEADING_DONE_TAG_RE = /^\[done\](?:\s+|[:：-]\s*|$)/i;
const LEADING_STALL_TAG_RE = /^\[stall\](?:\s+|[:：-]\s*|$)/i;

/**
 * Strip leading `@mentions` and `[done]`/`[stall]` tags that are already
 * rendered as dedicated badges/chips on the feed card so the 2-line preview
 * focuses on actual body content. Falls back to raw text if stripping leaves
 * nothing behind.
 */
export function formatSwarmPostPreview(
  post: Pick<SwarmPost, "text" | "mentions" | "isDone" | "isStall">,
): string {
  const rawLines = post.text
    .split(/\r?\n/)
    .map((line) => line.trim())
    .filter(Boolean);
  if (rawLines.length === 0) return "";

  let first = rawLines[0];
  if (post.mentions.length > 0) {
    while (LEADING_MENTION_RE.test(first)) {
      first = first.replace(LEADING_MENTION_RE, "").trimStart();
    }
  }
  if (post.isDone) {
    first = first.replace(LEADING_DONE_TAG_RE, "").trimStart();
  }
  if (post.isStall) {
    first = first.replace(LEADING_STALL_TAG_RE, "").trimStart();
  }

  const cleanedLines = first ? [first, ...rawLines.slice(1)] : rawLines.slice(1);
  const chosen = cleanedLines.length > 0 ? cleanedLines : rawLines;
  return chosen.slice(0, 2).join(" ");
}

/**
 * Visibility policy for the Swarm pill inside `RunStatusStrip` (Option A):
 * - Always surface while the swarm is active, stalled, unfinished, or tied to
 *   the current turn's tracked native swarm task (just finished in this turn).
 * - For historical completed idle swarms, avoid expanding an otherwise empty
 *   `RunStatusStrip` row above the composer; still ride along quietly when the
 *   strip already renders other pills (todos / subagents / edited files).
 */
export function shouldShowSwarmStatusPill({
  swarmSnapshot,
  hasCurrentTurnSwarmTask,
  hasOtherStripItems,
}: {
  swarmSnapshot: SwarmSnapshot | null;
  hasCurrentTurnSwarmTask: boolean;
  hasOtherStripItems: boolean;
}): boolean {
  if (!swarmSnapshot) return false;
  const needsAttention =
    swarmSnapshot.summary.isActive ||
    swarmSnapshot.summary.stalled ||
    !swarmSnapshot.summary.isDone ||
    hasCurrentTurnSwarmTask;
  return needsAttention || hasOtherStripItems;
}
