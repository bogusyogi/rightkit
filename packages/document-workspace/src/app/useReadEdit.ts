import { useCallback, useEffect, useLayoutEffect, useMemo, useRef, useState } from "react";
import { toast } from "@rightkit/platform-ui/headless";
import type { BlockDraftRegistry } from "@rightkit/document-core/app/blockDrafts";
import type { LoadedDocument } from "@rightkit/document-core/documents/types";
import { capabilitiesFor } from "../documents/capabilities.js";
import { findEscapeEvents } from "./useFindBarModel.js";
import { resolveDocumentDrafts } from "./draftResolution.js";
import { editingKey, effectiveReadEdit, type EditingTabs } from "./shell/readEdit.js";
import { notices } from "../notices.js";

/** Escape belongs to these first: an open menu, dialog or find bar, or a field being filled in. */
const ESCAPE_OWNERS = '[role="menu"], [role="dialog"], [aria-modal="true"], [data-vr-find-placement]';

function focusDocument(editing: boolean): void {
  // After the editor has re-rendered in its new mode.
  requestAnimationFrame(() => {
    const pane = document.getElementById("vr-main-content");
    const editor = editing
      ? pane?.querySelector<HTMLElement>('[contenteditable="true"], textarea')
      : null;
    (editor ?? pane)?.focus({ preventScroll: true });
  });
}

/** Reading or editing, per document. Leaving editing finishes any open block draft first; a draft
 *  that cannot be finished keeps the document in editing, so typed text is never dropped. */
export function useReadEdit({
  active,
  openDocs,
  blockDrafts,
  overlayOpen,
}: {
  active: LoadedDocument | null;
  openDocs: LoadedDocument[];
  blockDrafts: BlockDraftRegistry;
  /** True while settings, palette, help or another dialog owns Escape. */
  overlayOpen: boolean;
}) {
  const [stored, setStored] = useState<EditingTabs>({});
  // Closed tabs drop out, so a reopened file starts ready to edit.
  const editing = useMemo(() => {
    const open = new Set(openDocs.map(editingKey));
    return Object.keys(stored).every((key) => open.has(key))
      ? stored
      : Object.fromEntries(Object.entries(stored).filter(([key]) => open.has(key)));
  }, [stored, openDocs]);
  useEffect(() => {
    if (editing !== stored) setStored(editing);
  }, [editing, stored]);

  const canEdit = active ? capabilitiesFor(active.format).canEdit : false;
  const mode = active ? effectiveReadEdit(active, editing) : "read";
  const latest = useRef({ active, canEdit, mode, overlayOpen, blockDrafts });
  useLayoutEffect(() => {
    latest.current = { active, canEdit, mode, overlayOpen, blockDrafts };
  });

  const beginEdit = useCallback(() => {
    const { active: doc, canEdit: can, mode: now } = latest.current;
    if (!doc || !can || now === "edit") return;
    setStored((map) => ({ ...map, [editingKey(doc)]: true }));
    focusDocument(true);
  }, []);

  const finishEdit = useCallback(async () => {
    const { active: doc, mode: now, blockDrafts: drafts } = latest.current;
    if (!doc || now !== "edit") return;
    if ((await resolveDocumentDrafts(drafts, doc.path, "view-change", "done")) !== "resolved") {
      const failed = drafts.snapshotModified(doc.path).find((d) => d.error || d.reason);
      toast(failed?.error ?? failed?.reason ?? notices().editCannotFinish, "error");
      return;
    }
    for (const draft of drafts.snapshotAll(doc.path)) drafts.discard(draft.identity);
    setStored((map) => ({ ...map, [editingKey(doc)]: false }));
    if (latest.current.active === doc) focusDocument(false);
  }, []);

  const toggleEdit = useCallback(() => {
    if (latest.current.mode === "edit") void finishEdit();
    else beginEdit();
  }, [beginEdit, finishEdit]);

  useEffect(() => {
    const onKeyDown = (event: KeyboardEvent) => {
      if (event.key !== "Escape" || event.defaultPrevented || event.isComposing) return;
      if (latest.current.overlayOpen || latest.current.mode !== "edit") return;
      if (findEscapeEvents.has(event) || document.querySelector(ESCAPE_OWNERS)) return;
      if ((event.target as HTMLElement | null)?.closest?.("input, select")) return;
      event.preventDefault();
      void finishEdit();
    };
    window.addEventListener("keydown", onKeyDown);
    return () => window.removeEventListener("keydown", onKeyDown);
  }, [finishEdit]);

  return { editing, mode, beginEdit, toggleEdit };
}
