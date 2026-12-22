// Pure logic for the agent approval card: the queue of pending approvals, the
// countdown, and the default wording with the choice of its lines. No React, no IPC.

import type {
  ApprovalDecision,
  ApprovalKind,
  ApprovalThread,
  PendingApproval,
} from "@rightkit/mail-ui/lib/ipc/agentApprovals";
import { visibleText } from "@rightkit/mail-ui/lib/visibleText";
import { hostAppName } from "../../appName.js";

export const APPROVAL_TIMEOUT_MS = 15 * 60 * 1000;

export interface QueueState {
  /** Oldest first. The card shows items[0]. */
  items: PendingApproval[];
}

export type QueueAction =
  | { type: "replace"; items: PendingApproval[] }
  | { type: "decided"; id: string }
  | { type: "expire"; now: number };

export const emptyQueue: QueueState = { items: [] };

function sorted(items: PendingApproval[]): PendingApproval[] {
  const seen = new Set<string>();
  const unique = items.filter((a) => {
    if (seen.has(a.id)) return false;
    seen.add(a.id);
    return true;
  });
  return unique.sort(
    (a, b) => a.created_at - b.created_at || a.id.localeCompare(b.id),
  );
}

/** `replace` is the authoritative list from the app; the others only remove. */
export function queueReducer(state: QueueState, action: QueueAction): QueueState {
  switch (action.type) {
    case "replace":
      return { items: sorted(action.items) };
    case "decided":
      return { items: state.items.filter((a) => a.id !== action.id) };
    case "expire":
      return {
        items: state.items.filter((a) => !isExpired(a.expires_at, action.now)),
      };
  }
}

/** The app treats the exact expiry moment as expired. */
export function isExpired(expiresAt: number, now: number): boolean {
  return now >= expiresAt;
}

export { formatCountdown, secondsLeft } from "@rightkit/platform-ui/countdown";

/** The words for one decision. `reasons` is keyed by the app's reason code. */
export interface ApprovalOutcomeLabels {
  done: string;
  inProgress: string;
  expired: string;
  /** Any failure whose reason has no entry in `reasons`. */
  failed: string;
  reasons: Readonly<Record<string, string>>;
}

/** Every line the approval model chooses or composes. Override any entry with the app's own words. */
export interface ApprovalLabels {
  /** Heading of the request, and the text of its Approve button. */
  action: Record<ApprovalKind, string>;
  request: Record<ApprovalKind, string>;
  nothingUnlessApproved: Record<ApprovalKind, string>;
  notice: Record<ApprovalKind, string | null>;
  loading: Record<ApprovalKind, string>;
  denyAriaLabel: Record<ApprovalKind, (agent: string) => string>;
  approveAriaLabel: Record<ApprovalKind, (account: string) => string>;
  outcome: Record<ApprovalKind, ApprovalOutcomeLabels>;
  /** A kind this package does not know. Such a request can be denied, never approved. */
  unknown: {
    action: string;
    request: string;
    nothingUnlessApproved: string;
    denyAriaLabel: (agent: string) => string;
    approveAriaLabel: string;
    /** Shown when the request expired. */
    expired: string;
    /** Shown when its decision came back as anything but a denial. */
    failed: string;
  };
  queuePosition(position: number, total: number): string;
  unnamedAgent: string;
  unnamedAttachment: string;
  unknownType: string;
  attachmentLine(name: string, type: string, size: string): string;
  noSubject: string;
  unknownSender: string;
}

export const FORWARD_NOTICE =
  "This forwards an existing message, including its attachments, to the recipients above.";
export const ATTACH_NOTICE =
  "This copies the file into the agent's folder so it can attach it to a draft. The agent can then read its contents.";
export const DELETE_NOTICE =
  "This moves the conversation to Trash. You can restore it from Trash for 30 days.";

/** The wording of the packaged card. The product name is read when a line is used, not at import. */
export const defaultApprovalLabels: ApprovalLabels = {
  action: { send: "Send", forward: "Forward", delete: "Move to Trash", attach: "Attach file" },
  request: {
    send: "wants to send a message",
    forward: "wants to forward a message",
    delete: "wants to move a conversation to Trash",
    attach: "wants to attach a file from this computer",
  },
  nothingUnlessApproved: {
    send: "Nothing is sent unless you approve.",
    forward: "Nothing is forwarded unless you approve.",
    delete: "Nothing is moved to Trash unless you approve.",
    attach: "The file is not read unless you approve.",
  },
  notice: {
    send: null,
    forward: FORWARD_NOTICE,
    delete: DELETE_NOTICE,
    attach: ATTACH_NOTICE,
  },
  loading: {
    send: "Loading the draft from Gmail...",
    forward: "Loading the draft from Gmail...",
    delete: "Loading the conversation...",
    attach: "Reading the file's size...",
  },
  denyAriaLabel: {
    send: (agent) => `Deny: do not send this message from ${agent}`,
    forward: (agent) => `Deny: do not forward this message for ${agent}`,
    delete: (agent) => `Deny: do not move this conversation to Trash for ${agent}`,
    attach: (agent) => `Deny: do not let ${agent} attach this file`,
  },
  approveAriaLabel: {
    send: (account) => `Approve and send this message from ${account}`,
    forward: (account) => `Approve and forward this message from ${account}`,
    delete: (account) => `Approve and move this conversation in ${account} to Trash`,
    attach: (account) => `Approve and attach this file for ${account}`,
  },
  outcome: {
    send: {
      done: "The message was sent.",
      inProgress: "The send is still in progress.",
      expired: "This request expired. Nothing was sent.",
      failed: "The draft could not be read from Gmail. Nothing was sent.",
      reasons: {
        draft_changed: "The draft changed after you opened this request. Nothing was sent.",
        get unknown_outcome() {
          return `${hostAppName()} could not confirm the send. Check the Sent folder in Gmail before trying again.`;
        },
        no_credentials: "This account is not signed in. Nothing was sent.",
        not_permitted: "This agent is no longer allowed to send. Nothing was sent.",
      },
    },
    forward: {
      done: "The message was forwarded.",
      inProgress: "The forward is still in progress.",
      expired: "This request expired. Nothing was forwarded.",
      failed: "The draft could not be read from Gmail. Nothing was forwarded.",
      reasons: {
        draft_changed: "The forward changed after you opened this request. Nothing was forwarded.",
        get unknown_outcome() {
          return `${hostAppName()} could not confirm the forward. Check the Sent folder in Gmail before trying again.`;
        },
        no_credentials: "This account is not signed in. Nothing was forwarded.",
        not_permitted: "This agent is no longer allowed to forward. Nothing was forwarded.",
      },
    },
    delete: {
      done: "The conversation was moved to Trash.",
      inProgress: "The move to Trash is still in progress.",
      expired: "This request expired. Nothing was moved to Trash.",
      failed: "The conversation could not be moved to Trash. Nothing was moved.",
      reasons: {
        get unknown_outcome() {
          return `${hostAppName()} could not confirm the move to Trash. Check Trash in Gmail before trying again.`;
        },
        no_credentials: "This account is not signed in. Nothing was moved to Trash.",
        not_permitted: "This agent is no longer allowed to delete. Nothing was moved to Trash.",
        get thread_missing() {
          return `The conversation is no longer in ${hostAppName()}. Nothing was moved to Trash.`;
        },
        draft_changed: "This conversation changed after you opened this request. Nothing was moved.",
      },
    },
    attach: {
      done: "The file was copied to the agent's folder.",
      inProgress: "The attach is still in progress.",
      expired: "This request expired. The file was not read.",
      failed: "The file could not be read or copied. It was not attached.",
      reasons: {
        file_changed: "The file changed after you opened this request. It was not attached.",
        file_missing: "The file no longer exists. It was not attached.",
        file_too_large: "The file is too large to attach. It was not attached.",
        type_blocked: "That file type cannot be attached. It was not attached.",
        not_permitted: "This agent is no longer allowed to attach files. Nothing was read.",
      },
    },
  },
  unknown: {
    action: "Unknown request",
    request: "made a request that cannot be described",
    nothingUnlessApproved: "It cannot be approved here.",
    denyAriaLabel: (agent) => `Deny this unknown request from ${agent}`,
    approveAriaLabel: "This unknown request cannot be approved",
    expired: "This request expired.",
    failed: "This unknown request could not be completed.",
  },
  queuePosition: (position, total) => (total > 1 ? `${position} of ${total}` : ""),
  unnamedAgent: "An agent",
  unnamedAttachment: "unnamed",
  unknownType: "unknown type",
  attachmentLine: (name, type, size) => `${name} (${type}, ${size})`,
  noSubject: "(no subject)",
  unknownSender: "(unknown sender)",
};

/** The defaults with the app's words over them. An entry left undefined keeps its default. */
export function approvalLabels(overrides?: Partial<ApprovalLabels>): ApprovalLabels {
  const given = Object.entries(overrides ?? {}).filter(([, value]) => value !== undefined);
  return { ...defaultApprovalLabels, ...(Object.fromEntries(given) as Partial<ApprovalLabels>) };
}

/** Null for a kind this package does not know: it gets the `unknown` words and no approval. */
export function approvalKind(kind: ApprovalKind): ApprovalKind | null {
  return kind === "send" || kind === "forward" || kind === "delete" || kind === "attach" ? kind : null;
}

/** The status that means the approved action was carried out. */
const CARRIED_OUT: Record<ApprovalKind, ApprovalDecision["status"]> = {
  send: "sent",
  forward: "sent",
  delete: "trashed",
  attach: "attached",
};

/** What to tell the user after a decision, in the given words. Null: nothing to say. */
export function approvalOutcome(
  d: ApprovalDecision,
  kind: ApprovalKind,
  labels: ApprovalLabels = defaultApprovalLabels,
): string | null {
  const known = approvalKind(kind);
  if (!known) {
    if (d.status !== "denied") return labels.unknown.failed;
    return d.reason === "timeout" ? labels.unknown.expired : null;
  }
  const words = labels.outcome[known];
  if (d.status === CARRIED_OUT[known]) return words.done;
  if (d.status === "approved") return words.inProgress;
  if (d.status === "denied") return d.reason === "timeout" ? words.expired : null;
  return d.reason && Object.hasOwn(words.reasons, d.reason) ? words.reasons[d.reason] : words.failed;
}

/** The conversation of a delete request as it may be drawn: hidden characters made visible. */
export function approvalThreadModel(thread: ApprovalThread, labels: ApprovalLabels = defaultApprovalLabels) {
  const newest = new Date(thread.date);
  return {
    subject: visibleText(thread.subject) || labels.noSubject,
    from: visibleText(thread.sender) || labels.unknownSender,
    /** Epoch milliseconds of the newest message. */
    sentAt: thread.date,
    /** Empty when the app sent no usable date. */
    date: Number.isNaN(newest.getTime()) ? "" : newest.toLocaleString(),
    messageCount: thread.message_count,
  };
}

/** "1 of 3" when several are waiting; empty for a single one. */
export function queuePosition(count: number): string {
  return defaultApprovalLabels.queuePosition(1, count);
}

/** Heading of the card, and the text of its Approve button. Distinct per kind. */
export function kindHeading(kind: ApprovalKind): string {
  const known = approvalKind(kind);
  return known ? defaultApprovalLabels.action[known] : defaultApprovalLabels.unknown.action;
}

/** The Approve button names the action it carries out. */
export function approveLabel(kind: ApprovalKind): string {
  return kindHeading(kind);
}

/** What the agent is asking, after its name: "wants to forward a message". */
export function requestSentence(kind: ApprovalKind): string {
  const known = approvalKind(kind);
  return known ? defaultApprovalLabels.request[known] : defaultApprovalLabels.unknown.request;
}

/** "Nothing is forwarded unless you approve." */
export function nothingUnlessApproved(kind: ApprovalKind): string {
  const known = approvalKind(kind);
  return known ? defaultApprovalLabels.nothingUnlessApproved[known] : defaultApprovalLabels.unknown.nothingUnlessApproved;
}

/** The distinct line a kind shows on its card. Null: none (a plain send). */
export function kindNotice(kind: ApprovalKind): string | null {
  const known = approvalKind(kind);
  return known ? defaultApprovalLabels.notice[known] : null;
}

/** Spoken text for the Deny and Approve buttons. */
export function denyAriaLabel(kind: ApprovalKind, agent: string): string {
  const known = approvalKind(kind);
  return (known ? defaultApprovalLabels.denyAriaLabel[known] : defaultApprovalLabels.unknown.denyAriaLabel)(agent);
}

export function approveAriaLabel(kind: ApprovalKind, account: string): string {
  const known = approvalKind(kind);
  return known
    ? defaultApprovalLabels.approveAriaLabel[known](account)
    : defaultApprovalLabels.unknown.approveAriaLabel;
}

/** What to tell the user after a decision. Null: nothing to say. */
export function decisionMessage(
  d: ApprovalDecision,
  kind: ApprovalKind = "send",
): string | null {
  return approvalOutcome(d, kind);
}
