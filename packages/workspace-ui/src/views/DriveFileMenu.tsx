import { ContextMenu, type MenuItem } from "@rightkit/react-shell/react";
import type { useDrive } from "../hooks/useDrive.js";
import { driveFileActions } from "../lib/driveFiles.js";
import { useViewLabels } from "./viewLabels.js";
import { useWorkspaceClient, useWorkspaceHost } from "../host.js";
import type { DriveFile } from "../client.js";

type DriveFileMenuProps = {
  f: DriveFile;
  anchor: Element;
  onClose: () => void;
  onPreview: () => void;
  drive: ReturnType<typeof useDrive>;
  onMove: (f: DriveFile) => void;
  onShare: (f: DriveFile) => void;
};

/** The per-file dropdown (preview/open/download/attach/rename/move/share/trash). */
export function DriveFileMenu({ f, anchor, onClose, onPreview, drive, onMove, onShare }: DriveFileMenuProps) {
  const { openExternal } = useWorkspaceClient();
  const setErr = useWorkspaceHost().reportError;

  const items: MenuItem[] = driveFileActions(f, {
    labels: useViewLabels(),
    drive,
    onPreview,
    onMove,
    onShare,
    openLink: (url) => { openExternal(url).catch((e) => setErr(String(e))); },
  });

  return (
    // Portal events bubble through the React tree; keep them off the card's open handler.
    <span style={{ display: "contents" }} onClick={(e) => e.stopPropagation()}>
      <ContextMenu anchor={anchor} placement="bottom-end" items={items} onClose={onClose} label="File actions" showLead={false} />
    </span>
  );
}
