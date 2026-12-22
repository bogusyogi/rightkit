// The per-message menu: which actions a folder offers and what each does. Items carry ids and state;
// the host words them and picks their icons.
import { emailDomain } from "../lib/imageTrust.js";
import { useThreadView } from "../hooks/useThreadView.js";
import { useImageTrust } from "../hooks/useImageTrust.js";
import { useAppStore } from "../store/index.js";
import type { ThreadMessage } from "../lib/ipc.js";
import { actionScope, SNOOZE_PRESETS, type SnoozePreset } from "../lib/folderActions.js";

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

export type { SnoozePreset };

export interface MessageMenuItem {
  id: MessageMenuId;
  /** Unique within the menu. */
  key: string;
  /** The rule or mark is already set, so the action clears it. */
  on?: boolean;
  /** The sender's domain, on the domain items. */
  domain?: string;
  preset?: SnoozePreset;
  run: () => void;
}

export function useMessageMenu(m: ThreadMessage) {
  const actOnOpen = useAppStore((s) => s.actOnOpen);
  const openReply = useAppStore((s) => s.openReply);
  const folder = useAppStore((s) => s.folder);
  const query = useAppStore((s) => s.query);
  const searchHere = useAppStore((s) => s.searchHere);
  const activeLabel = useAppStore((s) => s.activeLabel);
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
  const scope = actionScope(folder, query, searchHere, activeLabel);
  const isDraft = scope === "drafts";
  const isSent = scope === "sent";
  const isTrash = scope === "trash";
  const isSpam = scope === "spam";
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
  // Nothing to offer in Trash: it is already there, and permanent delete is not available.
  if (!isTrash) add("trash", () => actOnOpen("trash"));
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
  if (scope === "snoozed") add("unsnooze", () => unsnoozeOpen());

  return { items, close: () => setMoreOpenIdx(null) };
}
