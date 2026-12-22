// What the package used before hosts could configure it. A host that never calls configureMailHost
// gets exactly these, so it behaves as it did. They are one app's identity and look, kept in this one
// file so that the release which removes the packaged views can delete it.
import type { ReaderDocumentLook } from "./host.js";

export const legacyHost = {
  events: { syncComplete: "mailright-sync-complete", mailto: "mailto-open" },
  menuIds: { trayCompose: "compose", menuCompose: "menu-compose", menuSettings: "menu-settings" },
  imageScheme: "mailright-img",
  blockedImageAttribute: "data-mailright-image-blocked",
  threadDragType: "application/mailright-thread",
  taskNoteTag: "mailright",
  storageKeys: { keymap: "mailright.keymap" },
};

function cssVar(name: string, fallback: string): string {
  if (typeof window === "undefined") return fallback;
  return getComputedStyle(document.documentElement).getPropertyValue(name).trim() || fallback;
}

/** The email reading document's look, read from the live theme on every call. */
export function legacyReaderDocument(): ReaderDocumentLook {
  const copper = cssVar("--copper", "#c46a3d");
  const contrast = cssVar("--accent-contrast", "#fff");
  return {
    fontFamily: "Inter,system-ui,-apple-system,sans-serif",
    text: "#1a1a1a",
    background: "#fff",
    highlight: `color-mix(in srgb, ${copper} 38%, transparent)`,
    highlightActive: copper,
    highlightActiveText: contrast,
    quoteToggle: "#8a8a8a",
    quoteRule: "#e5e0d6",
  };
}
