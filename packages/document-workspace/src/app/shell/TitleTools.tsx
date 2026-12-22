// Title-bar tools for the open document: save state, find and document info. Tools that change how
// the document looks or edits live in the bar at the bottom of the page.
import { memo } from "react";
import { CheckCircle } from "@phosphor-icons/react/dist/icons/CheckCircle";
import { Info } from "@phosphor-icons/react/dist/icons/Info";
import { MagnifyingGlass } from "@phosphor-icons/react/dist/icons/MagnifyingGlass";
import type { LoadedDocument } from "@rightkit/document-core/documents/types";
import { shortcutLabel } from "@rightkit/document-core/platform";
import { useTabDirty } from "../tabs/useTabDirty.js";

export interface TitleToolsProps {
  doc: LoadedDocument;
  editable: boolean;
  dirtyHint: boolean;
  isDirty: (doc: LoadedDocument) => boolean;
  subscribeDirty: (path: string, cb: () => void) => () => void;
  onSave: () => void;
  canFind: boolean;
  findOpen: boolean;
  onToggleFind: () => void;
  inspectorOpen: boolean;
  onToggleInspector: () => void;
}

export const TitleTools = memo(TitleToolsImpl);

function TitleToolsImpl(p: TitleToolsProps) {
  return (
    <div className="flex items-center gap-0.5 font-sans" data-vr-title-tools="">
      {p.editable && <SaveState {...p} />}
      <button
        type="button"
        aria-label="Find in document"
        aria-pressed={p.findOpen}
        title={`Find (${shortcutLabel("mod+f")})`}
        disabled={!p.canFind}
        onClick={p.onToggleFind}
        className="vr-title-tool vr-press vr-focus"
      >
        <MagnifyingGlass size={18} aria-hidden />
      </button>
      <button
        id="vr-inspector-toggle"
        type="button"
        aria-pressed={p.inspectorOpen}
        aria-controls="vr-info-inspector"
        aria-label={p.inspectorOpen ? "Hide document info" : "Show document info"}
        title={p.inspectorOpen ? "Hide info" : "Show info"}
        onClick={p.onToggleInspector}
        className="vr-title-tool vr-press vr-focus"
      >
        <Info size={18} aria-hidden />
      </button>
    </div>
  );
}

function SaveState({ doc, dirtyHint, isDirty, subscribeDirty, onSave }: TitleToolsProps) {
  const dirty = useTabDirty(doc, dirtyHint, isDirty, subscribeDirty);
  return (
    <span data-vr-doc-status-bar="" className="mr-1 flex items-center">
      {dirty ? (
        <button
          type="button"
          onClick={onSave}
          title={`Save (${shortcutLabel("mod+s")})`}
          aria-label="Unsaved changes. Save"
          className="vr-save vr-press vr-focus"
        >
          Save
        </button>
      ) : (
        <span role="status" className="vr-saved">
          <CheckCircle size={15} aria-hidden />
          Saved
        </span>
      )}
    </span>
  );
}
