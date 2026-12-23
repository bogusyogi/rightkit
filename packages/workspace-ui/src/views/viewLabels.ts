// The wording of this package's own views, over the models' neutral defaults. A host's `look.labels` still wins.
import { useWorkspaceLook } from "../host.js";
import { escapeHtml } from "../lib/html.js";
import { DEFAULT_WORKSPACE_LABELS, type WorkspaceLabels } from "../models/labels.js";

const VIEW_LABELS: Partial<WorkspaceLabels> = {
  calendarOnlineMarker: "Meet",
  driveRootName: "My Drive",
  driveRootChoice: "My Drive (root)",
  driveTypeDocuments: "Docs",
  driveTypeSpreadsheets: "Sheets",
  driveTypePresentations: "Slides",
  driveOpenExternal: "Open in Drive",
  driveConfirmTrash: (name) => `Move "${name}" to Drive trash? You can restore it from Google Drive.`,
  driveTrashed: "Moved to Drive trash",
  contactConfirmDelete: (name) => `Delete "${name}"? Moves to Google's contact trash (30-day undo).`,
  meetReady: (code) => `Meet ready · ${code}`,
  meetInviteBody: (uri, code) =>
    `<p>You're invited to a Google Meet video call.</p>` +
    (uri ? `<p>Join: <a href="${escapeHtml(uri)}">${escapeHtml(uri)}</a></p>` : "") +
    (code ? `<p>Meeting code: ${escapeHtml(code)}</p>` : ""),
};

export function useViewLabels(): WorkspaceLabels {
  const look = useWorkspaceLook();
  return { ...DEFAULT_WORKSPACE_LABELS, ...VIEW_LABELS, ...look?.labels };
}
