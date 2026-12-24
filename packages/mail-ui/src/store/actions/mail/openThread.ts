import { imageBase } from "../../../lib/imageTrust.js";
import {
  getThread,
  inlineImageRefs,
  listAttachments,
  markThreadRead,
  threadLabels,
  trustCheck,
  unreadCounts,
  type ThreadMessage,
  type TrustLevel,
  type TrustReport,
  type Thread,
} from "../../../lib/ipc.js";
import type { StoreGet } from "../../mk.js";

const TRUST_RANK: Record<TrustLevel, number> = { info: 0, warn: 1, danger: 2 };

/** The trust check of the newest message of every other sender, as one report: a later message in a
 *  known conversation is checked like the first. Null when nothing could be checked. */
async function trustOfSenders(msgs: ThreadMessage[], accountId: string): Promise<TrustReport | null> {
  const newest = new Map<string, ThreadMessage>();
  for (const m of msgs) {
    if (!m.draft && m.from_addr.toLowerCase() !== accountId.toLowerCase()) newest.set(m.from_addr.toLowerCase(), m);
  }
  const reports = await Promise.all(
    [...newest.values()].map((m) => trustCheck(m.from_addr, m.from_name, m.reply_to, m.body).catch(() => null)),
  );
  const found = reports.filter((r) => r !== null);
  if (found.length === 0) return null;
  return {
    level: found.reduce<TrustLevel>((worst, r) => (TRUST_RANK[r.level] > TRUST_RANK[worst] ? r.level : worst), "info"),
    findings: found.flatMap((r) => r.findings),
  };
}

export async function openThreadAction(get: StoreGet, t: Thread) {
  const s = get();
  const isCurrentThread = () => {
    const current = get().openThread;
    return (
      current?.account_id === t.account_id &&
      current?.thread_id === t.thread_id
    );
  };
  void s.loadSendAs(t.account_id);
  s.setShowImages(null);
  s.setMoreOpenIdx(null);
  s.setLabelPickerOpen(false);
  s.setMsgAttach({});
  s.setInlineMap({});
  s.setRemoteImgMap({});
  s.setThreadMsgs([]);
  s.setExpandedMsgs(new Set());
  s.setDetailMsgs(new Set());
  s.setOpenLabels([]);
  s.setOpenStarred(false);
  s.setCustomSnoozeOpen(false);
  s.setAiSummary(null);
  s.setTrustReport(null);
  s.setOpenThread({
    account_id: t.account_id,
    thread_id: t.thread_id,
    subject: t.subject,
  });
  try {
    const msgs = await getThread(t.account_id, t.thread_id);
    if (!isCurrentThread()) return;
    s.setThreadMsgs(msgs);
    const unreadIdx = msgs.flatMap((m, i) => (m.unread ? [i] : []));
    s.setExpandedMsgs(
      new Set(
        s.expandAll
          ? msgs.map((_, i) => i)
          : unreadIdx.length
            ? unreadIdx
            : msgs.length
              ? [msgs.length - 1]
              : [],
      ),
    );
    msgs
      .filter((m) => m.is_html && m.body.includes("cid:"))
      .forEach((m) => {
        inlineImageRefs(t.account_id, m.message_id)
          .then((refs) => {
            if (!isCurrentThread()) return;
            if (refs.length === 0) return;
            const map: Record<string, string> = {};
            for (const r of refs) {
              map[r.cid] = r.hash
                ? `${imageBase()}${r.hash}`
                : `data:${r.mime_type};base64,${r.data_b64}`;
            }
            s.setInlineMap((prev) => ({ ...prev, [m.message_id]: map }));
          })
          .catch(() => {});
      });
    void trustOfSenders(msgs, t.account_id).then((report) => {
      if (report && isCurrentThread()) s.setTrustReport(report);
    });
    msgs
      .filter((m) => m.has_attachments)
      .forEach((m) => {
        listAttachments(t.account_id, m.message_id)
          .then((atts) => {
            if (isCurrentThread()) {
              s.setMsgAttach((prev) => ({ ...prev, [m.message_id]: atts }));
            }
          })
          .catch(() => {});
      });
  } catch (e) {
    if (!isCurrentThread()) return;
    s.setErr(String(e));
  }
  threadLabels(t.account_id, t.thread_id)
    .then((ls) => {
      if (!isCurrentThread()) return;
      s.setOpenLabels(ls);
      s.setOpenStarred(ls.includes("STARRED"));
    })
    .catch(() => {
      if (!isCurrentThread()) return;
      s.setOpenLabels([]);
      s.setOpenStarred(false);
    });
  if (t.unread) {
    const same = (x: Thread) =>
      x.account_id === t.account_id && x.thread_id === t.thread_id;
    s.setThreads((prev) =>
      prev.map((x) => (same(x) ? { ...x, unread: false } : x)),
    );
    s.setResults((prev) =>
      prev.map((x) => (same(x) ? { ...x, unread: false } : x)),
    );
    markThreadRead(t.account_id, t.thread_id)
      .then(() =>
        unreadCounts()
          .then(s.setCounts)
          .catch(() => {}),
      )
      .catch(() => {});
  }
}
