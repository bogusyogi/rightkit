/** The script a host page loads before its bundle. It imports nothing, so a build config can read it
 *  in Node. */

/** localStorage key of the last applied theme's ink color: the settings provider writes it, the boot
 *  script reads it. */
export const LAST_INK_KEY = "vr.lastInk";

export interface BootScriptOptions {
  /** CSS custom property set on the root element to the last theme's ink. */
  backgroundVar: string;
  /** Label of the window that launches hidden and is shown early. Default "main". */
  windowLabel?: string;
}

/**
 * The source of a classic script that paints the last theme's ink before the bundle loads and shows
 * the hidden window without waiting for the bundle to parse (`useReadyShow` remains the fallback).
 * Serve it as an external file (for example with `themeBootAsset` from `@rightkit/config/vite`): a
 * `script-src 'self'` policy forbids it inline.
 */
export function bootScript({ backgroundVar, windowLabel = "main" }: BootScriptOptions): string {
  return `try {
  const ink = localStorage.getItem(${JSON.stringify(LAST_INK_KEY)});
  if (ink) document.documentElement.style.setProperty(${JSON.stringify(backgroundVar)}, ink);
} catch {
  /* ignore */
}
try {
  const internals = window.__TAURI_INTERNALS__;
  if (internals && typeof internals.invoke === "function") {
    requestAnimationFrame(() => {
      try {
        internals.invoke("plugin:window|show", { label: ${JSON.stringify(windowLabel)} }).catch(() => {
          /* useReadyShow() is the fallback */
        });
      } catch {
        /* useReadyShow() is the fallback */
      }
    });
  }
} catch {
  /* ignore: useReadyShow() shows the window after first paint */
}
`;
}
