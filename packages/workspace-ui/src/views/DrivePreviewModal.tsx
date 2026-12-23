import { Button, Dialog } from "@rightkit/react-shell/react";
import { Icon } from "../icons.js";
import type { useDrive } from "../hooks/useDrive.js";
import { drivePreviewMeta } from "../lib/driveFiles.js";
import { useViewLabels } from "./viewLabels.js";
import { fileGlyph } from "./driveFileGlyph.js";
import { useWorkspaceClient, useWorkspaceHost } from "../host.js";
import type { DriveFile } from "../client.js";

type DrivePreviewModalProps = {
  drivePreview: DriveFile;
  setDrivePreview: (f: DriveFile | null) => void;
  drive: ReturnType<typeof useDrive>;
};

export function DrivePreviewModal({ drivePreview, setDrivePreview, drive }: DrivePreviewModalProps) {
  const { openExternal } = useWorkspaceClient();
  const setErr = useWorkspaceHost().reportError;
  const labels = useViewLabels();

  return (
    <Dialog title={drivePreview.name} width={520} onClose={() => setDrivePreview(null)}>
        {drivePreview.thumbnail_link ? (
          <img
            className="dp-thumb"
            src={drivePreview.thumbnail_link}
            alt=""
            onError={(e) => { (e.currentTarget as HTMLImageElement).style.display = "none"; }}
          />
        ) : (
          <div className="dp-noimg">
            <Icon name={fileGlyph(drivePreview).icon} size={48} />
            <span className="hint">No preview available</span>
          </div>
        )}
        <div className="dp-meta hint">{drivePreviewMeta(drivePreview)}</div>
        <div className="dp-actions">
          {drivePreview.web_view_link && (
            <Button variant="primary" onClick={() => openExternal(drivePreview.web_view_link).catch((e) => setErr(String(e)))}>
              {labels.driveOpenExternal}
            </Button>
          )}
          <Button variant="ghost" size="sm" onClick={() => drive.download(drivePreview)}>{labels.driveDownloadAction}</Button>
          <Button variant="ghost" size="sm" onClick={() => { drive.insertDriveLink(drivePreview); setDrivePreview(null); }}>
            {labels.driveInsertLink}
          </Button>
        </div>
    </Dialog>
  );
}
