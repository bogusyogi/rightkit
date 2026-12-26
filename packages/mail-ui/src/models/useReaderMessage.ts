// One message in the reader: collapsed or open, sender, details, actions, body, translation, meeting
// link, blocked trackers and attachments. The host draws it; the body still goes in EmailFrame.
import { useMemo, useState, type MouseEvent } from "react";
import { authBadge } from "../lib/auth.js";
import { recipientEntries } from "../lib/composeSession.js";
import { emailDomain, imagesShownFor, trackerNoteFor } from "../lib/imageTrust.js";
import { relativeTimeFrom } from "@rightkit/platform-ui";
import { colorFor, initialOf, findMeetLink } from "../lib/mail.js";
import { htmlToText, rewriteCids, rewriteRemoteImgs } from "../lib/html.js";
import { mailLabels } from "../lib/host.js";
import { useThreadView } from "../hooks/useThreadView.js";
import { openExternal, previewAttachment, type AttachmentMeta, type ThreadMessage } from "../lib/ipc.js";
import { useAppStore } from "../store/index.js";
import type { AttachmentPreviewPayload } from "./useAttachmentPreview.js";

/** `index` is the message's position in the thread, oldest first. */
export function useReaderMessage(m: ThreadMessage, index: number) {
  const expandedMsgs = useAppStore((s) => s.expandedMsgs);
  const threadMsgs = useAppStore((s) => s.threadMsgs);
  const openThread = useAppStore((s) => s.openThread);
  const senderCard = useAppStore((s) => s.senderCard);
  const detailMsgs = useAppStore((s) => s.detailMsgs);
  const moreOpenIdx = useAppStore((s) => s.moreOpenIdx);
  const setMoreOpenIdx = useAppStore((s) => s.setMoreOpenIdx);
  const openStarred = useAppStore((s) => s.openStarred);
  const translated = useAppStore((s) => s.translated);
  const showImages = useAppStore((s) => imagesShownFor(s, m.from_addr));
  const inlineMap = useAppStore((s) => s.inlineMap);
  const remoteImgMap = useAppStore((s) => s.remoteImgMap);
  const remoteImgBlockedCount = useAppStore((s) => s.remoteImgBlockedCount);
  const msgAttach = useAppStore((s) => s.msgAttach);
  const setErr = useAppStore((s) => s.setErr);
  const openReply = useAppStore((s) => s.openReply);
  const openForward = useAppStore((s) => s.openForward);
  const toggleStar = useAppStore((s) => s.toggleStar);
  const { toggleExpand, toggleDetails, openSenderCard, downloadAtt, saveAttToDrive, clearTranslation } =
    useThreadView();
  const [attachmentPreview, setAttachmentPreview] = useState<
    (AttachmentPreviewPayload & { attachment: AttachmentMeta }) | null
  >(null);

  function openAttachmentPreview(a: AttachmentMeta) {
    if (!openThread) return;
    previewAttachment(openThread.account_id, m.message_id, a.attachment_id, a.filename, a.mime_type)
      .then((preview) =>
        setAttachmentPreview({
          filename: preview.filename,
          mimeType: preview.mime_type,
          dataB64: preview.data_b64,
          attachment: a,
        }),
      )
      .catch((e) => setErr(String(e)));
  }

  function recipient(): { kind: "me" | "me-and-others" | "to"; to: string } | null {
    const to = (m.to_addrs || "").trim();
    if (!to) return null;
    const acct = openThread?.account_id ?? "";
    if (acct && to.toLowerCase().includes(acct.toLowerCase())) {
      return { kind: recipientEntries(to).length > 1 ? "me-and-others" : "me", to };
    }
    return { kind: "to", to };
  }

  const open = expandedMsgs.has(index);
  const collapsible = threadMsgs.length > 1;
  const translation = translated[m.message_id];
  const meetUrl = open ? findMeetLink(m.body) : null;
  // Parsing a body is costly in a long thread: redo it only when what it is made from changes.
  const preview = useMemo(
    () => (open ? "" : (m.is_html ? htmlToText(m.body) : m.body).replace(/\s+/g, " ").trim().slice(0, 140)),
    [open, m.is_html, m.body],
  );
  const inline = inlineMap[m.message_id];
  const remote = showImages ? remoteImgMap[m.message_id] : undefined;
  const bodyHtml = useMemo(
    () => (open && m.is_html ? rewriteRemoteImgs(rewriteCids(m.body, inline), remote) : null),
    [open, m.is_html, m.body, inline, remote],
  );
  const blockedTrackers = showImages ? (remoteImgBlockedCount[m.message_id] ?? 0) : 0;
  return {
    open,
    collapsible,
    unread: m.unread,
    /** The collapsed row's first words; empty while open. */
    preview,
    toggle: () => toggleExpand(index),
    /** For the open message's header: collapses, unless the click was on a control or on `exempt`. */
    onHeadClick(e: MouseEvent, exempt?: string) {
      if (!collapsible) return;
      const controls = ["button,[role=button],a,input,select", exempt].filter(Boolean).join(",");
      if ((e.target as HTMLElement).closest(controls)) return;
      toggleExpand(index);
    },
    time: relativeTimeFrom(m.internal_date),
    date: new Date(m.internal_date).toLocaleString(),
    avatar: {
      initial: initialOf(m.from_name || m.from_addr),
      color: colorFor(m.from_addr || m.from_name),
    },
    badge: authBadge(m.auth),
    /** The sender's SPF, DKIM and DMARC results as one line; null when the message carries none. */
    authLine: m.auth ? mailLabels().authTitle(m.auth.spf, m.auth.dkim, m.auth.dmarc) : null,
    /** The sender's name, else the address: what the avatar's label names. */
    senderName: m.from_name || m.from_addr,
    recipient: recipient(),
    mailedBy: emailDomain(m.from_addr),
    details: { open: detailMsgs.has(index), toggle: () => toggleDetails(index) },
    senderCard: {
      /** Set while this sender's card is asked for. */
      shown:
        senderCard && senderCard.email === m.from_addr
          ? {
              loading: senderCard.loading,
              card: senderCard.card,
              initial: initialOf(senderCard.card?.display_name || m.from_addr),
              color: colorFor(m.from_addr),
              /** The card's name, else the message's sender name, else its address. */
              name: senderCard.card?.display_name || m.from_name || m.from_addr,
              /** The card's address, else the message's. */
              email: senderCard.card?.email || m.from_addr,
            }
          : null,
      toggle: () => openSenderCard(m.from_addr),
    },
    starred: openStarred,
    toggleStar,
    reply: () => openReply(m, false),
    forward: () => openForward(m),
    print: () => window.print(),
    menu: {
      open: moreOpenIdx === index,
      toggle: () => setMoreOpenIdx(moreOpenIdx === index ? null : index),
    },
    translation: translation
      ? {
          text: translation.text,
          source: translation.source,
          /** The source language's code in capitals, as the panel names it; null when unknown. */
          sourceCode: translation.source ? translation.source.toUpperCase() : null,
          dismiss: () => clearTranslation(m.message_id),
        }
      : null,
    meeting: meetUrl ? { url: meetUrl, join: () => openExternal(meetUrl).catch((e) => setErr(String(e))) } : null,
    /** HTML bodies go to EmailFrame with these props; text bodies are plain text. */
    html:
      bodyHtml !== null
        ? {
            html: bodyHtml,
            loadImages: showImages,
            findId: m.message_id,
          }
        : null,
    text: m.is_html ? null : m.body,
    /** The text the find bar searches: the plain body while the message is open, else null. */
    findText: open ? (m.is_html ? null : m.body) : null,
    /** Remote images the tracker blocklist stopped; 0 while images are hidden. */
    blockedTrackers,
    /** "N trackers blocked" while images are shown and some were stopped; null otherwise. */
    trackerNote: trackerNoteFor(blockedTrackers > 0, blockedTrackers),
    attachments: (msgAttach[m.message_id] ?? []).map((a) => ({
      id: a.attachment_id,
      filename: a.filename,
      mimeType: a.mime_type,
      preview: () => openAttachmentPreview(a),
      download: () => downloadAtt(m.message_id, a),
      saveToDrive: () => saveAttToDrive(m.message_id, a),
    })),
    attachmentPreview: attachmentPreview && {
      attachment: attachmentPreview,
      close: () => setAttachmentPreview(null),
      download: () => downloadAtt(m.message_id, attachmentPreview.attachment),
    },
  };
}
