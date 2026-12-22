import { useId, useState } from "react";
import { describeAreaCount, type RedactArea } from "./pdfRedactModel.js";

// Lists the marked areas and runs the one confirmation. Every area can be removed from this list
// with the keyboard, so the marks never depend on the drag alone.

export interface PdfRedactBarProps {
  areas: readonly RedactArea[];
  busy: boolean;
  /** Set when the last run failed; shown in plain words. */
  error: string | null;
  /** File name of the last redacted copy; shown once it has been saved and checked. */
  savedName: string | null;
  onRemove: (id: string) => void;
  /** Runs the redaction once the user has confirmed. */
  onConfirm: () => void;
  onClose: () => void;
}

export function PdfRedactBar({
  areas,
  busy,
  error,
  savedName,
  onRemove,
  onConfirm,
  onClose,
}: PdfRedactBarProps) {
  const [confirming, setConfirming] = useState(false);
  const headingId = useId();
  const count = areas.length;

  return (
    <section aria-labelledby={headingId} style={panelStyle}>
      <header style={headerStyle}>
        <h2 id={headingId} style={headingStyle}>
          Redact
        </h2>
        <button type="button" onClick={onClose} className="vr-press vr-focus" style={textButton}>
          Close
        </button>
      </header>

      <p style={noteStyle} aria-live="polite">
        {describeAreaCount(count)} Drag on a page to mark an area. Redacting removes the text, images
        and drawings under each area from a new copy. The original file is not changed.
      </p>

      {count > 0 ? (
        <ul style={listStyle} aria-label="Marked areas">
          {areas.map((area, index) => (
            <li key={area.id} style={itemStyle}>
              <span>
                Area {index + 1}, page {area.page}
              </span>
              <button
                type="button"
                onClick={() => onRemove(area.id)}
                disabled={busy}
                aria-label={`Remove area ${index + 1} on page ${area.page}`}
                className="vr-press vr-focus"
                style={textButton}
              >
                Remove
              </button>
            </li>
          ))}
        </ul>
      ) : null}

      {error ? (
        <p role="alert" style={errorStyle}>
          {error}
        </p>
      ) : null}

      {savedName && !error ? (
        <p role="status" style={errorStyle}>
          Saved and checked: {savedName}. The original still holds the content you marked.
        </p>
      ) : null}

      {confirming ? (
        <div style={confirmStyle}>
          <p style={errorStyle}>
            Redact {count} {count === 1 ? "area" : "areas"} and save a copy? The content under the
            marked areas will be gone from the copy.
          </p>
          <div style={footerStyle}>
            <button
              type="button"
              onClick={() => setConfirming(false)}
              disabled={busy}
              className="vr-press vr-focus"
              style={textButton}
            >
              Keep editing
            </button>
            <button
              type="button"
              onClick={() => {
                setConfirming(false);
                onConfirm();
              }}
              disabled={busy || count === 0}
              className="vr-press vr-focus"
              style={primaryButton}
            >
              Save redacted copy…
            </button>
          </div>
        </div>
      ) : (
        <div style={footerStyle}>
          <span />
          <button
            type="button"
            onClick={() => setConfirming(true)}
            disabled={busy || count === 0}
            className="vr-press vr-focus"
            style={primaryButton}
          >
            {busy ? "Redacting" : "Redact…"}
          </button>
        </div>
      )}
    </section>
  );
}

const panelStyle = {
  display: "flex",
  flexDirection: "column",
  gap: 12,
  padding: 16,
  minWidth: 260,
  maxWidth: 360,
  color: "var(--paper)",
  background: "var(--ink)",
  border: "1px solid var(--muted-2)",
  borderRadius: 8,
} as const;

const headerStyle = {
  display: "flex",
  alignItems: "center",
  justifyContent: "space-between",
} as const;

const headingStyle = { margin: 0, fontSize: 15, fontWeight: 600 } as const;

const noteStyle = { margin: 0, fontSize: 12, color: "var(--muted)" } as const;

const errorStyle = { margin: 0, fontSize: 12, color: "var(--paper)" } as const;

const listStyle = {
  display: "flex",
  flexDirection: "column",
  gap: 4,
  margin: 0,
  padding: 0,
  listStyle: "none",
  maxHeight: "40vh",
  overflowY: "auto",
} as const;

const itemStyle = {
  display: "flex",
  alignItems: "center",
  justifyContent: "space-between",
  fontSize: 13,
} as const;

const confirmStyle = {
  display: "flex",
  flexDirection: "column",
  gap: 8,
  padding: 10,
  border: "1px solid var(--paper)",
  borderRadius: 6,
} as const;

const footerStyle = {
  display: "flex",
  alignItems: "center",
  justifyContent: "space-between",
  gap: 8,
} as const;

const textButton = {
  padding: "4px 8px",
  fontSize: 12,
  color: "var(--paper)",
  background: "transparent",
  border: 0,
  cursor: "pointer",
} as const;

const primaryButton = {
  padding: "6px 14px",
  fontSize: 13,
  fontWeight: 600,
  color: "var(--ink)",
  background: "var(--paper)",
  border: 0,
  borderRadius: 6,
  cursor: "pointer",
} as const;
