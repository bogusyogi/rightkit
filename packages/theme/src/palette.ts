/**
 * Derives the suite's `--rk-*` tokens and the resolved colours from a host's palette. Pure: hex in, strings out.
 * The host owns its palettes, fonts, storage keys and shape taste (radius, drop shadows); this module owns the
 * fallbacks, the split-chrome rule, the 4.5:1 text rule and the status inks.
 */
import { ensureContrast, luminance, mix, readableOn } from "./color.js";

export type PaletteMode = "light" | "dark";

/** A palette a host states. The first ten fields are required; `surfaces`, `button` and `chrome` are optional. */
export interface ThemePalette {
  background: string; // canvas
  panel: string; // bars and sidebar
  panelRaised: string; // elevated surfaces (menus, popovers)
  text: string; // primary text
  muted: string; // secondary text
  faint: string; // metadata and disabled text
  line: string; // borders
  accent: string; // active states, focus, accent buttons
  accentHover: string; // accent on hover
  secondary: string; // sparing second accent
  accentText?: string; // text and icons on the accent
  button?: { fill?: string; text?: string }; // primary button when it is not the accent
  surfaces?: { sheet?: string; card?: string; mist?: string; hush?: string; line2?: string; tint?: string };
  /** Split theme (dark frame, light content). Present means split. Fields fall back to the palette above. */
  chrome?: { text?: string; muted?: string; raised?: string; line?: string };
}

/** Status inks per mode. Each ink is adjusted to 4.5:1 on every surface it can sit on (star: 3:1). */
export type StatusName = "danger" | "success" | "warning" | "star";

/** The host's status inks and shape taste. Shape defaults are neutral: square corners, no drop shadow, no scrim. */
export interface PaletteShape {
  radius?: string; // --rk-radius, default "0px"
  scrim?: { light: string; dark: string }; // --rk-scrim, default transparent
  /** Drop part of --rk-pop, after the 1px line2 ring. Omitted means ring only. */
  pop?: { light: string; dark: string };
  status: Record<StatusName, { light: string; dark: string }>;
}

/** The named colours a host may build its own variable names from. */
export interface PaletteColours {
  frame: string; // window frame (titlebar) colour, also --rk-chrome
  panel: string; // sidebar and bars, the palette's panel
  card: string;
  sheet: string; // the panel the content sits on
  mist: string;
  hush: string;
  tint: string;
  line: string;
  line2: string;
  text: string;
  muted: string;
  faint: string;
  accent: string;
  accentHover: string;
  accentText: string;
  secondary: string;
  buttonFill: string;
  buttonText: string;
  chromeText: string;
  chromeMuted: string;
  chromeDim: string;
  chromeAccent: string;
  chromeRaised: string;
  chromeMist: string;
  chromeLine: string;
  star: string;
  successInk: string;
  successSoft: string;
  successBorder: string;
  warningInk: string;
  warningSoft: string;
  dangerInk: string;
  dangerSoft: string;
  dangerBorder: string;
  onDanger: string;
}

export interface PaletteTokens {
  mode: PaletteMode;
  resolved: PaletteColours;
  /** The shared `--rk-*` variables only. */
  tokens: Record<string, string>;
}

export function paletteTokens(palette: ThemePalette, shape: PaletteShape): PaletteTokens {
  const s = palette.surfaces ?? {};
  const chrome = palette.chrome ?? {};
  // A split theme pairs a dark frame (titlebar, sidebar) with light content.
  const split = palette.chrome !== undefined;
  const base = split ? palette.background : palette.panel;
  const sheet = s.sheet ?? (luminance(palette.background) < 0.2 ? palette.background : palette.panelRaised);
  const card = s.card ?? palette.panelRaised;
  const mode: PaletteMode = luminance(sheet) < 0.2 ? "dark" : "light";
  const dark = mode === "dark";
  const hush = s.hush ?? mix(sheet, palette.text, 0.04);
  const mist = s.mist ?? mix(base, palette.text, 0.08);
  const tint = s.tint ?? mix(sheet, palette.accent, 0.12);
  const line2 = s.line2 ?? mix(palette.line, dark ? "#FFFFFF" : "#000000", 0.1);
  const onSurfaces = [base, sheet, card, hush, mist, tint];
  // Text must reach 4.5:1 on every surface it can sit on, not only on the window background.
  const readable = (color: string, on: readonly string[] = onSurfaces, min = 4.5) =>
    on.reduce((adjusted, background) => ensureContrast(adjusted, background, min), color);

  const text = readable(palette.text);
  const muted = readable(palette.muted);
  const faint = readable(palette.faint);
  const accent = readable(palette.accent);
  const accentHover = readable(palette.accentHover);
  const accentText = palette.accentText ?? readableOn(accent, "#FFFFFF", "#1A1208");
  const buttonFill = palette.button?.fill ?? accent;
  const buttonText = palette.button?.text ?? accentText;

  const ink = (name: StatusName) => shape.status[name][mode];
  const status = (color: string) => {
    const soft = mix(sheet, color, 0.12);
    return { soft, ink: readable(color, [...onSurfaces, soft]) };
  };
  const red = status(ink("danger"));
  const green = status(ink("success"));
  const amber = status(ink("warning"));
  const star = readable(ink("star"), [sheet, hush, tint], 3);
  const dangerBorder = mix(sheet, red.ink, 0.4);
  const onDanger = readableOn(red.ink, "#FFFFFF", "#1A1208");

  const chromeRaised = chrome.raised ?? card;
  const chromeMist = split ? chromeRaised : mist;
  const onChrome = [palette.panel, chromeMist];
  const chromeText = readable(chrome.text ?? text, onChrome);
  const chromeMuted = readable(chrome.muted ?? muted, onChrome);
  const chromeDim = readable(chrome.muted ?? faint, onChrome);
  const chromeAccent = readable(palette.accent, onChrome);
  const chromeLine = chrome.line ?? palette.line;

  const scrim = shape.scrim?.[mode] ?? "#0000";
  const popDrop = shape.pop?.[mode];
  const pop = popDrop ? `0 0 0 1px ${line2}, ${popDrop}` : `0 0 0 1px ${line2}`;

  const resolved: PaletteColours = {
    frame: base,
    panel: palette.panel,
    card,
    sheet,
    mist,
    hush,
    tint,
    line: palette.line,
    line2,
    text,
    muted,
    faint,
    accent,
    accentHover,
    accentText,
    secondary: palette.secondary,
    buttonFill,
    buttonText,
    chromeText,
    chromeMuted,
    chromeDim,
    chromeAccent,
    chromeRaised,
    chromeMist,
    chromeLine,
    star,
    successInk: green.ink,
    successSoft: green.soft,
    successBorder: mix(sheet, green.ink, 0.35),
    warningInk: amber.ink,
    warningSoft: amber.soft,
    dangerInk: red.ink,
    dangerSoft: red.soft,
    dangerBorder,
    onDanger,
  };

  const tokens: Record<string, string> = {
    "--rk-accent": accent,
    "--rk-accent-ink": accentText,
    "--rk-accent-soft": tint,
    "--rk-focus": accent,
    "--rk-chrome": base,
    "--rk-plane": sheet,
    "--rk-elevated": card,
    "--rk-panel": card,
    "--rk-sunk": hush,
    "--rk-ink": text,
    "--rk-ink-2": muted,
    "--rk-ink-3": faint,
    "--rk-fill": mix(sheet, text, 0.05),
    "--rk-fill-2": mist,
    "--rk-fill-3": mix(sheet, text, 0.16),
    "--rk-wash-hover": `color-mix(in srgb, ${text} 5%, transparent)`,
    "--rk-wash-press": `color-mix(in srgb, ${text} 9%, transparent)`,
    "--rk-line": palette.line,
    "--rk-line-strong": line2,
    "--rk-hairline": palette.line,
    "--rk-sel": mist,
    "--rk-seg-on": dark ? mix(sheet, text, 0.2) : card,
    "--rk-ghost": card,
    "--rk-scrim": scrim,
    "--rk-pop": pop,
    "--rk-card": `0 0 0 1px ${palette.line}`,
    "--rk-radius": shape.radius ?? "0px",
    "--rk-bad": red.ink,
    "--rk-bad-soft": red.soft,
    "--rk-ok": green.ink,
    "--rk-ok-dot": green.ink,
    "--rk-ok-soft": green.soft,
    "--rk-success": green.ink,
    "--rk-success-soft": green.soft,
    "--rk-warn": amber.ink,
    "--rk-warn-dot": amber.ink,
    "--rk-warn-soft": amber.soft,
    "--rk-warning": amber.ink,
    "--rk-warning-bg": amber.soft,
    "--rk-star": star,
  };

  return { mode, resolved, tokens };
}
