// The open thread: find, snooze picker, subject, chips, unsubscribe, notices and the message order.
// The host draws every part and each message with useReaderMessage.
import { useEffect, useState, type RefObject } from "react";
import { useAppStore } from "../store/index.js";
import { useThreadView } from "../hooks/useThreadView.js";
import { useReaderFindProvider } from "../hooks/useReaderFindProvider.js";
import { unsubUrl, labelChip } from "../lib/mail.js";
import { openExternal } from "../lib/ipc.js";
import { parseSnoozeTime } from "../lib/folderActions.js";
import { snoozeProblem } from "./useBulkLabels.js";

/** A long thread shows its newest messages; earlier ones are asked for this many at a time. */
const MESSAGE_PAGE = 50;

/**
 * Oldest first, open the conversation at its first open message: scroll to the open message that
 * follows a collapsed one. `selectors` name the host's message rows: `item` matches a row, `open`
 * matches the open row. Call it with the result of useReaderView, which may be null.
 */
export function useOpenMessageScroll(
  rootRef: RefObject<HTMLElement | null>,
  reader: { threadKey: string; oldestFirst: boolean; loading: boolean } | null,
  selectors: { item: string; open: string },
) {
  const scrollKey = reader?.oldestFirst && !reader.loading ? reader.threadKey : null;
  useEffect(() => {
    if (!scrollKey) return;
    const open = rootRef.current?.querySelector(selectors.open);
    if (open?.previousElementSibling?.matches(selectors.item)) open.scrollIntoView({ block: "start" });
  }, [scrollKey]);
}

/** Null while no thread is open. */
export function useReaderView() {
  const findOpen = useAppStore((s) => s.findOpen);
  const setFindOpen = useAppStore((s) => s.setFindOpen);
  const { findProvider, registerFind } = useReaderFindProvider(findOpen);
  const { snoozeOpen, openDraftForEdit } = useThreadView();
  const aiSummary = useAppStore((s) => s.aiSummary);
  const customSnoozeAt = useAppStore((s) => s.customSnoozeAt);
  const customSnoozeOpen = useAppStore((s) => s.customSnoozeOpen);
  const labels = useAppStore((s) => s.labels);
  const openLabels = useAppStore((s) => s.openLabels);
  const openThread = useAppStore((s) => s.openThread);
  const setAiSummary = useAppStore((s) => s.setAiSummary);
  const setCustomSnoozeAt = useAppStore((s) => s.setCustomSnoozeAt);
  const setCustomSnoozeOpen = useAppStore((s) => s.setCustomSnoozeOpen);
  const setErr = useAppStore((s) => s.setErr);
  const threadMsgs = useAppStore((s) => s.threadMsgs);
  const trustReport = useAppStore((s) => s.trustReport);
  const oldestFirst = useAppStore((s) => s.oldestFirst);
  const openReply = useAppStore((s) => s.openReply);
  const openForward = useAppStore((s) => s.openForward);
  const [revealed, setRevealed] = useState({ thread: "", count: 0 });

  if (!openThread) return null;

  const unsubLink = threadMsgs.map((m) => unsubUrl(m.list_unsubscribe)).find(Boolean) ?? null;

  // Custom Label_NN ids resolve to their names through the catalog; an unresolved id is hidden.
  function chipText(l: string): string | null {
    if (/^Label_\d+$/.test(l)) {
      const n = labels.find((x) => x.id === l)?.name ?? l;
      return n === l ? null : n;
    }
    return labelChip(l);
  }

  function submitSnooze() {
    const time = parseSnoozeTime(customSnoozeAt);
    if ("problem" in time) {
      setErr(snoozeProblem(time.problem));
      return;
    }
    snoozeOpen(time.at);
    setCustomSnoozeOpen(false);
  }

  const threadKey = `${openThread.account_id}:${openThread.thread_id}`;
  const extra = revealed.thread === threadKey ? revealed.count : 0;
  // The drawn range reaches back to the first unread message: opening marks the whole thread read.
  const firstUnread = threadMsgs.findIndex((m) => m.unread);
  const newest = threadMsgs.length - MESSAGE_PAGE;
  const hidden = Math.max(0, (firstUnread < 0 ? newest : Math.min(newest, firstUnread)) - extra);
  const shown = [...threadMsgs.keys()].slice(hidden);
  if (!oldestFirst) shown.reverse();

  // Answer the latest message that is not an unsent draft; openReply picks the recipients.
  const latest = [...threadMsgs].reverse().find((m) => !m.draft);
  // The banner follows the message, whatever view the thread was opened from.
  const last = threadMsgs[threadMsgs.length - 1];
  const draftMsg = [...threadMsgs].reverse().find((m) => m.draft) ?? null;

  return {
    subject: openThread.subject,
    threadKey,
    oldestFirst,
    find: {
      open: findOpen,
      /** Pass to useFindBar. */
      provider: findProvider,
      /** Pass to each message's email frame. */
      register: registerFind,
      close: () => setFindOpen(false),
    },
    snooze: {
      open: customSnoozeOpen,
      /** The value of a datetime-local field. */
      value: customSnoozeAt,
      setValue: setCustomSnoozeAt,
      submit: submitSnooze,
      cancel: () => setCustomSnoozeOpen(false),
    },
    chips: openLabels.flatMap((id) => {
      const text = chipText(id);
      return text ? [{ id, text }] : [];
    }),
    unsubscribe: unsubLink
      ? { url: unsubLink, run: () => openExternal(unsubLink).catch((e) => setErr(String(e))) }
      : null,
    trust:
      trustReport && trustReport.level !== "info"
        ? { level: trustReport.level, findings: trustReport.findings.filter((f) => f.level !== "info") }
        : null,
    aiSummary: aiSummary ? { text: aiSummary, dismiss: () => setAiSummary(null) } : null,
    draft: draftMsg ? { edit: () => openDraftForEdit(draftMsg) } : null,
    loading: threadMsgs.length === 0,
    // In reading order. `index` is the original position: expand, details and menu state are keyed by it.
    messages: shown.map((index) => ({
      key: `${threadKey}:${threadMsgs[index].message_id}`,
      index,
      message: threadMsgs[index],
    })),
    /** Older messages not drawn yet; null when all are. */
    earlier: hidden
      ? { count: hidden, show: () => setRevealed({ thread: threadKey, count: extra + MESSAGE_PAGE }) }
      : null,
    /** For the end of the conversation; null while loading and when it ends in a draft. */
    respond:
      !last?.draft && latest
        ? {
            reply: () => openReply(latest, false),
            replyAll: () => openReply(latest, true),
            forward: () => openForward(latest),
          }
        : null,
  };
}
