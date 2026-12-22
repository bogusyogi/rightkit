// ReaderView — the open-thread shell: find bar, toolbar, snooze picker, subject,
// label chips, trust/AI/draft banners, and the message list. Each message renders
// via ReaderMessage (which owns the ⋯ menu via ReaderMoreMenu). Prop-less: the
// behaviour is useReaderView.
import { memo } from "react";
import { FindBar } from "../components/FindBar.js";
import { useReaderView } from "../models/useReaderView.js";
import { ReaderToolbar } from "./ReaderToolbar.js";
import { ReaderMessage } from "./ReaderMessage.js";
import { Button, SkeletonRows, Input } from "@rightkit/react-shell/react";

function ReaderViewInner() {
  const reader = useReaderView();

  // Rendered only when a thread is open (App gates on `openThread`); narrow here.
  if (!reader) return null;
  const { find, snooze, chips, unsubscribe, trust, aiSummary, draft } = reader;

  return (
    <div className="reader">
      {find.open && (
        <FindBar provider={find.provider} onClose={find.close} />
      )}
      <ReaderToolbar />
      {snooze.open && (
        <div className="custom-snooze">
          <span>Snooze until</span>
          <Input
            type="datetime-local"
            value={snooze.value}
            onChange={(e) => snooze.setValue(e.target.value)}
          />
          <Button
            variant="primary" size="sm"
            onClick={snooze.submit}
          >
            Snooze
          </Button>
          <Button
            variant="ghost" size="sm"
            onClick={snooze.cancel}
          >
            Cancel
          </Button>
        </div>
      )}
      <h1 className="reader-subject">{reader.subject || "(no subject)"}</h1>
      {(chips.length > 0 || unsubscribe) && (
        <div className="reader-chips">
          {chips.map((chip) => (
            <span className="label-chip" key={chip.id}>
              {chip.text}
            </span>
          ))}
          {unsubscribe && (
            <Button variant="ghost"
              className="unsub-btn"
              title={unsubscribe.url}
              onClick={unsubscribe.run}
            >
              Unsubscribe
            </Button>
          )}
        </div>
      )}
      {trust && (
        <div className={`trust-banner ${trust.level}`}>
          {trust.findings.map((f, i) => (
            <span key={i}>{f.message}</span>
          ))}
        </div>
      )}
      {aiSummary && (
        <div className="ai-summary">
          <div className="ai-summary-head">
            <span>AI summary</span>
            <Button variant="ghost" size="sm" onClick={aiSummary.dismiss}>
              Dismiss
            </Button>
          </div>
          <div className="ai-summary-body">{aiSummary.text}</div>
        </div>
      )}
      {draft && (
        <div className="draft-banner">
          <span>This is a draft.</span>
          <Button
            variant="primary" size="sm"
            onClick={draft.edit}
          >
            Edit draft
          </Button>
        </div>
      )}
      {reader.loading && <SkeletonRows rows={5} />}
      {reader.messages.map(({ key, index, message }) => (
        <ReaderMessage
          key={key}
          m={message}
          i={index}
          registerFind={find.register}
        />
      ))}
    </div>
  );
}

export const ReaderView = memo(ReaderViewInner);
