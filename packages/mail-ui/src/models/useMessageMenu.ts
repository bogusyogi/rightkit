// The per-message menu: which actions a folder offers and what each does. Items carry ids and state;
// the host words them and picks their icons.
import { emailDomain } from "../lib/imageTrust.js";
import { useThreadView } from "../hooks/useThreadView.js";
import { useImageTrust } from "../hooks/useImageTrust.js";
import { useAppStore } from "../store/index.js";
import type { ThreadMessage } from "../lib/ipc.js";

export type MessageMenuId =
  | "reply-all"
  | "unread"
  | "spam"
  | "block"
  | "filter"
  | "sender-show"
  | "sender-block"
  | "domain-show"
  | "domain-block"
  | "translate"
  | "summarize"
  | "trash"
  | "print"
  | "original"
  | "eml"
  | "important"
  | "tasks"
  | "event"
  | "snooze"
  | "snooze-custom"
  | "unsnooze";

export type SnoozePreset = "hour" | "tomorrow" | "next-week";

export interface MessageMenuItem {
  id: MessageMenuId;
  /** Unique within the menu. */
  key: string;
  /** The rule or mark is already set, so the action clears it. */
  on?: boolean;
  /** The sender's domain, on the domain items. */
  domain?: string;
  /** Delete removes for good (Trash). */
  permanent?: boolean;
  preset?: SnoozePreset;
  run: () => void;
}

// Epoch-ms factories, evaluated at click time.
const morningIn = (days: number) => () => {
  const d = new Date();
  d.setDate(d.getDate() + days);
  d.setHours(8, 0, 0, 0);
  return d.getTime();
};
const SNOOZE_PRESETS: { key: string; preset: SnoozePreset; at: () => number }[] = [
  { key: "snooze-1 hour", preset: "hour", at: () => Date.now() + 3600_000 },
  { key: "snooze-tomorrow", preset: "tomorrow", at: morningIn(1) },
  { key: "snooze-next week", preset: "next-week", at: morningIn(7) },
];

export function useMessageMenu(m: ThreadMessage) {
  const actOnOpen = useAppStore((s) => s.actOnOpen);
  const openReply = useAppStore((s) => s.openReply);
  const folder = useAppStore((s) => s.folder);
  const openLabels = useAppStore((s) => s.openLabels);
  const showPro = useAppStore((s) => s.showPro);
  const senderImageTrust = useAppStore((s) => s.senderImageTrust);
  const domainImageTrust = useAppStore((s) => s.domainImageTrust);
  const setMoreOpenIdx = useAppStore((s) => s.setMoreOpenIdx);
  const setCustomSnoozeOpen = useAppStore((s) => s.setCustomSnoozeOpen);
  const {
    blockSenderOf,
    filterLikeThis,
    showOriginal,
    downloadEmlOf,
    toggleImportant,
    summarizeThread,
    translateMessage,
    snoozeOpen,
    unsnoozeOpen,
    addOpenToTasks,
    createEventFromMsg,
  } = useThreadView();
  const { setSenderImageRule, setDomainImageRule } = useImageTrust();

  const senderKey = m.from_addr.trim().toLowerCase();
  const senderDomain = emailDomain(m.from_addr);
  const senderRule = senderImageTrust[m.from_addr] ?? senderImageTrust[senderKey];
  const domainRule = senderDomain ? domainImageTrust[senderDomain] : undefined;

  // The toolbar above hides the wrong actions per folder; this per-message menu needs the same gates.
  const isDraft = folder === "drafts";
  const isSent = folder === "sent";
  const isTrash = folder === "trash";
  const isSpam = folder === "spam";
  const incoming = !isDraft && !isSent && !isTrash && !isSpam;
  // Trash keeps "mark unread": restoring should not lose unread state.
  const showMarkUnread = !isDraft && !isSent && !isSpam;
  // Image rules are per sender: not on Sent (your own address) or Spam.
  const showImageRules = !isSent && !isSpam;

  const items: MessageMenuItem[] = [];
  const add = (id: MessageMenuId, run: () => void, extra: Partial<MessageMenuItem> = {}) =>
    items.push({ id, key: id, run, ...extra });

  add("reply-all", () => openReply(m, true));
  if (showMarkUnread) add("unread", () => actOnOpen("unread"));
  if (incoming) {
    add("spam", () => actOnOpen("spam"));
    add("block", () => blockSenderOf(m.from_addr));
    add("filter", () => filterLikeThis(m.from_addr));
  }
  if (showImageRules) {
    add("sender-show", () => setSenderImageRule(m.from_addr, senderRule === "show" ? null : "show"), { on: senderRule === "show" });
    add("sender-block", () => setSenderImageRule(m.from_addr, senderRule === "block" ? null : "block"), { on: senderRule === "block" });
    if (senderDomain) {
      add("domain-show", () => setDomainImageRule(m.from_addr, domainRule === "show" ? null : "show"), { on: domainRule === "show", domain: senderDomain });
      add("domain-block", () => setDomainImageRule(m.from_addr, domainRule === "block" ? null : "block"), { on: domainRule === "block", domain: senderDomain });
    }
  }
  if (showPro) {
    add("translate", () => translateMessage(m));
    add("summarize", () => summarizeThread());
  }
  add("trash", () => actOnOpen("trash"), { permanent: isTrash });
  add("print", () => window.print());
  add("original", () => showOriginal(m));
  add("eml", () => downloadEmlOf(m));
  if (incoming) add("important", () => toggleImportant(), { on: openLabels.includes("IMPORTANT") });
  add("tasks", () => addOpenToTasks(m));
  add("event", () => createEventFromMsg(m));
  if (incoming) {
    for (const p of SNOOZE_PRESETS) add("snooze", () => snoozeOpen(p.at()), { key: p.key, preset: p.preset });
    add("snooze-custom", () => setCustomSnoozeOpen(true));
  }
  if (folder === "snoozed") add("unsnooze", () => unsnoozeOpen());

  return { items, close: () => setMoreOpenIdx(null) };
}
