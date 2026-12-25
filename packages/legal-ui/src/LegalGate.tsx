import { useId, useState, type CSSProperties, type ReactElement, type ReactNode } from "react";
import { LegalDocumentBody, type LegalContentFormat } from "./LegalDocumentBody.js";

export type LegalGateVariant = "first-run" | "re-acceptance";
export type { LegalContentFormat };
export type LegalGateEligibilityBasis = "individual" | "enterprise";

/**
 * Host-supplied colours and faces. The gate has no theme of its own and never forces light or
 * dark: it does not set `data-theme` or `color-scheme`, so native radios and checkboxes follow the
 * host's `data-theme` / `color-scheme`. Pass the host's current tokens (CSS values or
 * `var(--token)` references both work). Every field is optional; an omitted colour inherits from
 * the host (`bg` leaves the background transparent, `text` inherits `color`, the others derive from
 * the text colour or the platform accent).
 */
export interface LegalGateTheme {
  bg?: string;
  surface?: string;
  border?: string;
  text?: string;
  muted?: string;
  accent?: string;
  accentContrast?: string;
  /** Face of the publisher line and of the text wordmark. A host whose wordmark is drawn as outlines
   * passes that component as `heading` and needs no font file for it. */
  fontDisplay?: string;
  fontBody?: string;
}

type ResolvedTheme = Required<Omit<LegalGateTheme, "bg">> & { bg: string | undefined };

function resolveTheme(theme: LegalGateTheme | undefined): ResolvedTheme {
  return {
    bg: theme?.bg,
    text: theme?.text ?? "currentColor",
    surface: theme?.surface ?? "color-mix(in srgb, currentColor 6%, transparent)",
    border: theme?.border ?? "color-mix(in srgb, currentColor 25%, transparent)",
    muted: theme?.muted ?? "color-mix(in srgb, currentColor 68%, transparent)",
    accent: theme?.accent ?? "AccentColor",
    accentContrast: theme?.accentContrast ?? "AccentColorText",
    fontDisplay: theme?.fontDisplay ?? "inherit",
    fontBody: theme?.fontBody ?? "inherit",
  };
}

/** What `onAgree` receives. `version` and `manifestSha256` echo the props of the same name
 *  (undefined when the host passed none). `acceptedAt` is a UTC ISO-8601 string
 *  (`YYYY-MM-DDTHH:mm:ss.sssZ`) taken when the user pressed Agree; a retry after a failed save
 *  takes a fresh one. */
export interface LegalGateAgreement {
  version: string | undefined;
  acceptedAt: string;
  manifestSha256: string | undefined;
  eligibilityBasis: LegalGateEligibilityBasis;
}

/** Copy for the eligibility choice. Every field is optional; omitted ones keep the defaults. */
export interface LegalGateEligibilityLabels {
  /** Screen-reader legend of the radio group. Default "Who is this license for". */
  legend?: string;
  /**
   * Show the legend as visible text above the radios (class `rk-legal-gate__legend`) instead of
   * screen-reader only. Default false: the legend stays `rk-sr-only` and the markup is unchanged.
   */
  legendVisible?: boolean;
  individual?: { label?: string; description?: string };
  enterprise?: { label?: string; description?: string };
}

const DEFAULT_ELIGIBILITY_LABELS = {
  legend: "Who is this license for",
  individual: {
    label: "For myself",
    description: "One person, my own devices, including my own freelance work.",
  },
  enterprise: {
    label: "For an organization",
    description: "Seats are licensed under an Enterprise Order.",
  },
} as const;

export interface LegalGateDocument {
  title: string;
  /** Hosted copy, opened in a new window. */
  url?: string;
  /** Opens a bundled copy (for apps without a published legal site). Takes precedence over
   *  `content` and `url`. */
  onOpen?: () => void;
  /** Bundled document body, rendered inline by the gate (no host renderer needed). Used when
   *  `onOpen` is absent; takes precedence over `url`. */
  content?: string;
  /** How `content` is rendered. Default "markdown". `text` keeps the text verbatim. */
  contentFormat?: LegalContentFormat;
}

export interface LegalGateProps {
  /** Window-sized by default; use `contained` when the host sizes the gate surface. */
  layout?: "window" | "contained";
  /** Optional host tokens; see LegalGateTheme. */
  theme?: LegalGateTheme;
  appName: string;
  trustLine: string;
  documents: LegalGateDocument[];
  agreementStatement: string;
  variant: LegalGateVariant;
  /** Receives one object argument: `{ version, acceptedAt, manifestSha256, eligibilityBasis }`. */
  onAgree: (input: LegalGateAgreement) => void | Promise<void>;
  onQuit: () => void;
  /** Document-set version, echoed to `onAgree`. */
  version?: string;
  /** SHA-256 of the accepted manifest, echoed to `onAgree`. */
  manifestSha256?: string;
  /** Overrides the eligibility copy (defaults equal the built-in text). */
  eligibilityLabels?: LegalGateEligibilityLabels;
  /** Replaces the publisher lockup (the Orthic Labs mark and name). Absent: the default lockup.
   *  `null`: no lockup. It renders inside the centred lockup band; `parentLogoSrc` only affects the
   *  default lockup. */
  lockup?: ReactNode;
  /** Legal copy under the actions: the trading-name notice. Undefined keeps the default line (or
   *  `dbaLine` when that is set). A string replaces it. `false` hides it. The text is legal copy:
   *  hiding or replacing it is the app's decision, and the app owns the wording it ships. */
  tradingNameNotice?: string | false;
  /** Trading-name line rendered under the actions when `tradingNameNotice` is undefined.
   *  Superseded by `tradingNameNotice` whenever that prop is set. */
  dbaLine?: string;
  /** Overrides the built-in Orthic Labs mark with an image URL. The mark is
   * inlined by default (see OrthicMark) so no asset wiring is needed; pass this
   * only if a host must ship its own file. Note the on-disk
   * rightsuite/brand-assets marks are dark-background variants and will not
   * read on a light background. */
  parentLogoSrc?: string;
  /** Optional URL of the Tanker woff2. When provided, the component registers
   * an @font-face for family "Tanker" (weight 400) so the wordmarks render in
   * the locked suite face even if the host app hasn't loaded Tanker itself.
   * theme.fontDisplay must still list "Tanker" first for this to take effect. */
  wordmarkFontUrl?: string;
  /** Text of the primary button when idle. Default "Agree & continue". The pending state still
   *  reads "Saving…". */
  agreeLabel?: string;
  /** Renders the Quit button. Default true. */
  showQuit?: boolean;
  /** Text of the Quit button. Default "Quit". */
  quitLabel?: string;
  /** Small line above the heading (a ReactNode). Absent by default. */
  eyebrow?: ReactNode;
  /** Replaces the wordmark heading (a ReactNode). Absent keeps the app wordmark, with the
   *  "Right" suffix in the accent colour. A string renders as plain text in the display face.
   *  A drawn wordmark goes here, e.g. `Wordmark` from `@rightkit/platform-ui/react`, named
   *  `appName`; its accent can be `var(--rk-accent)`. */
  heading?: ReactNode;
  /** Renders the message shown when `onAgree` rejects or throws. Receives the rejection value.
   *  The result sits inside the same `role="alert"` container as the default text. Default: the
   *  generic "Couldn’t save your acceptance. Try again." */
  renderError?: (error: unknown) => ReactNode;
  /** Called with the rejection value when `onAgree` rejects or throws, before the error is shown.
   *  Use it for logging. A throw from this callback is not caught. */
  onError?: (error: unknown) => void;
  /** Rendered below the actions and any error message. Absent by default. */
  footer?: ReactNode;
  /** Window chrome content along the top (for frameless windows: caption controls on Windows). Absent by default. Rendered like
   *  `@rightkit/onboarding`'s titlebar, height `var(--rk-onboarding-titlebar-h, 32px)`. */
  titlebar?: ReactNode;
  /** Makes the titlebar strip a `data-tauri-drag-region`, so a frameless window can be moved. Default false. */
  dragRegion?: boolean;
}

const DEFAULT_AGREE_LABEL = "Agree & continue";
const DEFAULT_QUIT_LABEL = "Quit";
const DEFAULT_ERROR_TEXT = "Couldn’t save your acceptance. Try again.";

/** True for `undefined`, `null`, `false` and `""`: the ReactNode values that render nothing. */
function isEmptyNode(node: ReactNode): boolean {
  return node === undefined || node === null || node === false || node === "";
}

const DEFAULT_DBA_LINE = "Orthic Labs is a trading name of Rotten Hand LLC.";
/** Orthic Labs' own accent (tokens.json). The parent mark keeps it on every
 * app's gate — it is the publisher's color, not the product's. */
const ORTHIC_EMBER = "#FF5630";

/** The Orthic Labs mark: geometry copied verbatim from the canonical asset
 * (rightsuite/brand-assets/orthic-labs-mark.svg). That file strokes the frame in
 * cream (#F2EFE6) because it is the dark-background variant — on the gate's cream
 * base it disappears and leaves a floating ember corner. So the frame takes the
 * host's ink color while the corner stays Orthic's ember, which is the parent
 * brand's own accent and does not follow the app. Inlined rather than loaded:
 * the component must stay self-contained across five different app bundlers. */
function OrthicMark({ frameColor, size = 26 }: { frameColor: string; size?: number }): ReactElement {
  return (
    <svg
      viewBox="0 0 120 120"
      width={size}
      height={size}
      aria-hidden="true"
      focusable="false"
      style={{ display: "block", flex: "none" }}
    >
      <path
        d="M10 64V10H110V110H56"
        fill="none"
        stroke={frameColor}
        strokeWidth={24}
        strokeLinecap="butt"
        strokeLinejoin="miter"
      />
      <path
        d="M10 68V110H52"
        fill="none"
        stroke={ORTHIC_EMBER}
        strokeWidth={24}
        strokeLinecap="butt"
        strokeLinejoin="miter"
      />
    </svg>
  );
}

/** Splits a one-word CamelCase Right Suite wordmark ("HeardRight") into its
 * base and the trailing "Right" that carries the app's accent color. Falls
 * back to treating the whole name as the base if it doesn't end in "Right". */
function splitWordmark(appName: string): { base: string; suffix: string } {
  if (appName.endsWith("Right") && appName.length > "Right".length) {
    return { base: appName.slice(0, -"Right".length), suffix: "Right" };
  }
  return { base: appName, suffix: "" };
}

function hasDescription(description: string | undefined): description is string {
  return description !== undefined && description !== "";
}

function stripUndefined<T extends object>(value: T | undefined): Partial<T> {
  return Object.fromEntries(Object.entries(value ?? {}).filter(([, entry]) => entry !== undefined)) as Partial<T>;
}

let styleInjected = false;
function ensureStyle(): void {
  if (styleInjected || typeof document === "undefined") return;
  // Apps that import "@rightkit/legal-ui/legal-ui.css" (required under a strict style-src CSP,
  // which silently blocks injected <style> elements) need no injection.
  if (typeof getComputedStyle === "function" && getComputedStyle(document.documentElement).getPropertyValue("--rk-legal-ui-css").trim() === "1") {
    styleInjected = true;
    return;
  }
  styleInjected = true;
  const style = document.createElement("style");
  style.setAttribute("data-rightkit-legal-gate", "");
  style.textContent = `
.rk-legal-gate a { color: inherit; text-decoration: underline; text-decoration-color: currentColor; text-underline-offset: 3px; opacity: 0.72; transition: opacity 120ms ease, color 120ms ease; }
.rk-legal-gate a:hover { opacity: 1; }
.rk-legal-gate button { font: inherit; cursor: pointer; }
.rk-legal-gate button:disabled { cursor: not-allowed; }
.rk-legal-gate input[type="radio"],
.rk-legal-gate input[type="checkbox"] { accent-color: var(--rk-accent); width: 18px; height: 18px; flex: none; margin: 2px 0 0; }
.rk-legal-gate a:focus-visible,
.rk-legal-gate button:focus-visible,
.rk-legal-gate input:focus-visible { outline: 2px solid var(--rk-accent); outline-offset: 3px; border-radius: 3px; }
.rk-legal-gate__radio-row,
.rk-legal-gate__checkbox-row { display: flex; align-items: flex-start; gap: 12px; cursor: pointer; }
.rk-legal-gate__agree:not(:disabled):hover { filter: brightness(1.06); }
.rk-legal-gate__quit:hover { opacity: 1; text-decoration: underline; }
.rk-legal-gate .rk-sr-only { position: absolute; width: 1px; height: 1px; padding: 0; margin: -1px; overflow: hidden; clip: rect(0, 0, 0, 0); white-space: nowrap; border: 0; }
/* Two landscape rails: every Right Suite window is wider than it is tall, and
   HeardRight's is only 660x400 — a single stacked column does not fit and would
   scroll a contract. Left rail says who is asking; right rail is the decision. */
.rk-legal-gate__body { display: grid; grid-template-columns: minmax(0, 1fr) minmax(0, 1fr); column-gap: 48px; align-items: start; width: 100%; max-width: 780px; flex: none; }
.rk-legal-gate__rail { min-width: 0; }
.rk-legal-gate__dba { grid-column: 1 / -1; }
/* Below the two-rail threshold (narrow or resized-small windows) it stacks. */
@media (max-width: 640px) {
  .rk-legal-gate__body { grid-template-columns: minmax(0, 1fr); row-gap: 26px; max-width: 420px; }
}
.rk-legal-gate__doc { margin: 8px 0 4px; padding: 10px 12px; max-height: 240px; overflow: auto; font-size: 12.5px; line-height: 1.5; border: 1px solid color-mix(in srgb, currentColor 25%, transparent); border-radius: 6px; }
.rk-legal-gate__doc h2, .rk-legal-gate__doc h3, .rk-legal-gate__doc h4, .rk-legal-gate__doc h5, .rk-legal-gate__doc h6 { font-size: 13px; margin: 10px 0 4px; }
.rk-legal-gate__doc p, .rk-legal-gate__doc ul, .rk-legal-gate__doc ol { margin: 0 0 8px; }
.rk-legal-gate__doc ul, .rk-legal-gate__doc ol { padding-left: 20px; }
.rk-legal-gate__doc-text { margin: 0; white-space: pre-wrap; font: inherit; }
.rk-legal-gate__placeholder { background: color-mix(in srgb, currentColor 12%, transparent); border-radius: 3px; padding: 0 2px; color: inherit; }
.rk-legal-gate__titlebar { position: absolute; inset: 0 0 auto 0; z-index: 2; display: flex; align-items: center; height: var(--rk-onboarding-titlebar-h, 32px); padding: 0 12px; }
`;
  document.head.appendChild(style);
}

const injectedWordmarkFonts = new Set<string>();
function ensureWordmarkFont(url: string): void {
  if (typeof document === "undefined" || injectedWordmarkFonts.has(url)) return;
  injectedWordmarkFonts.add(url);
  // FontFace (CSSOM) is not subject to style-src, so this works under a strict CSP.
  if (typeof FontFace === "function" && document.fonts) {
    const face = new FontFace("Tanker", `url("${url}") format("woff2")`, { weight: "400", style: "normal", display: "swap" });
    document.fonts.add(face);
    void face.load().catch(() => {});
    return;
  }
  const style = document.createElement("style");
  style.setAttribute("data-rightkit-legal-gate-font", url);
  style.textContent = `@font-face { font-family: "Tanker"; src: url("${url}") format("woff2"); font-weight: 400; font-style: normal; font-display: swap; }`;
  document.head.appendChild(style);
}

export function LegalGate({
  layout = "window",
  theme: themeProp,
  appName,
  trustLine,
  documents,
  agreementStatement,
  variant,
  onAgree,
  onQuit,
  version,
  manifestSha256,
  eligibilityLabels,
  lockup,
  dbaLine = DEFAULT_DBA_LINE,
  tradingNameNotice,
  parentLogoSrc,
  wordmarkFontUrl,
  agreeLabel = DEFAULT_AGREE_LABEL,
  showQuit = true,
  quitLabel = DEFAULT_QUIT_LABEL,
  eyebrow,
  heading,
  renderError,
  onError,
  footer,
  titlebar,
  dragRegion = false,
}: LegalGateProps): ReactElement {
  const theme = resolveTheme(themeProp);
  const labels = {
    legend: eligibilityLabels?.legend ?? DEFAULT_ELIGIBILITY_LABELS.legend,
    legendVisible: eligibilityLabels?.legendVisible === true,
    individual: { ...DEFAULT_ELIGIBILITY_LABELS.individual, ...stripUndefined(eligibilityLabels?.individual) },
    enterprise: { ...DEFAULT_ELIGIBILITY_LABELS.enterprise, ...stripUndefined(eligibilityLabels?.enterprise) },
  };
  ensureStyle();
  if (wordmarkFontUrl) ensureWordmarkFont(wordmarkFontUrl);

  const [eligibilityBasis, setEligibilityBasis] = useState<LegalGateEligibilityBasis | null>(null);
  const [openDoc, setOpenDoc] = useState<number | null>(null);
  const [agreed, setAgreed] = useState(false);
  const [submitting, setSubmitting] = useState(false);
  const [submitError, setSubmitError] = useState<{ error: unknown } | null>(null);

  const headlineId = useId();
  const trustLineId = useId();
  const individualId = useId();
  const enterpriseId = useId();
  const agreeCheckboxId = useId();

  const { base, suffix } = splitWordmark(appName);
  const tradingNotice = tradingNameNotice === undefined ? dbaLine : tradingNameNotice;
  const canAgree = eligibilityBasis !== null && agreed && !submitting;
  const hasTitleStrip = !isEmptyNode(titlebar) || dragRegion;

  const handleAgree = async (): Promise<void> => {
    if (eligibilityBasis === null || !agreed || submitting) return;
    setSubmitError(null);
    setSubmitting(true);
    try {
      const acceptedAt = new Date().toISOString();
      await Promise.resolve(onAgree({ version, acceptedAt, manifestSha256, eligibilityBasis }));
    } catch (error) {
      setSubmitError({ error });
      onError?.(error);
    } finally {
      setSubmitting(false);
    }
  };

  const rootStyle: CSSProperties = {
    ["--rk-accent" as string]: theme.accent,
    // No colorScheme and no data-theme here: the host's theme decides, native controls follow it.
    ...(theme.bg === undefined ? {} : { background: theme.bg }),
    ...(themeProp?.text === undefined ? {} : { color: theme.text }),
    fontFamily: theme.fontBody,
    ...(layout === "window" ? { minHeight: "100vh" } : {}),
    width: "100%",
    display: "flex",
    flexDirection: "column",
    alignItems: "center",
    boxSizing: "border-box",
    padding: hasTitleStrip ? "calc(var(--rk-onboarding-titlebar-h, 32px) + 28px) 36px 24px" : "28px 36px 24px",
    position: "relative",
  };

  return (
    <div className="rk-legal-gate" style={rootStyle}>
      {hasTitleStrip ? (
        <div className="rk-legal-gate__titlebar" data-testid="legal-gate-titlebar" {...(dragRegion ? { "data-tauri-drag-region": "" } : {})}>{titlebar}</div>
      ) : null}
      {/* The lockup band is a flex spacer with the lockup centered inside it, and
          an equal spacer sits below the content — so the lockup lands midway
          between the top edge and the app wordmark at any window height, and the
          content stays optically centered. Adrian's placement, 2026-07-17. */}
      <div style={{ flex: "1 0 auto", display: "flex", alignItems: "center", minHeight: 40 }}>
        {/* The publisher lockup is page chrome, not form content, and is the ONLY
            centered element — the app wordmark below is left-aligned. */}
        <div
          className="rk-legal-gate__lockup"
          style={{ display: "flex", alignItems: "center", justifyContent: "center", gap: 10 }}
        >
          {lockup !== undefined ? lockup : (<>
          {parentLogoSrc ? (
            <img src={parentLogoSrc} alt="" aria-hidden="true" style={{ height: 24, width: "auto" }} />
          ) : (
            <OrthicMark frameColor={theme.text} size={24} />
          )}
          {/* Matches the mark's box height so the two read as one lockup. */}
          <div
            style={{
              fontFamily: theme.fontDisplay,
              fontSize: 24,
              letterSpacing: "0.06em",
              textTransform: "uppercase",
              color: theme.text,
              lineHeight: 1,
            }}
          >
            Orthic Labs
          </div>
          </>)}
        </div>
      </div>

      <form
        className="rk-legal-gate__body"
        aria-labelledby={headlineId}
        aria-describedby={trustLineId}
        onSubmit={(event) => {
          event.preventDefault();
          void handleAgree();
        }}
      >
        {/* Left rail: who is asking, and what they can read before agreeing. */}
        <div className="rk-legal-gate__rail">
          <header className="rk-legal-gate__wordmark" style={{ marginBottom: 14 }}>
            {isEmptyNode(eyebrow) ? null : (
              <div
                className="rk-legal-gate__eyebrow"
                style={{
                  fontFamily: theme.fontBody,
                  fontSize: 11,
                  lineHeight: 1.4,
                  letterSpacing: "0.06em",
                  textTransform: "uppercase",
                  color: theme.muted,
                  margin: "0 0 12px",
                }}
              >
                {eyebrow}
              </div>
            )}
            <h1
              id={headlineId}
              style={{
                fontFamily: theme.fontDisplay,
                fontWeight: 400,
                fontSize: variant === "first-run" ? 34 : 26,
                lineHeight: 1.06,
                letterSpacing: "-0.02em",
                margin: 0,
                textAlign: "left",
              }}
            >
              {heading !== undefined ? (
                heading
              ) : (
                <>
                  {base}
                  <span style={{ color: theme.accent }}>{suffix}</span>
                </>
              )}
            </h1>
          </header>

          {variant === "re-acceptance" ? (
            <p
              style={{
                fontFamily: theme.fontBody,
                fontSize: 14,
                lineHeight: 1.5,
                color: theme.text,
                margin: 0,
              }}
            >
              The terms below have changed. Agree to continue, or quit.
            </p>
          ) : null}

          <p
            id={trustLineId}
            style={{
              fontFamily: theme.fontBody,
              fontSize: 14,
              lineHeight: 1.55,
              color: theme.muted,
              margin: variant === "first-run" ? "0 0 22px" : "8px 0 22px",
            }}
          >
            {trustLine}
          </p>

          <nav aria-label={`${appName} legal documents`}>
            <ul style={{ listStyle: "none", margin: 0, padding: 0, display: "flex", flexDirection: "column", gap: 6 }}>
              {documents.map((document, index) => {
                const inline = !document.onOpen && document.content !== undefined;
                const expanded = inline && openDoc === index;
                return (
                  <li key={document.url ?? document.title}>
                    <a
                      href={document.onOpen || inline ? "#" : document.url}
                      target={document.onOpen || inline ? undefined : "_blank"}
                      rel={document.onOpen || inline ? undefined : "noreferrer"}
                      aria-expanded={inline ? expanded : undefined}
                      aria-controls={inline ? `${trustLineId}-doc-${index}` : undefined}
                      onClick={
                        document.onOpen
                          ? (event) => { event.preventDefault(); document.onOpen?.(); }
                          : inline
                            ? (event) => { event.preventDefault(); setOpenDoc(expanded ? null : index); }
                            : undefined
                      }
                      style={{ fontSize: 13.5 }}
                    >
                      {document.title}
                    </a>
                    {expanded ? (
                      <div
                        id={`${trustLineId}-doc-${index}`}
                        className="rk-legal-gate__doc"
                        role="region"
                        aria-label={document.title}
                        tabIndex={0}
                      >
                        <LegalDocumentBody content={document.content ?? ""} format={document.contentFormat ?? "markdown"} />
                      </div>
                    ) : null}
                  </li>
                );
              })}
            </ul>
          </nav>
        </div>

        {/* Right rail: the decision itself. */}
        <div className="rk-legal-gate__rail">
        <fieldset style={{ border: "none", padding: 0, margin: "0 0 16px" }}>
          {labels.legendVisible ? (
            <legend
              className="rk-legal-gate__legend"
              style={{ padding: 0, margin: "0 0 10px", fontSize: 13, fontWeight: 600, color: theme.text }}
            >
              {labels.legend}
            </legend>
          ) : (
            <legend className="rk-sr-only">{labels.legend}</legend>
          )}
          <div style={{ display: "flex", flexDirection: "column", gap: 11 }}>
            <label htmlFor={individualId} className="rk-legal-gate__radio-row">
              <input
                id={individualId}
                type="radio"
                name="rk-legal-gate-eligibility"
                value="individual"
                checked={eligibilityBasis === "individual"}
                onChange={() => setEligibilityBasis("individual")}
              />
              <span style={{ fontSize: 14, lineHeight: 1.4 }}>
                {labels.individual.label}
                {hasDescription(labels.individual.description) ? (
                  <>
                    <br />
                    <span style={{ color: theme.muted, fontSize: 12.5 }}>
                      {labels.individual.description}
                    </span>
                  </>
                ) : null}
              </span>
            </label>
            <label htmlFor={enterpriseId} className="rk-legal-gate__radio-row">
              <input
                id={enterpriseId}
                type="radio"
                name="rk-legal-gate-eligibility"
                value="enterprise"
                checked={eligibilityBasis === "enterprise"}
                onChange={() => setEligibilityBasis("enterprise")}
              />
              <span style={{ fontSize: 14, lineHeight: 1.4 }}>
                {labels.enterprise.label}
                {hasDescription(labels.enterprise.description) ? (
                  <>
                    <br />
                    <span style={{ color: theme.muted, fontSize: 12.5 }}>
                      {labels.enterprise.description}
                    </span>
                  </>
                ) : null}
              </span>
            </label>
          </div>
        </fieldset>

        <label htmlFor={agreeCheckboxId} className="rk-legal-gate__checkbox-row" style={{ marginBottom: 24 }}>
          <input
            id={agreeCheckboxId}
            type="checkbox"
            checked={agreed}
            onChange={(event) => setAgreed(event.target.checked)}
          />
          <span style={{ fontSize: 13.5, lineHeight: 1.5, color: theme.text }}>{agreementStatement}</span>
        </label>

        <div style={{ display: "flex", alignItems: "center", gap: 20 }}>
          <button
            type="submit"
            className="rk-legal-gate__agree"
            disabled={!canAgree}
            aria-busy={submitting || undefined}
            style={{
              background: theme.accent,
              color: theme.accentContrast,
              border: "none",
              borderRadius: 6,
              padding: "11px 22px",
              fontSize: 14,
              fontWeight: 600,
              opacity: canAgree ? 1 : 0.45,
            }}
          >
            {submitting ? "Saving…" : agreeLabel}
          </button>
          {showQuit ? (
            <button
              type="button"
              className="rk-legal-gate__quit"
              onClick={onQuit}
              style={{
                background: "transparent",
                border: "none",
                color: theme.muted,
                fontSize: 14,
                padding: "11px 4px",
              }}
            >
              {quitLabel}
            </button>
          ) : null}
        </div>

        {submitError ? (
          <div
            role="alert"
            data-rk-legal-gate-error=""
            style={{
              fontFamily: theme.fontBody,
              fontSize: 13.5,
              lineHeight: 1.5,
              color: theme.text,
              margin: "14px 0 0",
              padding: "10px 12px",
              border: `1px solid ${theme.border}`,
              borderRadius: 6,
              background: theme.surface,
            }}
          >
            {renderError ? renderError(submitError.error) : DEFAULT_ERROR_TEXT}
          </div>
        ) : null}

        {isEmptyNode(footer) ? null : (
          <div className="rk-legal-gate__footer" style={{ margin: "16px 0 0" }}>
            {footer}
          </div>
        )}

        {tradingNotice === false ? null : (
          <p
            className="rk-legal-gate__dba"
            style={{
              fontFamily: theme.fontBody,
              fontSize: 12,
              lineHeight: 1.6,
              color: theme.muted,
              margin: "20px 0 0",
            }}
          >
            {tradingNotice}
          </p>
        )}
        </div>
      </form>

      {/* Mirrors the lockup band so the content sits optically centered. */}
      <div style={{ flex: "1 0 auto", minHeight: 16 }} />
    </div>
  );
}
