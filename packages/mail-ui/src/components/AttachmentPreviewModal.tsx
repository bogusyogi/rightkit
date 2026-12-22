import { Button, IconButton, ModalShell, Table, TableBody, TableCell, TableRow } from "@rightkit/react-shell/react";
import AttachmentTypeIcon from "./AttachmentTypeIcon.js";
import Icon from "./Icons.js";
import { AttachmentPdfPreview } from "./AttachmentPdfPreview.js";
import { useAttachmentPreview, type AttachmentPreviewPayload } from "../models/useAttachmentPreview.js";

export type { AttachmentPreviewPayload } from "../models/useAttachmentPreview.js";

interface Props {
  preview: AttachmentPreviewPayload;
  onClose: () => void;
  onDownload: () => void;
}

type Model = ReturnType<typeof useAttachmentPreview>;

function SpreadsheetPreview({ sheet, cut }: { sheet: NonNullable<Model["sheet"]>; cut: Model["sheetCut"] }) {
  if (sheet.rows.length === 0) {
    return (
      <div className="attachment-preview-fallback">
        <AttachmentTypeIcon
          filename={`${sheet.sheetName}.xlsx`}
          mimeType="application/vnd.openxmlformats-officedocument.spreadsheetml.sheet"
          size="lg"
        />
        <span>This spreadsheet is empty.</span>
      </div>
    );
  }
  return (
    <div className="attachment-sheet-preview">
      <div className="attachment-sheet-head">
        <span>{sheet.sheetName}</span>
        {cut && (
          <span>
            Showing {cut.shownRows} of {cut.totalRows} rows
            {cut.columnLimit ? `, first ${cut.columnLimit} columns` : ""}
          </span>
        )}
      </div>
      <div className="attachment-sheet-scroll">
        <Table label={sheet.sheetName}>
          <TableBody>
            {sheet.rows.map((row, rowIndex) => (
              <TableRow key={rowIndex}>
                {row.map((cell, colIndex) => (
                  <TableCell key={colIndex}>{cell}</TableCell>
                ))}
              </TableRow>
            ))}
          </TableBody>
        </Table>
      </div>
    </div>
  );
}

export function AttachmentPreviewModal({ preview, onClose, onDownload }: Props) {
  const model = useAttachmentPreview(preview);
  const { bytes, mimeType: effectiveMime, sheet, sheetError } = model;

  return (
    <ModalShell
      label={preview.filename}
      onClose={onClose}
      width={1040}
      dismissOn="click"
      className="attachment-preview-modal"
      overlayClassName="attachment-preview-overlay"
    >
      <div className="attachment-preview-head">
        <AttachmentTypeIcon
          filename={preview.filename}
          mimeType={effectiveMime}
          bytes={bytes}
          size="lg"
        />
        <span className="attachment-preview-title">{preview.filename}</span>
        <IconButton label={`Download ${preview.filename}`}
          className="attachment-preview-action"
          title={`Download ${preview.filename}`}
          aria-label={`Download ${preview.filename}`}
          onClick={onDownload}
        >
          <Icon name="download" size={17} />
        </IconButton>
        <IconButton label="Close preview"
          className="attachment-preview-close"
          title="Close preview"
          aria-label="Close preview"
          onClick={onClose}
        >
          x
        </IconButton>
      </div>
      <div className="attachment-preview-body">
        {model.kind === "image" ? (
          <img
            className="attachment-preview-img"
            src={model.imageSrc}
            alt={preview.filename}
          />
        ) : model.kind === "pdf" ? (
          <AttachmentPdfPreview
            key={model.contentKey}
            bytes={bytes}
            filename={preview.filename}
          />
        ) : model.kind === "spreadsheet-blocked" ? (
          <div className="attachment-preview-fallback">
            <AttachmentTypeIcon
              filename={preview.filename}
              mimeType={effectiveMime}
              bytes={bytes}
              size="lg"
            />
            <span>Inline preview is disabled for this spreadsheet format for security reasons.</span>
            <span className="attachment-preview-error">
              The xlsx parser carries unpatched high-severity advisories; download the file to open it locally.
            </span>
            <Button variant="primary" size="sm" onClick={onDownload}>
              Download
            </Button>
          </div>
        ) : model.kind === "spreadsheet" ? (
          sheet ? (
            <SpreadsheetPreview sheet={sheet} cut={model.sheetCut} />
          ) : (
            <div className="attachment-preview-fallback">
              <AttachmentTypeIcon
                filename={preview.filename}
                mimeType={effectiveMime}
                bytes={bytes}
                size="lg"
              />
              <span>{model.sheetLoading ? "Loading spreadsheet..." : "Spreadsheet preview failed."}</span>
              {sheetError && <span className="attachment-preview-error">{sheetError}</span>}
              {sheetError && (
                <Button variant="primary" size="sm" onClick={onDownload}>
                  Download
                </Button>
              )}
            </div>
          )
        ) : model.kind === "text" ? (
          <pre className="attachment-text-preview">{model.text}</pre>
        ) : (
          <div className="attachment-preview-fallback">
            <AttachmentTypeIcon
              filename={preview.filename}
              mimeType={effectiveMime}
              bytes={bytes}
              size="lg"
            />
            <span>Preview is not available for this file type yet.</span>
            <Button variant="primary" size="sm" onClick={onDownload}>
              Download
            </Button>
          </div>
        )}
      </div>
    </ModalShell>
  );
}
