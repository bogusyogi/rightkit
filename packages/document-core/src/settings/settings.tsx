import {
  applyThemeAttribute,
  applyTokens,
  isHex,
  mix,
  onPrefersDarkChange,
  prefersDark,
  presetTokens,
} from "@rightkit/theme";
import { READING_LINE_HEIGHT, SOURCE_FONT_ZOOM } from "./readingLimits.js";
import { toast } from "@rightkit/platform-ui/headless";
import {
  useSettings as useRkSettings,
  type SettingsBackend,
  type SettingsValues,
} from "@rightkit/settings-ui";
import { createContext, useCallback, useContext, useEffect, useMemo } from "react";
import { SETTINGS_DOCUMENT_KEY, nativeSettingsBackend } from "../state/tauriBridge.js";
import {
  accentPreset,
  themeById,
  tokenPreset,
  type ThemePreset,
} from "./themes.js";
import { fontStackFor } from "./fonts.js";
import { accentPresets, defaultThemeId, documentThemes } from "./appearance.js";
import { createSettingsBackend } from "./settingsBackend.js";
import {
  globalReadingWidthPx,
  MARKDOWN_READING_DEFAULTS,
  applyMarkdownReadingVars,
  normalizeMarkdownReading,
} from "./markdownReading.js";
import { LAST_INK_KEY } from "./bootScript.js";

export interface Settings {
  /** A preset id, or "auto" to follow the system. */
  themeId: string;
  /** Finite palette choices. Null follows a legacy custom color or the selected theme preset. */
  primaryAccentId: string | null;
  secondaryAccentId: string | null;
  customPrimary: string | null;
  customSecondary: string | null;
  /** Bundled font id or a raw system family name. */
  fontFamily: string;
  fontSizePx: number;
  sourceFontSizePx: number;
  lineHeight: number;
  /** Prose measure for the Markdown reading column (px). Wide tables and code fences may still
   *  break out of it; other formats keep their own surface sizing. */
  readingWidthPx: number;
  /** A centred reading column by default; full width is a choice in the Aa popover. */
  readingWidthMode: "full" | "column";
  /** Markdown-only overrides. Null follows the global Typography values above; see
   *  markdownReading.ts for the limits and the CSS variables they become. */
  markdownReadingWidthPx: number | null;
  markdownFontSizePx: number | null;
  markdownLineHeight: number | null;
  contrast: "normal" | "high";
  /** In-app motion override: "system" follows prefers-reduced-motion; "reduce"/"full" force it.
   *  Applied as data-motion on the root (see applySettings). */
  motion: "system" | "reduce" | "full";
  /** Soft-wrap long lines in the text editor (Notepad's Word Wrap). */
  wordWrap: boolean;
  /** Use the platform spellchecker on document-body editing surfaces. */
  spellcheck: boolean;
  /** Reformat md/mdx/html source on save (opt-in — off by default to avoid surprise diffs). */
  formatOnSave: boolean;
  /** Render sanitized raw HTML in Markdown previews and exports. Source stays raw. */
  markdownSafeHtml: boolean;
  /** Save file-backed edits after a short idle delay. Untitled drafts stay local until first Save. */
  autoSave: boolean;
  /** Restore file-backed tabs from the last desktop session. Untitled scratch buffers are always
   *  locally draft-backed so Notepad-style notes survive relaunch. */
  restoreSession: boolean;
  /** Persist local renderer & native diagnostic logs (loads/errors) on device; this toggle controls
   *  whether diagnostics are written at all. Read by diagnostics.ts & native log gate. */
  diagnostics: boolean;
  /** Check for updates automatically while the app is running. Installs still require user action. */
  autoCheckUpdates: boolean;
  /** LEGACY legal-gate acceptance receipt. The receipt now lives in the host's native store; these
   *  four fields are no longer written and are only read by the one-time native import. Delete in a
   *  later release. */
  legalAcceptanceVersion: string;
  /** Canonical UTC instant (`new Date().toISOString()`), e.g. "2026-07-17T09:41:12.345Z". */
  legalAcceptedAt: string;
  legalEligibilityBasis: "individual" | "enterprise" | null;
  legalMaterialSha256: string;
}

const DEFAULTS: Settings = {
  // New installs follow the system: light in light mode, dark grey in dark.
  themeId: "auto",
  primaryAccentId: null,
  secondaryAccentId: null,
  customPrimary: null,
  customSecondary: null,
  fontFamily: "newsreader",
  fontSizePx: 16,
  sourceFontSizePx: 12,
  lineHeight: 1.7,
  readingWidthPx: 700,
  readingWidthMode: "column",
  markdownReadingWidthPx: MARKDOWN_READING_DEFAULTS.markdownReadingWidthPx,
  markdownFontSizePx: MARKDOWN_READING_DEFAULTS.markdownFontSizePx,
  markdownLineHeight: MARKDOWN_READING_DEFAULTS.markdownLineHeight,
  contrast: "normal",
  motion: "system",
  wordWrap: true,
  spellcheck: true,
  formatOnSave: false,
  markdownSafeHtml: false,
  autoSave: false,
  restoreSession: true,
  diagnostics: true,
  autoCheckUpdates: false,
  legalAcceptanceVersion: "",
  legalAcceptedAt: "",
  legalEligibilityBasis: null,
  legalMaterialSha256: "",
};

/** The boot cache in localStorage: a synchronous copy for first paint, written only after the native
 *  document commits and never authoritative. */
const STORE_KEY = SETTINGS_DOCUMENT_KEY;

/** Set when diagnostics are turned off but the boot cache cannot be written. Mirrors
 *  diagnostics.ts, which reads it before the cache. */
const DIAGNOSTICS_OFF_KEY = "vr.diagnostics.off";

/** The top-level keys of the native settings document: the fields of `Settings`. */
const SETTINGS_KEYS = Object.keys(DEFAULTS);

function parseSettingsDocument(stored: SettingsValues): Settings {
  const parsed = { ...stored } as Partial<Settings>;
  // Unknown or removed ids land on a shipped theme (the default for light) rather than resolving
  // to a missing preset.
  parsed.themeId = parsed.themeId === "auto" ? "auto" : (knownThemeId(parsed.themeId) ?? defaultThemeId("light"));
  const merged = { ...DEFAULTS, ...parsed };
  // Clamp the persisted measure so a corrupt or hand-edited payload can't lay out an absurd column.
  merged.readingWidthPx = Math.min(
    1100,
    Math.max(480, Number(merged.readingWidthPx) || DEFAULTS.readingWidthPx),
  );
  // Settings saved before the redesign carry a retired theme id and the old full-width default.
  const retiredTheme = typeof stored.themeId === "string" && stored.themeId in REMOVED_THEME_IDS;
  merged.readingWidthMode =
    retiredTheme || merged.readingWidthMode === "column" ? "column" : "full";
  Object.assign(merged, normalizeMarkdownReading(merged));
  merged.lineHeight = Math.min(
    READING_LINE_HEIGHT.max,
    Math.max(READING_LINE_HEIGHT.min, Number(merged.lineHeight) || DEFAULTS.lineHeight),
  );
  merged.sourceFontSizePx = Math.min(
    SOURCE_FONT_ZOOM.max,
    Math.max(SOURCE_FONT_ZOOM.min, Number(merged.sourceFontSizePx) || DEFAULTS.sourceFontSizePx),
  );
  merged.motion = merged.motion === "reduce" || merged.motion === "full" ? merged.motion : "system";
  return merged;
}

/** Removed preset ids → their replacement in the light and dark set. */
const REMOVED_THEME_IDS: Record<string, string> = {
  "viewright-paper": "suite-light",
  "black-grey": "suite-dark",
  "ink-copper": "suite-dark",
  "obsidian-iris": "suite-dark",
  "paper-ink": "suite-light",
  "daylight-slate": "suite-light",
  "parchment-sienna": "suite-light",
  "viewright-night": "suite-dark",
  "slate-amber": "suite-dark",
};

/** Resolve a persisted id to a shipped theme id, following the removed-id remaps. Null if unknown. */
function knownThemeId(id: unknown): string | null {
  if (typeof id !== "string") return null;
  const mapped = REMOVED_THEME_IDS[id] ?? id;
  return documentThemes().some((t) => t.id === mapped) ? mapped : null;
}

export function resolveTheme(settings: Settings): ThemePreset {
  if (settings.themeId === "auto") return themeById(defaultThemeId(prefersDark() ? "dark" : "light"));
  return themeById(settings.themeId);
}

/** One theme choice applies to shell and body together; kept as a separate export for call sites. */
export function resolveShellTheme(settings: Settings): ThemePreset {
  return resolveTheme(settings);
}

export function resolveAccentColors(settings: Settings): { primary: string; secondary: string } {
  const theme = resolveTheme(settings);
  const pick = (
    id: string | null,
    variable: "--copper" | "--accent-2",
    custom: string | null,
    fallback: string,
  ): string =>
    id != null && accentPresets().some((item) => item.id === id)
      ? (presetTokens(accentPreset(theme, variable), id)[variable] ?? fallback)
      : (custom ?? fallback);
  return {
    primary: pick(settings.primaryAccentId, "--copper", settings.customPrimary, theme.tokens.primary),
    secondary: pick(
      settings.secondaryAccentId,
      "--accent-2",
      settings.customSecondary,
      theme.tokens.secondary,
    ),
  };
}

/** Hover shade for an overridden accent: toward white in dark mode, toward black in light mode.
 *  Mixing replaces the old flat +/-10% channel shift (t chosen to land within a few levels of it
 *  for typical accents); non-hex values pass through unchanged as before. */
function shiftAccent(color: string, dark: boolean): string {
  if (!isHex(color)) return color;
  return dark ? mix(color, "#FFFFFF", 0.25) : mix(color, "#000000", 0.17);
}

/** Variables that also get a space-separated `-rgb` companion (`rgb(var(--ink-rgb) / 0.5)`).
 *  `applyTokens` writes them (`rgbCompanions`); a non-hex, non-rgb() custom colour gets "0 0 0". */
const RGB_VARS = [
  "--ink",
  "--reader-surface",
  "--reader-text",
  "--panel",
  "--panel-2",
  "--paper",
  "--muted",
  "--muted-2",
  "--copper",
  "--copper-hi",
  "--accent-2",
  "--danger",
  "--danger-hi",
  "--chrome",
  "--chrome-2",
  "--chrome-paper",
  "--chrome-muted",
  "--chrome-muted-2",
  "--chrome-hover",
] as const;

// The last-applied CSS custom props, read only by the boot-cache ink check below. Unchanged writes are
// skipped by `applyTokens` itself (`skipUnchanged`), so a zoom tick does not rewrite every theme var.
let lastAppliedVars: Record<string, string> | null = null;

function applySettings(settings: Settings) {
  const theme = resolveTheme(settings);
  const t = theme.tokens;
  const root = document.documentElement;

  const { primary, secondary } = resolveAccentColors(settings);
  const hasPrimaryOverride = settings.primaryAccentId != null || settings.customPrimary != null;
  const primaryHi = hasPrimaryOverride ? shiftAccent(primary, theme.mode === "dark") : t.primaryHi;

  const colors: Record<string, string> = {
    ...presetTokens(tokenPreset(theme)),
    "--copper": primary,
    "--copper-hi": primaryHi,
    "--accent-2": secondary,
  };
  const columnPx = globalReadingWidthPx(settings);
  const vars: Record<string, string> = {
    ...colors,
    "--doc-font": fontStackFor(settings.fontFamily),
    "--doc-size": `${settings.fontSizePx}px`,
    "--source-size": `${settings.sourceFontSizePx}px`,
    "--doc-leading": String(settings.lineHeight),
    "--doc-measure": columnPx === null ? "100cqi" : `${columnPx}px`,
    "--doc-fg":
      settings.contrast === "high" ? t.paper : `color-mix(in srgb, ${t.paper} 90%, transparent)`,
  };
  const previous = lastAppliedVars;
  applyTokens(vars, root, { skipUnchanged: true, rgbCompanions: RGB_VARS, rgbFallback: "0 0 0" });
  lastAppliedVars = vars;
  applyThemeAttribute(theme.mode, root);
  root.setAttribute("data-motion", settings.motion);
  applyMarkdownReadingVars(settings, root);
  // Remember the ink color so index.html can paint it before the bundle loads (no white flash).
  // Boot cache only (m10-boot-cache): never read back as a setting.
  if (previous?.["--ink"] !== vars["--ink"]) {
    try {
      localStorage.setItem(LAST_INK_KEY, t.ink);
    } catch {
      /* ignore */
    }
  }
}

/** Reading the boot cache never throws: storage can be blocked or hold a payload we cannot parse.
 *  Null when absent or not a JSON object. */
function readBootCache(): SettingsValues | null {
  try {
    const raw = localStorage.getItem(STORE_KEY);
    if (raw == null) return null;
    const parsed: unknown = JSON.parse(raw);
    return typeof parsed === "object" && parsed !== null && !Array.isArray(parsed)
      ? (parsed as SettingsValues)
      : null;
  } catch {
    return null;
  }
}

function writeBootCache(values: SettingsValues): void {
  try {
    localStorage.setItem(STORE_KEY, JSON.stringify(values));
    localStorage.removeItem(DIAGNOSTICS_OFF_KEY);
  } catch {
    // Turning diagnostics off must still hold at the next start: drop the stale copy (it still says
    // on; an absent copy reads as on) and leave the flag that diagnostics.ts reads first.
    if (values.diagnostics !== false) return;
    try {
      localStorage.removeItem(STORE_KEY);
      localStorage.setItem(DIAGNOSTICS_OFF_KEY, "1");
    } catch {
      /* ignore */
    }
  }
}

function parseSettings(values: SettingsValues): SettingsValues {
  return { ...parseSettingsDocument(values) };
}

interface Ctx {
  settings: Settings;
  update: (patch: Partial<Settings>) => void;
  /** Like `update`, but commits to the native store first and rejects, leaving state untouched, unless the committed document holds the change. */
  updateAsync: (patch: Partial<Settings>) => Promise<void>;
  reset: () => void;
}

/** A theme change clears the per-slot overrides so the new theme shows as chosen. */
function effectiveChange(change: Partial<Settings>): Partial<Settings> {
  return "themeId" in change
    ? {
        primaryAccentId: null,
        secondaryAccentId: null,
        customPrimary: null,
        customSecondary: null,
        ...change,
      }
    : change;
}

const SettingsContext = createContext<Ctx | null>(null);

export function SettingsProvider({ children }: { children: React.ReactNode }) {
  // First paint comes from the boot cache; the native document replaces it as soon as it loads.
  const { backend, initial, commitDurably } = useMemo(() => {
    // The store reloads (one read, no write) when its backend reports a change, which is how a
    // durable commit made outside the store's own optimistic `patch` reaches its state.
    const changeHandlers = new Set<(keys: string[]) => void>();
    let lastCommitted: SettingsValues | null = null;
    let values: SettingsValues | undefined;
    const cached = readBootCache();
    if (cached) {
      try {
        values = parseSettings(cached);
      } catch {
        /* unreadable cache: start from defaults; the native document is read next */
      }
    }
    // The settings bridge (null outside the native webview). Wrapped to keep the document each
    // commit answered with: `commitDurably` checks it holds the change.
    const bridge = nativeSettingsBackend();
    const native: SettingsBackend | null = bridge && {
      ...bridge,
      patch: async (patch, expectedRevision) => {
        const committed = await bridge.patch(patch, expectedRevision);
        lastCommitted = committed.values;
        return committed;
      },
    };
    const inner = createSettingsBackend(
      {
        native,
        parse: parseSettings,
        readCache: readBootCache,
        writeCache: writeBootCache,
        keys: SETTINGS_KEYS,
      },
      values,
    );
    // The bridge's change event tells the store another writer committed; `changeHandlers` tells it
    // about this window's own durable commits (and stands in when there is no event).
    const backend: typeof inner = {
      ...inner,
      subscribe: async (handler) => {
        changeHandlers.add(handler);
        let off: (() => void) | undefined;
        try {
          off = await inner.subscribe?.(handler);
        } catch {
          /* the event is best effort: a failed subscription only loses other windows' changes */
        }
        return () => {
          changeHandlers.delete(handler);
          off?.();
        };
      },
    };
    /** One durable write that is not optimistic: resolves only when the native commit holds every
     *  key, and moves the store's state only after that. */
    const commitDurably = async (change: Partial<Settings>) => {
      const effective = effectiveChange(change);
      lastCommitted = null;
      await inner.patch(effective as SettingsValues);
      if (lastCommitted !== null) {
        const stored: SettingsValues = lastCommitted;
        for (const [key, wanted] of Object.entries(effective)) {
          const durable = stored[key];
          const same =
            wanted === null || wanted === undefined
              ? durable === undefined || durable === null
              : JSON.stringify(durable) === JSON.stringify(wanted);
          if (!same) throw new Error("Your settings could not be saved.");
        }
      }
      for (const handler of [...changeHandlers]) handler(Object.keys(effective));
    };
    return {
      initial: values ? { values, revision: 0 } : undefined,
      backend,
      commitDurably,
    };
  }, []);
  const store = useRkSettings(backend, { initial });
  const { values, patch, error, clearError } = store;
  const settings = useMemo(() => ({ ...DEFAULTS, ...values }) as Settings, [values]);

  useEffect(() => {
    applySettings(settings);
  }, [settings]);

  // A failed native read or commit is shown to the user; the store has already rolled the change back.
  useEffect(() => {
    if (!error) return;
    toast(error, "error");
    clearError();
  }, [error, clearError]);

  // Re-apply when the OS theme flips and we're on "auto".
  useEffect(() => {
    if (settings.themeId !== "auto") return;
    return onPrefersDarkChange(() => applySettings(settings));
  }, [settings]);

  // The store's own `patch` is optimistic and resolves even when its write fails, and the first-run
  // gate derives from that state, so the durable path commits once through the backend and lets
  // the store reload (no second write). A failed commit rejects with state untouched and no store
  // toast: the caller owns the single error surface.
  const updateAsync = commitDurably;
  const { readingWidthMode } = settings;
  const update = useCallback(
    (change: Partial<Settings>) => {
      // Ordinary updates keep the shared store's own behaviour: optimistic state, rollback and the
      // error toast on a failed write.
      // The reading column is forced only while a retired theme id is saved, so a theme change saves
      // the width in use with it; otherwise the page would fall back to the old full width.
      const kept = change.themeId === undefined ? change : { readingWidthMode, ...change };
      void patch(effectiveChange(kept));
    },
    [patch, readingWidthMode],
  );
  const reset = useCallback(() => {
    // Reset restores preferences only; the legal acceptance receipt is a record, not a preference,
    // so resetting must not send the user back through the first-run agreement gate.
    const {
      legalAcceptanceVersion: _version,
      legalAcceptedAt: _at,
      legalEligibilityBasis: _basis,
      legalMaterialSha256: _sha,
      ...preferences
    } = DEFAULTS;
    void patch(preferences);
  }, [patch]);

  const value = useMemo<Ctx>(
    () => ({ settings, update, updateAsync, reset }),
    [settings, update, updateAsync, reset],
  );
  return <SettingsContext.Provider value={value}>{children}</SettingsContext.Provider>;
}

export function useSettings(): Ctx {
  const ctx = useContext(SettingsContext);
  if (!ctx) throw new Error("useSettings must be used within SettingsProvider");
  return ctx;
}
