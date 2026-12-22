// Drive — the file grid. Mirrors drive.google.com: a breadcrumb/title header
// with type filter + search + grid/list toggle, then a grid (or list) of file
// cards with thumbnails or colored type tiles, each with a hover ⋮ menu.
// Shelf nav + storage live in DriveNav; behaviour lives in models/drive.
import { memo, useState } from "react";
import { Icon } from "../icons.js";
import { Button, Dialog, IconButton, Skeleton, SegmentedControl, Input, Select } from "@rightkit/react-shell/react";
import { useDriveModel } from "../models/drive.js";
import { useViewLabels } from "./viewLabels.js";
import { DriveFileMenu } from "./DriveFileMenu.js";
import { DrivePreviewModal } from "./DrivePreviewModal.js";
import { fileGlyph } from "./driveFileGlyph.js";
import { HostAccountSwitcher } from "../host.js";
import type { DriveFile } from "../client.js";

/** Native button that carries the keyboard/AT semantics of a file card or row;
 *  the mouse click is handled by the card itself. */
const FILE_OPEN_STYLE = {
  display: "flex",
  alignItems: "center",
  gap: 8,
  flex: "1 1 auto",
  minWidth: 0,
  padding: 0,
  border: 0,
  background: "none",
  color: "inherit",
  font: "inherit",
  textAlign: "left",
  cursor: "pointer",
} as const;

function DriveViewInner() {
  const model = useDriveModel({ labels: useViewLabels() });
  const { drive, title, viewMode: driveViewMode, busy: driveBusy, files: driveFiles, openItem, preview, move, share } = model;
  // Transient UI state: the open ⋮ menu and drag-over.
  const [menuFor, setMenuFor] = useState<string | null>(null);
  const [menuAnchor, setMenuAnchor] = useState<Element | null>(null);
  const openMenuFor = (id: string, anchor: Element) => { setMenuAnchor(anchor); setMenuFor(id); };
  const [dragOver, setDragOver] = useState(false);
  function openMoveDialog(f: DriveFile) {
    if (!model.activeAccount) return;
    setMenuFor(null);
    model.openMove(f);
  }
  function openShareDialog(f: DriveFile) {
    if (!model.activeAccount) return;
    setMenuFor(null);
    model.openShare(f);
  }
  return (
    <div className="driveview" onClick={() => setMenuFor(null)}>
      <div className="drive-bar">
        {title ? (
          <h2 className="drive-title">{title}</h2>
        ) : (
          <div className="drive-crumbs">
            {model.breadcrumbs.map((crumb, i) =>
              i === 0 ? (
                <Button variant="ghost" key={crumb.id} className="crumb" onClick={crumb.open}>
                  {crumb.name}
                </Button>
              ) : (
                <span key={crumb.id} className="crumb-wrap">
                  <Icon name="chevron-right" size={14} className="crumb-sep" />
                  <Button variant="ghost" className="crumb" onClick={crumb.open}>
                    {crumb.name}
                  </Button>
                </span>
              ),
            )}
          </div>
        )}
        <div className="drive-bar-spacer" />
        <Input
          className="drive-search"
          placeholder="Search in Drive…"
          value={model.query}
          onChange={(e) => model.setQuery(e.target.value)}
          onKeyDown={(e) => {
            if (e.key === "Enter") model.search();
          }}
        />
        <Select
          className="drive-typefilter"
          value={model.typeFilter}
          label="Filter by type"
          options={model.typeOptions}
          onChange={model.setTypeFilter}
        />
        <div className="drive-toggle">
          <SegmentedControl
            label="Drive view"
            value={driveViewMode}
            options={model.viewModeOptions.map((o) => ({ ...o, label: <Icon name={o.value} size={18} /> }))}
            onChange={model.setViewMode}
          />
        </div>
        <HostAccountSwitcher />
      </div>
      <div
        className={`drive-scroll ${dragOver ? "drag-over" : ""}`}
        onDragOver={(e) => { e.preventDefault(); if (!dragOver) setDragOver(true); }}
        onDragLeave={(e) => { if (e.currentTarget === e.target) setDragOver(false); }}
        onDrop={(e) => {
          e.preventDefault();
          setDragOver(false);
          if (e.dataTransfer.files?.length) model.upload(e.dataTransfer.files);
        }}
      >
        {dragOver && (
          <div className="drive-dropzone">
            <Icon name="upload" size={40} />
            <span>{model.dropHint}</span>
          </div>
        )}
        {driveBusy ? (
          driveViewMode === "grid" ? (
            <div className="drive-grid">
              {Array.from({ length: 8 }).map((_, i) => (
                <Skeleton key={i} height={150} radius={12} />
              ))}
            </div>
          ) : (
            <div className="drive-list">
              {Array.from({ length: 8 }).map((_, i) => (
                <div className="file-row" key={i}><Skeleton height={18} /></div>
              ))}
            </div>
          )
        ) : driveFiles.length === 0 ? (
          <div className="drive-empty">
            <Icon name="drive" size={44} />
            <p className="hint">{model.emptyText}</p>
          </div>
        ) : driveViewMode === "grid" ? (
          <div className="drive-grid">
            {driveFiles.map((f) => {
              const g = fileGlyph(f);
              return (
                <div
                  className={`file-card ${f.is_folder ? "is-folder" : ""}`}
                  key={f.id}
                  onClick={() => openItem(f)}
                  onContextMenu={(e) => { e.preventDefault(); openMenuFor(f.id, e.currentTarget.querySelector(".file-menu-btn") ?? e.currentTarget); }}
                >
                  <div className="file-thumb">
                    {f.thumbnail_link && !f.is_folder ? (
                      <img
                        src={f.thumbnail_link}
                        alt=""
                        loading="lazy"
                        onError={(e) => { (e.currentTarget as HTMLImageElement).style.display = "none"; }}
                      />
                    ) : null}
                    <Icon name={g.icon} size={f.is_folder ? 34 : 30} className="file-glyph"
                      style={g.color ? { color: g.color } : undefined} />
                  </div>
                  <div className="file-foot">
                    <Button variant="ghost" type="button" className="file-open" style={FILE_OPEN_STYLE}>
                      <Icon name={g.icon} size={15} className="file-foot-ic"
                        style={g.color ? { color: g.color } : undefined} />
                      <span className="file-name" title={f.name}>{f.name}</span>
                    </Button>
                    <IconButton label="More" className="file-menu-btn" onClick={(e) => { e.stopPropagation(); if (menuFor === f.id) setMenuFor(null); else openMenuFor(f.id, e.currentTarget); }}>
<Icon name="more" size={16} />
</IconButton>
                  </div>
                  {menuFor === f.id && menuAnchor && <DriveFileMenu f={f} anchor={menuAnchor} onClose={() => setMenuFor(null) }
                    onPreview={() => model.setPreview(f)} drive={drive}
                    onMove={openMoveDialog} onShare={openShareDialog} />}
                </div>
              );
            })}
          </div>
        ) : (
          <div className="drive-list">
            {driveFiles.map((f) => {
              const g = fileGlyph(f);
              return (
                <div
                  className="file-row"
                  key={f.id}
                  onClick={() => openItem(f)}
                  onContextMenu={(e) => { e.preventDefault(); openMenuFor(f.id, e.currentTarget.querySelector(".file-menu-btn") ?? e.currentTarget); }}
                >
                  <Button variant="ghost" type="button" className="file-open" style={{ ...FILE_OPEN_STYLE, gap: 12 }}>
                    <Icon name={g.icon} size={18} className="file-row-ic"
                      style={g.color ? { color: g.color } : undefined} />
                    <span className="file-row-name" title={f.name}>{f.name}</span>
                    <span className="file-row-date">
                      {f.modified_time ? new Date(f.modified_time).toLocaleDateString() : ""}
                    </span>
                  </Button>
                  <IconButton label="More" className="file-menu-btn" onClick={(e) => { e.stopPropagation(); if (menuFor === f.id) setMenuFor(null); else openMenuFor(f.id, e.currentTarget); }}>
<Icon name="more" size={16} />
</IconButton>
                  {menuFor === f.id && menuAnchor && <DriveFileMenu f={f} anchor={menuAnchor} onClose={() => setMenuFor(null)}
                    onPreview={() => model.setPreview(f)} drive={drive}
                    onMove={openMoveDialog} onShare={openShareDialog} />}
                </div>
              );
            })}
          </div>
        )}
        {model.canLoadMore && (
          <Button variant="ghost"
            className="label-more drive-loadmore"
            onClick={model.loadMore}
          >
            Load more
          </Button>
        )}
      </div>
      {preview && (
        <DrivePreviewModal drivePreview={preview.file} setDrivePreview={model.setPreview} drive={drive} />
      )}
      {move && (
        <Dialog title={move.title} width={480} onClose={move.close}>
            <div className="drive-dialog-list">
              <Button variant="ghost" className="ws-row drive-pick" onClick={move.toRoot}>
                <Icon name="drive" size={16} className="ws-ic" />
                <span className="ws-title">{move.rootLabel}</span>
              </Button>
              {move.folders.map((folder) => (
                <Button variant="ghost" key={folder.id} className="ws-row drive-pick" onClick={() => move.to(folder)}>
                  <Icon name="folder" size={16} className="ws-ic" />
                  <span className="ws-title">{folder.name}</span>
                </Button>
              ))}
              {move.folders.length === 0 && <p className="hint">No folders found.</p>}
            </div>
        </Dialog>
      )}
      {share && (
        <Dialog title={share.title} width={480} onClose={share.close}>
            <div className="share-add">
              <Input
                className="drive-search"
                placeholder="Add person by email…"
                value={share.email}
                onChange={(e) => share.setEmail(e.target.value)}
                onKeyDown={(e) => { if (e.key === "Enter") share.add(); }}
              />
              <Select
                className="workspace-select"
                label="Access level"
                value={share.role}
                options={share.roleOptions}
                onChange={share.setRole}
              />
              <Button variant="primary" size="sm" onClick={share.add} disabled={!share.canAdd}>Share</Button>
            </div>
            <div className="drive-dialog-list">
              {share.people.length === 0 ? (
                <p className="hint">No one else has access yet.</p>
              ) : (
                share.people.map((p) => (
                  <div className="ws-row" key={p.id}>
                    <Icon name="people" size={15} className="ws-ic" />
                    <span className="ws-title">{p.name}</span>
                    <span className="ws-sub">{p.role}</span>
                    {p.canRemove && (
                      <Button variant="danger" size="sm" onClick={p.remove}>Remove</Button>
                    )}
                  </div>
                ))
              )}
            </div>
        </Dialog>
      )}
    </div>
  );
}
export const DriveView = memo(DriveViewInner);
