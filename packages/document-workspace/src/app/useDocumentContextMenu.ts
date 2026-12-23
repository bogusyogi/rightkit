import { useCallback, useEffect, useState } from "react";

const EDITABLE_SELECTOR =
  '.cm-content, .ProseMirror, [contenteditable="true"], textarea, input:not([type="checkbox"]):not([type="radio"]):not([type="button"])';

export interface DocContextMenu {
  x: number;
  y: number;
  editable: boolean;
  hasSelection: boolean;
  editableEl: HTMLElement | null;
  contentRoot: HTMLElement | null;
}

// Non-HTML document surfaces use the host app curated menu on plain or Shift+right-click. HTML iframe
// events never reach this parent listener; those frames retain their own exact-node inspect menus.
export function useDocumentContextMenu() {
  const [menu, setMenu] = useState<DocContextMenu | null>(null);
  useEffect(() => {
    const onCtx = (e: MouseEvent) => {
      const target = e.target as HTMLElement | null;
      if (!target || typeof target.closest !== "function") return;
      const contentRoot = target.closest<HTMLElement>("[data-vr-content-plane]");
      if (!contentRoot) return; // chrome right-click → no document menu
      // Never shadow an HTML preview iframe. Right-clicks INSIDE the iframe are a separate document
      // and never reach this listener; this only guards the edge case where the iframe element itself
      // is the target. The HTML previews own their own menus — WebView2's native menu + the Rust-grafted
      // "View source"/Inspect on the interactive (about:srcdoc) frame, and HtmlViewer's inspect menu on
      // the safe (allow-same-origin) frame — and must stay authoritative there.
      if (target.closest("iframe")) return;
      e.preventDefault();
      const editableEl = target.closest<HTMLElement>(EDITABLE_SELECTOR);
      const editable = !!editableEl && !editableEl.closest('[contenteditable="false"]');
      const sel = typeof window.getSelection === "function" ? window.getSelection() : null;
      const hasSelection = !!sel && !sel.isCollapsed && sel.toString().trim().length > 0;
      setMenu({
        x: e.clientX,
        y: e.clientY,
        editable,
        hasSelection,
        editableEl: editableEl ?? null,
        contentRoot,
      });
    };
    document.addEventListener("contextmenu", onCtx, { capture: true });
    return () => document.removeEventListener("contextmenu", onCtx, { capture: true });
  }, []);
  return { menu, close: useCallback(() => setMenu(null), []) };
}
