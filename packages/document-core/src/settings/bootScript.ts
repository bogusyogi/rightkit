/** The script a host page loads before its bundle. It imports nothing, so a build config can read it
 *  in Node. */

/** localStorage key of the last applied theme's ink color: the settings provider writes it, the boot
 *  script reads it. */
export const LAST_INK_KEY = "vr.lastInk";

/** How long the bundle has to show the window before the boot script does. */
export const BOOT_SHOW_FALLBACK_MS = 4000;

export interface BootScriptOptions {
  /** CSS custom property set on the root element to the last theme's ink. */
  backgroundVar: string;
  /** Label of the window that launches hidden. Default "main". */
  windowLabel?: string;
}

/**
 * The source of a classic script that paints the last theme's ink before the bundle loads, and shows
 * the hidden window only if the bundle has not after {@link BOOT_SHOW_FALLBACK_MS}: `useReadyShow`
 * shows it first, after its `beforeShow` has sized it, and a bundle that never runs still gets a window.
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
    setTimeout(() => {
      try {
        internals.invoke("plugin:window|show", { label: ${JSON.stringify(windowLabel)} }).catch(() => {
          /* nothing else can show it from here */
        });
      } catch {
        /* nothing else can show it from here */
      }
    }, ${BOOT_SHOW_FALLBACK_MS});
  }
} catch {
  /* ignore: useReadyShow() shows the window after first paint */
}
`;
}
