// Drive's contextual sidebar: the "New" button + shelf nav (My Drive / Shared /
// Recent / Starred / Trash) + storage meter. Mirrors drive.google.com's left
// rail. Shares Drive state with the file grid through the host state, so picking
// a shelf here re-lists the grid.
import { useRef, useState } from "react";
import { Button, ContextMenu, NavList, Input } from "@rightkit/react-shell/react";
import { Icon } from "../../icons.js";
import { useDriveNavModel } from "../../models/drive.js";
import { useViewLabels } from "../viewLabels.js";
import type { DriveShelf } from "../../client.js";
import type { WorkspaceIconName } from "../../icons.js";

const SHELF_ICONS: Record<DriveShelf, WorkspaceIconName> = {
  my: "drive",
  shared: "people",
  recent: "clock",
  starred: "star",
  trash: "trash",
};

export function DriveNav() {
  const nav = useDriveNavModel({ labels: useViewLabels() });
  const [newAnchor, setNewAnchor] = useState<Element | null>(null);
  const fileRef = useRef<HTMLInputElement>(null);

  return (
    <div className="appnav">
      <div className="nav-new-wrap">
        <Button variant="primary" className="nav-new" onClick={(e) => setNewAnchor((a) => (a ? null : e.currentTarget))} title="New">
          <Icon name="plus" size={20} />
          <span>New</span>
        </Button>
        {newAnchor && (
          <ContextMenu
            anchor={newAnchor}
            placement="bottom-start"
            label="New"
            showLead
            onClose={() => setNewAnchor(null)}
            items={[
              { id: "folder", label: "New folder", icon: <Icon name="folder" size={15} />, run: () => nav.newFolder() },
              { id: "upload", label: "Upload files", icon: <Icon name="upload" size={15} />, run: () => fileRef.current?.click() },
            ]}
          />
        )}
        <Input
          ref={fileRef}
          type="file"
          multiple
          style={{ display: "none" }}
          onChange={(e) => {
            if (e.target.files && e.target.files.length) nav.upload(e.target.files);
            e.target.value = "";
          }}
        />
      </div>

      <NavList
        label="Drive shelves"
        groups={[
          {
            items: nav.shelves.map((s) => ({
              id: s.id,
              label: s.label,
              ariaLabel: s.label,
              icon: <Icon name={SHELF_ICONS[s.id]} size={18} className="f-ic" />,
            })),
          },
        ]}
        activeId={nav.activeShelf}
        onNavigate={(id) => nav.selectShelf(id as DriveShelf)}
        itemProps={(_item, { active }) => ({ className: `nav-shelf${active ? " active" : ""}` })}
      />

      {nav.storage && (
        <div className="nav-storage">
          <div className="storage-bar">
            <span className="storage-fill" style={{ width: `${nav.storage.percent}%` }} />
          </div>
          <div className="storage-text">{nav.storage.text}</div>
        </div>
      )}
    </div>
  );
}
