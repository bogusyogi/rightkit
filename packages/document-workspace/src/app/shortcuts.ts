import { shortcutLabel } from "@rightkit/document-core/platform";

/** `bind` is what the key handler takes; `show` is what hints print when that is not the first binding. */
interface ShortcutKeys {
  bind: readonly string[];
  show?: string;
}

const digits = Array.from({ length: 9 }, (_, i) => `mod+${i + 1}`);

/**
 * The keys of a document workspace: one table for the key handler, the help overlay and every palette,
 * menu and tooltip hint. "mod" prints as Cmd on macOS and Ctrl elsewhere; the handler takes either.
 * The macOS menu bar's accelerators mirror it in `rightkit_document_workspace::tauri_host::menu`.
 * An empty `bind` is a key another layer handles (the editor, a preview frame, the dialog), listed
 * here only so hints name it.
 */
export const DOCUMENT_SHORTCUTS = {
  new: { bind: ["mod+n"] },
  newTab: { bind: ["mod+t"] },
  open: { bind: ["mod+o"] },
  close: { bind: ["mod+w"] },
  reopenClosed: { bind: ["mod+shift+t"] },
  // Tab cycling prints Ctrl on macOS too: Cmd+Tab is the OS app switcher and never reaches the page.
  nextTab: { bind: ["mod+tab"], show: "ctrl+tab" },
  previousTab: { bind: ["mod+shift+tab"], show: "ctrl+shift+tab" },
  jumpToTab: { bind: digits, show: "mod+1–9" },
  tabOverview: { bind: ["mod+shift+a"] },
  toggleEdit: { bind: ["mod+e"] },
  toggleSidebar: { bind: ["mod+\\"] },
  save: { bind: ["mod+s"] },
  saveAs: { bind: ["mod+shift+s"] },
  print: { bind: ["mod+p"] },
  printActualSize: { bind: ["mod+alt+p"] },
  find: { bind: ["mod+f"] },
  findAgain: { bind: ["mod+g"] },
  findNext: { bind: ["f3"] },
  findPrevious: { bind: ["shift+f3"] },
  replace: { bind: ["mod+h"] },
  wordWrap: { bind: ["alt+z", "alt+shift+z"] },
  openClipboard: { bind: ["mod+v", "mod+shift+v"], show: "mod+shift+v" },
  reload: { bind: ["f5", "mod+r", "mod+shift+r"] },
  resetZoom: { bind: ["mod+0"] },
  distractionFree: { bind: ["mod+shift+f"] },
  commandPalette: { bind: ["mod+shift+p"] },
  help: { bind: ["?"] },
  inspectorConsume: { bind: ["f12", "mod+alt+i", "mod+shift+i"] },
  zoomScroll: { bind: [], show: "mod+scroll" },
  dismiss: { bind: [], show: "esc" },
  devtools: { bind: [], show: "mod+alt+i" },
  devtoolsKey: { bind: [], show: "f12" },
  bold: { bind: [], show: "mod+b" },
  italic: { bind: [], show: "mod+i" },
  underline: { bind: [], show: "mod+u" },
  undo: { bind: [], show: "mod+z" },
  redo: { bind: [], show: "mod+y" },
  cut: { bind: [], show: "mod+x" },
  copy: { bind: [], show: "mod+c" },
  paste: { bind: [], show: "mod+v" },
  selectAll: { bind: [], show: "mod+a" },
} satisfies Record<string, ShortcutKeys>;

export type DocumentShortcut = keyof typeof DOCUMENT_SHORTCUTS;

/** The bindings in the registry's words: either Ctrl or Cmd, on every platform. */
export function boundChords(action: DocumentShortcut): string[] {
  return DOCUMENT_SHORTCUTS[action].bind.map((chord) => chord.replace(/^mod\+/, "ctrlormeta+"));
}

/** The chord hints print. */
export function shownChord(action: DocumentShortcut): string {
  const keys: ShortcutKeys = DOCUMENT_SHORTCUTS[action];
  return keys.show ?? keys.bind[0];
}

/** The hint text for this platform, e.g. "Ctrl+S". */
export function shortcutHint(action: DocumentShortcut): string {
  return shortcutLabel(shownChord(action));
}
