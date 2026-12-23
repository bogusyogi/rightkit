import type { DocContextMenu } from "./useDocumentContextMenu.js";

export type DocMenuItemId = "cut" | "copy" | "paste" | "selectAll" | "copyContents";

export interface DocMenuItem {
  id: DocMenuItemId;
  disabled: boolean;
  separatorBefore?: boolean;
}

// Pure item composition, kept separate so the menu shape is unit-testable without a DOM or clipboard.
// Cut/Paste appear only on editable surfaces; Copy/Cut are disabled without a selection; Copy contents
// appears only when the caller can supply the whole-document text (text-like formats). The host words
// each id.
export function documentMenuItems(opts: {
  editable: boolean;
  hasSelection: boolean;
  canCopyContents: boolean;
}): DocMenuItem[] {
  const items: DocMenuItem[] = [];
  if (opts.editable) items.push({ id: "cut", disabled: !opts.hasSelection });
  items.push({ id: "copy", disabled: !opts.hasSelection });
  if (opts.editable) items.push({ id: "paste", disabled: false });
  items.push({ id: "selectAll", disabled: false, separatorBefore: true });
  if (opts.canCopyContents) items.push({ id: "copyContents", disabled: false });
  return items;
}

/** Perform one menu item against the surface the menu was opened on. */
export function runDocumentMenuItem(
  menu: DocContextMenu,
  id: DocMenuItemId,
  onCopyContents: (() => void) | null,
): void {
  switch (id) {
    case "cut":
      document.execCommand("cut");
      break;
    case "copy":
      document.execCommand("copy");
      break;
    case "paste":
      void (async () => {
        try {
          const text = await navigator.clipboard.readText();
          menu.editableEl?.focus();
          document.execCommand("insertText", false, text);
        } catch {
          /* clipboard unavailable / denied — nothing to paste */
        }
      })();
      break;
    case "selectAll":
      if (menu.editableEl) {
        menu.editableEl.focus();
        document.execCommand("selectAll");
      } else if (menu.contentRoot) {
        const sel = window.getSelection();
        sel?.removeAllRanges();
        const range = document.createRange();
        range.selectNodeContents(menu.contentRoot);
        sel?.addRange(range);
      }
      break;
    case "copyContents":
      onCopyContents?.();
      break;
  }
}
