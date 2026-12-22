import AttachmentTypeIcon from "./AttachmentTypeIcon.js";
import { pdfPasswordCopy } from "../lib/attachmentPdf.js";
import { AttachmentPdfViewer, useAttachmentPdfPreview } from "../models/useAttachmentPdfPreview.js";

import { Button, Input } from "@rightkit/react-shell/react";

export function AttachmentPdfPreview({ bytes, filename }: { bytes: Uint8Array; filename: string }) {
  const { status, error, password, viewerHidden, viewerProps } = useAttachmentPdfPreview(bytes);
  const copy = password ? pdfPasswordCopy(password.reason) : null;

  return (
    <div className="attachment-pdf-preview">
      {password && copy && (
        <form className="attachment-password-form" onSubmit={password.submit}>
          <AttachmentTypeIcon filename={filename} mimeType="application/pdf" size="lg" />
          <div className="attachment-password-copy">
            <span className="attachment-password-title">{copy.title}</span>
            <span>{copy.body}</span>
          </div>
          <Input
            ref={password.inputRef}
            className="attachment-password-input"
            type="password"
            value={password.value}
            onChange={(event) => password.setValue(event.currentTarget.value)}
            placeholder="PDF password"
            aria-label={`Password for ${filename}`}
            autoComplete="off"
            spellCheck={false}
          />
          <div className="attachment-password-actions">
            <Button variant="primary" size="sm" type="submit" disabled={!password.canSubmit}>
              Open PDF
            </Button>
          </div>
        </form>
      )}
      {status && (
        <div className="attachment-preview-loading">
          {status === "unlocking" ? "Unlocking PDF..." : "Rendering PDF..."}
        </div>
      )}
      {error && (
        <div className="attachment-preview-fallback">
          <AttachmentTypeIcon filename={filename} mimeType="application/pdf" size="lg" />
          <span>PDF preview failed.</span>
          <span className="attachment-preview-error">{error}</span>
        </div>
      )}
      {/* Stays mounted while the password prompt is open so the pending unlock is not torn down. */}
      <div
        hidden={viewerHidden}
        style={{ flex: "1 1 auto", minHeight: 0, display: "flex", flexDirection: "column" }}
      >
        <AttachmentPdfViewer {...viewerProps} className="attachment-pdf-viewer" />
      </div>
    </div>
  );
}
