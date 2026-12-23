// The open thread: find, snooze picker, subject, chips, unsubscribe, notices and the message order.
// The host draws every part and each message with useReaderMessage.
import { useAppStore } from "../store/index.js";
import { useThreadView } from "../hooks/useThreadView.js";
import { useReaderFindProvider } from "../hooks/useReaderFindProvider.js";
import { unsubUrl, labelChip } from "../lib/mail.js";
import { openExternal } from "../lib/ipc.js";
import { mailLabels } from "../lib/host.js";

/** Null while no thread is open. */
export function useReaderView() {
  const findOpen = useAppStore((s) => s.findOpen);
  const setFindOpen = useAppStore((s) => s.setFindOpen);
  const { findProvider, registerFind } = useReaderFindProvider(findOpen);
  const { snoozeOpen, openDraftForEdit } = useThreadView();
  const aiSummary = useAppStore((s) => s.aiSummary);
  const customSnoozeAt = useAppStore((s) => s.customSnoozeAt);
  const customSnoozeOpen = useAppStore((s) => s.customSnoozeOpen);
  const folder = useAppStore((s) => s.folder);
  const labels = useAppStore((s) => s.labels);
  const openLabels = useAppStore((s) => s.openLabels);
  const openThread = useAppStore((s) => s.openThread);
  const setAiSummary = useAppStore((s) => s.setAiSummary);
  const setCustomSnoozeAt = useAppStore((s) => s.setCustomSnoozeAt);
  const setCustomSnoozeOpen = useAppStore((s) => s.setCustomSnoozeOpen);
  const setErr = useAppStore((s) => s.setErr);
  const threadMsgs = useAppStore((s) => s.threadMsgs);
  const trustReport = useAppStore((s) => s.trustReport);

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
    if (!customSnoozeAt) {
      setErr(mailLabels().snoozeNeedsTime);
      return;
    }
    const ts = new Date(customSnoozeAt).getTime();
    if (Number.isNaN(ts)) {
      setErr(mailLabels().snoozeInvalidTime);
      return;
    }
    if (ts <= Date.now()) {
      setErr(mailLabels().snoozeNeedsFutureTime);
      return;
    }
    snoozeOpen(ts);
    setCustomSnoozeOpen(false);
  }

  return {
    subject: openThread.subject,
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
    draft:
      folder === "drafts" && threadMsgs.length > 0
        ? { edit: () => openDraftForEdit(threadMsgs[threadMsgs.length - 1]) }
        : null,
    loading: threadMsgs.length === 0,
    // Newest first. `index` is the original position: expand, details and menu state are keyed by it.
    messages: [...threadMsgs.keys()].reverse().map((index) => ({
      key: `${openThread.account_id}:${openThread.thread_id}:${threadMsgs[index].message_id}`,
      index,
      message: threadMsgs[index],
    })),
  };
}
