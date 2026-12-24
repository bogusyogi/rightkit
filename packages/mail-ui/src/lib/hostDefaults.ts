// The values in force until the host calls configureMailHost: neutral names and a plain reading document.
import type { ReaderDocumentLook } from "./host.js";

export const defaultHost = {
  events: { syncComplete: "sync-complete", mailto: "mailto-open" },
  menuIds: { trayCompose: "compose", menuCompose: "menu-compose", menuSettings: "menu-settings" },
  imageScheme: "mail-img",
  blockedImageAttribute: "data-mail-image-blocked",
  threadDragType: "application/x-mail-thread",
  taskNoteTag: "mail",
  storageKeys: { keymap: "mail.keymap" },
};

export const defaultReaderDocument: ReaderDocumentLook = {
  fontFamily: "system-ui,-apple-system,sans-serif",
  text: "#1a1a1a",
  background: "#fff",
  highlight: "#ffe58a",
  highlightActive: "#ffbf47",
  highlightActiveText: "#1a1a1a",
  quoteToggle: "#8a8a8a",
  quoteRule: "#e0e0e0",
};
