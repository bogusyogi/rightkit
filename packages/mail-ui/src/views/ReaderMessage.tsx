// A single message in the reader — collapsed preview or expanded card with head,
// sender card, details, per-message actions, body (sandboxed iframe), translation
// panel, Meet banner, and attachments. The behaviour is useReaderMessage; it takes
// the message, its thread index, and the find-bar callback (owned by ReaderView,
// which hosts the FindBar).
import { type ComponentProps, type CSSProperties, useRef } from "react";
import { Button, IconButton, Popover } from "@rightkit/react-shell/react";
import Icon from "../components/Icons.js";
import { EmailFrame } from "../components/EmailFrame.js";
import { AttachmentPreviewModal } from "../components/AttachmentPreviewModal.js";
import { trackerNoteFor } from "../lib/imageTrust.js";
import type { ThreadMessage } from "../lib/ipc.js";
import { useReaderMessage } from "../models/useReaderMessage.js";
import { ReaderMoreMenu } from "./ReaderMoreMenu.js";

type EmailFrameProps = ComponentProps<typeof EmailFrame>;

type Props = {
  m: ThreadMessage;
  i: number;
  registerFind: EmailFrameProps["registerFind"];
};

const COLLAPSIBLE_HEAD_STYLE: CSSProperties = { cursor: "pointer" };

export function ReaderMessage({ m, i, registerFind }: Props) {
  const msg = useReaderMessage(m, i);
  const moreBtnRef = useRef<HTMLButtonElement>(null);
  const detailsBtnRef = useRef<HTMLButtonElement>(null);

  if (!msg.open) {
    return (
      <Button variant="ghost"
        type="button"
        className={`msg collapsed ${msg.unread ? "unread" : ""}`}
        onClick={msg.toggle}
      >
        <span
          className="msg-avatar"
          style={{ background: msg.avatar.color }}
        >
          {msg.avatar.initial}
        </span>
        <span className="msg-from">{m.from_name}</span>
        <span className="msg-collapsed-preview">{msg.preview}</span>
        <span className="msg-time">{msg.time}</span>
      </Button>
    );
  }

  const { badge, recipient, translation, meeting, details } = msg;
  const sender = msg.senderCard.shown;
  const trackerNote = trackerNoteFor(msg.blockedTrackers > 0, msg.blockedTrackers);
  return (
    <div className="msg">
      <div
        className="msg-head"
        style={msg.collapsible ? COLLAPSIBLE_HEAD_STYLE : undefined}
        onClick={(e) => msg.onHeadClick(e, ".sender-card,.msg-details")}
      >
        <div className="msg-sender-wrap">
          <span
            className="msg-avatar msg-avatar-btn"
            style={{ background: msg.avatar.color }}
            role="button"
            tabIndex={0}
            title="Contact info"
            onClick={msg.senderCard.toggle}
          >
            {msg.avatar.initial}
          </span>
          {sender && (
            <div className="sender-card">
              {sender.loading ? (
                <span className="hint">Looking up…</span>
              ) : sender.card ? (
                <>
                  {sender.card.photo_url ? (
                    <img
                      className="sender-card-photo"
                      src={sender.card.photo_url}
                      alt=""
                    />
                  ) : (
                    <span
                      className="sender-card-photo sender-card-initial"
                      style={{ background: sender.color }}
                    >
                      {sender.initial}
                    </span>
                  )}
                  <div className="sender-card-meta">
                    <span className="sender-card-name">
                      {sender.card.display_name || m.from_name || m.from_addr}
                    </span>
                    <span className="sender-card-email">
                      {sender.card.email || m.from_addr}
                    </span>
                    {sender.card.org_title && (
                      <span className="sender-card-org">{sender.card.org_title}</span>
                    )}
                  </div>
                </>
              ) : (
                <span className="hint">No saved contact for this sender.</span>
              )}
            </div>
          )}
        </div>
        <div className="msg-meta">
          <span className="msg-line1">
            <span className="msg-from">{m.from_name}</span>
            <span className="msg-addr">&lt;{m.from_addr}&gt;</span>
            {badge ? (
              <span className={`auth-badge ${badge.level}`} title={badge.title}>
                {badge.label}
              </span>
            ) : null}
          </span>
          <div className="msg-details-wrap">
            <Button variant="ghost"
              ref={detailsBtnRef}
              className="msg-to msg-details-toggle"
              onClick={details.toggle}
              title="Message details"
            >
              {!recipient
                ? "Details"
                : recipient.kind === "me"
                  ? "to me"
                  : recipient.kind === "me-and-others"
                    ? "to me, others"
                    : `to ${recipient.to}`}{" "}
              <span className="caret">{details.open ? "▴" : "▾"}</span>
            </Button>
            {details.open && detailsBtnRef.current && (
              // Portal events bubble through the React tree; keep them off .msg-head.
              <span style={{ display: "contents" }} onClick={(e) => e.stopPropagation()}>
                <Popover
                  anchor={detailsBtnRef.current}
                  onClose={details.toggle}
                  label="Message details"
                  width={420}
                  className="msg-details"
                >
                  <div>
                    <span className="md-label">From:</span> {m.from_name} &lt;{m.from_addr}&gt;
                  </div>
                  {msg.mailedBy && (
                    <div>
                      <span className="md-label">Mailed-by:</span> {msg.mailedBy}
                    </div>
                  )}
                  {m.to_addrs && (
                    <div>
                      <span className="md-label">To:</span> {m.to_addrs}
                    </div>
                  )}
                  {m.cc_addrs && (
                    <div>
                      <span className="md-label">Cc:</span> {m.cc_addrs}
                    </div>
                  )}
                  {m.reply_to && (
                    <div>
                      <span className="md-label">Reply-To:</span> {m.reply_to}
                    </div>
                  )}
                  <div>
                    <span className="md-label">Date:</span>{" "}
                    {msg.date}
                  </div>
                  {m.auth && (
                    <div>
                      <span className="md-label">Authentication:</span> SPF {m.auth.spf} · DKIM{" "}
                      {m.auth.dkim} · DMARC {m.auth.dmarc}
                    </div>
                  )}
                </Popover>
              </span>
            )}
          </div>
        </div>
        <div className="msg-head-actions">
          <span className="msg-time" title={msg.date}>
            {msg.time}
          </span>
          {msg.collapsible && (
            <IconButton label="Collapse" onClick={msg.toggle}>
              ▴
            </IconButton>
          )}
          <IconButton
            label={msg.starred ? "Unstar" : "Star"} pressed={msg.starred}
            onClick={msg.toggleStar}
          >
            <Icon name="star" size={16} filled={msg.starred} />
          </IconButton>
          <IconButton label="Reply" onClick={msg.reply}>
            <Icon name="reply" size={16} />
          </IconButton>
          <IconButton label="Forward" onClick={msg.forward}>
            <Icon name="forward" size={16} />
          </IconButton>
          <IconButton label="Print" onClick={msg.print}>
            <Icon name="print" size={16} />
          </IconButton>
          <div className="more-wrap">
            <IconButton
              ref={moreBtnRef}
              label="More"
              onClick={msg.menu.toggle}
            >
              <Icon name="more" size={16} />
            </IconButton>
            {msg.menu.open && moreBtnRef.current && <ReaderMoreMenu m={m} anchor={moreBtnRef.current} />}
          </div>
        </div>
      </div>
      {translation && (
        <div className="translated-panel">
          <div className="translated-head">
            <span>
              Translated
              {translation.source
                ? ` from ${translation.source.toUpperCase()}`
                : ""}
            </span>
            <Button variant="ghost" size="sm" onClick={translation.dismiss}>
              Show original
            </Button>
          </div>
          <div className="translated-body">{translation.text}</div>
        </div>
      )}
      {meeting && (
        <div className="meet-banner">
          <Icon name="video" size={16} />
          <span>Google Meet</span>
          <Button
            variant="primary" size="sm"
            onClick={meeting.join}
          >
            Join
          </Button>
        </div>
      )}
      {msg.html ? (
        <EmailFrame
          html={msg.html.html}
          title={`message-${i}`}
          loadImages={msg.html.loadImages}
          findId={msg.html.findId}
          registerFind={registerFind}
        />
      ) : (
        <div className="msg-body">{msg.text}</div>
      )}
      {trackerNote && (
        <div className="tracker-note">
          <Icon name="lock" size={13} />
          <span>{trackerNote}</span>
        </div>
      )}
      {msg.attachments.length > 0 && (
        <div className="att-strip">
          {msg.attachments.map((a) => (
            <span className="att-group" key={a.id}>
              <Button variant="ghost"
                className="att-chip"
                title={`Preview ${a.filename}`}
                onClick={a.preview}
              >
                <Icon name="folder" size={14} />
                <span className="att-name">{a.filename}</span>
              </Button>
              <IconButton label={`Download ${a.filename}`}
                className="att-chip att-chip-icon"
                title={`Download ${a.filename}`}
                aria-label={`Download ${a.filename}`}
                onClick={a.download}
              >
                <Icon name="download" size={14} />
              </IconButton>
              <IconButton label={`Save ${a.filename} to Drive`}
                className="att-chip att-chip-icon"
                title={`Save ${a.filename} to Drive`}
                aria-label={`Save ${a.filename} to Drive`}
                onClick={a.saveToDrive}
              >
                <Icon name="drive" size={14} />
              </IconButton>
            </span>
          ))}
        </div>
      )}
      {msg.attachmentPreview && (
        <AttachmentPreviewModal
          preview={msg.attachmentPreview.attachment}
          onClose={msg.attachmentPreview.close}
          onDownload={msg.attachmentPreview.download}
        />
      )}
    </div>
  );
}
