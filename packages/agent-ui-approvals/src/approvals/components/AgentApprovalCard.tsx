// Approval card: an agent asked to send a drafted message, forward an existing
// one, or move a conversation to Trash. Nothing happens until the user clicks
// Approve here, every time. Everything shown is plain text read from Gmail (a
// move to Trash: from the local database) when the card opened (agent- and
// sender-written text is never rendered as HTML and links are not activated).
// Focus starts on Deny and Enter does not approve; only a click or Enter on the
// focused Approve button does. The heading and the Approve button name the
// action: Send, Forward, Move to Trash or Attach file. An attach card shows the
// exact path and the size in bytes; the file is read only after Approve.
// The behaviour is useApprovalCardModel; this file is its packaged markup.

import { useId } from "react";
import type { ReactNode } from "react";
import type { PendingApproval } from "@rightkit/mail-ui/lib/ipc/agentApprovals";
import { Button, ModalShell } from "@rightkit/react-shell/react";
import type { QueueAction } from "../lib/approvalQueue.js";
import { useApprovalCardModel } from "../hooks/useApprovalCardModel.js";
import { AgentApprovalThread } from "./AgentApprovalThread.js";

type Props = {
  queue: PendingApproval[];
  now: number;
  refresh: () => Promise<void>;
  dispatch: (a: QueueAction) => void;
};

const RECIPIENT_LABELS = { to: "To", cc: "Cc", bcc: "Bcc" } as const;

function Recipients({ label, list }: { label: string; list: string[] }) {
  if (list.length === 0) return null;
  return (
    <div style={{ marginTop: 4 }}>
      <strong>{label}</strong>
      <ul
        aria-label={`${label} recipients`}
        style={{ margin: 0, paddingLeft: 18, overflowWrap: "anywhere" }}
      >
        {list.map((r, i) => (
          <li key={`${i}-${r}`}>{r}</li>
        ))}
      </ul>
    </div>
  );
}

export function AgentApprovalCard(props: Props) {
  const model = useApprovalCardModel(props.queue[0]?.id, { approvals: props });
  const titleId = useId();
  const timerId = useId();
  const { result, request } = model;

  const shell = (children: ReactNode) => (
    <ModalShell
      key={model.dialogKey}
      label="Agent request"
      role="alertdialog"
      width={560}
      autoFocus={false}
      dismissOnBackdrop={false}
      labelledBy={titleId}
      describedBy={timerId}
      overlayStyle={{ zIndex: 200 }}
      onClose={model.onEscape}
    >
      <div
        onKeyDown={model.onKeyDown}
        style={{ maxHeight: "85vh", display: "flex", flexDirection: "column" }}
      >
        {children}
      </div>
    </ModalShell>
  );

  if (result) {
    return shell(
      <>
        <h3 id={titleId}>Agent request</h3>
        <p id={timerId} role="status">
          {result.message}
        </p>
        <div className="rk-modal__actions">
          <Button ref={model.okRef} type="button" variant="primary" onClick={result.dismiss}>
            OK
          </Button>
        </div>
      </>,
    );
  }

  if (!request) return null;
  const { content } = request;
  const noticeLine = request.notice && (
    <p role="note" style={{ margin: "10px 0 0" }}>
      <strong>{request.notice}</strong>
    </p>
  );
  const boxStyle = {
    marginTop: 8,
    padding: 10,
    maxHeight: 260,
    overflow: "auto",
    whiteSpace: "pre-wrap",
    overflowWrap: "anywhere",
    border: "1px solid var(--line)",
    borderRadius: 8,
    font: "inherit",
  } as const;
  return shell(
    <>
      <h3 id={titleId}>
        {request.action}: {request.agentName}{" "}
        {request.requestSentence}
        {request.position && (
          <span className="hint" style={{ marginLeft: 8 }}>
            {request.position}
          </span>
        )}
      </h3>
      <p id={timerId} role="timer" style={{ margin: "0 0 8px" }}>
        Expires in {request.countdown}. {request.nothingUnlessApproved}
      </p>
      <div style={{ overflowY: "auto", minHeight: 0 }}>
        <div>
          <strong>From account:</strong> {request.account}
        </div>
        {request.loadError && <p role="alert">{request.loadError}</p>}
        {request.loading && <p>{request.loading}</p>}
        {content?.type === "attach" && (
          <>
            <div style={{ marginTop: 4, overflowWrap: "anywhere" }}>
              <strong>File:</strong> <code>{content.path}</code>
            </div>
            <div style={{ marginTop: 4 }}>
              <strong>Size:</strong> {content.bytes} bytes (
              {content.size})
            </div>
            {noticeLine}
          </>
        )}
        {content?.type === "thread" && (
          <>
            <AgentApprovalThread
              thread={{
                subject: content.subject,
                sender: content.from,
                date: content.sentAt,
                message_count: content.messageCount,
              }}
            />
            {noticeLine}
          </>
        )}
        {content?.type === "message" && (
          <>
            {content.editedSinceCreated && (
              <p className="hint">This draft was changed after the agent created it.</p>
            )}
            {content.replyTo && (
              <div style={{ marginTop: 4, overflowWrap: "anywhere" }}>
                <strong>Reply-To:</strong> {content.replyTo}
              </div>
            )}
            {content.recipients.map((r) => (
              <Recipients key={r.field} label={RECIPIENT_LABELS[r.field]} list={r.addresses} />
            ))}
            {noticeLine}
            <div style={{ marginTop: 6, overflowWrap: "anywhere" }}>
              <strong>Subject:</strong> {content.subject}
            </div>
            <Recipients label="Attachments" list={content.attachments} />
            {content.htmlOnly && (
              <p className="hint">This draft is HTML. Its source is shown as plain text.</p>
            )}
            <p className="hint" style={{ margin: "8px 0 0" }}>
              Body: {content.stats.chars} characters, {content.stats.lines} lines
            </p>
            <pre tabIndex={0} aria-label="Message body" style={boxStyle}>
              {content.body}
            </pre>
            {content.formattedBody !== null && (
              <>
                <p className="hint" style={{ margin: "8px 0 0" }}>
                  <strong>Formatted version (what most recipients see)</strong>
                </p>
                <pre tabIndex={0} aria-label="Formatted version" style={boxStyle}>
                  {content.formattedBody}
                </pre>
              </>
            )}
          </>
        )}
      </div>
      <div className="rk-modal__actions" style={{ marginTop: 14 }}>
        <Button
          ref={model.denyRef}
          type="button"
          variant="secondary"
          disabled={!request.canDeny}
          aria-label={request.denyAriaLabel}
          onClick={request.deny}
        >
          Deny
        </Button>
        <Button variant="primary"
          type="button"
          disabled={!request.canApprove}
          aria-label={request.approveAriaLabel}
          onClick={request.approve}
        >
          {request.action}
        </Button>
      </div>
    </>,
  );
}
