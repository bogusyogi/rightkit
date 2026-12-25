import { useCallback, useEffect, useMemo, useRef, useState, type ReactNode, type Ref } from "react";
import { LegalGate } from "@rightkit/legal-ui";
import { Button } from "@rightkit/react-shell/react";
import { cx } from "./ui.js";
import { licenseStep, modelsStep, permissionsStep, signInStep } from "./steps.js";
import type { EligibilityBasis, LegalAcceptanceRecord, LegalGateDocument, LegalStepConfig, OnboardingLabels, OnboardingProps, OnboardingResult, OnboardingStep, OnboardingStepContext, PersistedOnboardingState, SettingsBackend, SettingsRevision, SettingsValues } from "./types.js";

const KEY = "onboarding.state";
const INITIAL: PersistedOnboardingState = { version: 1, currentStep: 0, completed: [], skipped: false, legalAccepted: false };
const DEFAULT_LABELS: OnboardingLabels = { skip: "Set up later", skipStep: "Skip", back: "Back", continue: "Continue", finish: "Finish setup", loading: "Loading setup…" };

/** Same canonical-UTC rule as `@rightkit/legal` receipts: `Date#toISOString()` form, round-tripping unchanged. */
function isCanonicalUtc(value: unknown): value is string {
  if (typeof value !== "string" || !/^\d{4}-\d{2}-\d{2}T\d{2}:\d{2}:\d{2}\.\d{3}Z$/.test(value)) return false;
  const parsed = Date.parse(value);
  return Number.isFinite(parsed) && new Date(parsed).toISOString() === value;
}

/** @internal Validates one stored or returned acceptance record; `undefined` when it is not a well-formed record. */
export function readAcceptance(value: unknown): LegalAcceptanceRecord | undefined {
  if (!value || typeof value !== "object" || Array.isArray(value)) return undefined;
  const r = value as Partial<LegalAcceptanceRecord>;
  if (typeof r.version !== "string" || !r.version.trim()) return undefined;
  if (typeof r.documentsHash !== "string" || !r.documentsHash.trim()) return undefined;
  if (!isCanonicalUtc(r.acceptedAt)) return undefined;
  if (r.eligibilityBasis !== "individual" && r.eligibilityBasis !== "enterprise") return undefined;
  return { version: r.version, documentsHash: r.documentsHash, acceptedAt: r.acceptedAt, eligibilityBasis: r.eligibilityBasis };
}

/** @internal Normalises the persisted `onboarding.state` value. */
export function readState(value: unknown): PersistedOnboardingState {
  if (!value || typeof value !== "object") return INITIAL;
  const candidate = value as Partial<PersistedOnboardingState>;
  const legalAcceptance = readAcceptance(candidate.legalAcceptance);
  // A present receipt is authoritative, including when it is malformed. Keep the
  // legacy boolean only for state written before the receipt field existed.
  const hasStoredAcceptance = Object.prototype.hasOwnProperty.call(candidate, "legalAcceptance");
  return {
    version: 1,
    currentStep: typeof candidate.currentStep === "number" && candidate.currentStep >= 0 ? Math.floor(candidate.currentStep) : 0,
    completed: Array.isArray(candidate.completed) ? candidate.completed.filter((x): x is string => typeof x === "string") : [],
    skipped: candidate.skipped === true,
    legalAccepted: legalAcceptance !== undefined || (!hasStoredAcceptance && candidate.legalAccepted === true),
    eligibilityBasis: legalAcceptance?.eligibilityBasis ?? (candidate.eligibilityBasis === "individual" || candidate.eligibilityBasis === "enterprise" ? candidate.eligibilityBasis : undefined),
    ...(legalAcceptance ? { legalAcceptance } : {}),
    ...(candidate.legalReopened === true ? { legalReopened: true } : {}),
    ...(Array.isArray(candidate.skippedSteps) ? { skippedSteps: candidate.skippedSteps.filter((x): x is string => typeof x === "string") } : {}),
  };
}

/**
 * Replace the acceptance in `state` with the one from the app's receipt (`undefined`: not accepted). A `historical` record
 * (`HistoricalLegalReceipt`) is kept as the acceptance for the re-acceptance variant but never counts as accepted: it is
 * flagged reopened, so the gate shows again and the setup progress is left alone.
 */
function withReceipt(state: PersistedOnboardingState, record: LegalAcceptanceRecord | undefined, historical = false): PersistedOnboardingState {
  const { legalAcceptance: _drop, eligibilityBasis: _basis, ...rest } = state;
  void _drop; void _basis;
  if (!record) return { ...rest, legalAccepted: false };
  if (historical) return { ...rest, legalAccepted: false, legalReopened: true, eligibilityBasis: record.eligibilityBasis, legalAcceptance: record };
  return { ...rest, legalAccepted: true, eligibilityBasis: record.eligibilityBasis, legalAcceptance: record };
}

/** True when a `LegalReceiptPort.read()` value is a historical receipt (`{ record, current: false }`). */
function isHistoricalReceipt(value: unknown): value is { record: unknown; current: false } {
  return typeof value === "object" && value !== null && !Array.isArray(value) && "record" in value && (value as { current?: unknown }).current === false;
}

/** True when the stored acceptance satisfies the host's requirement. */
export function isLegalAccepted(
  state: PersistedOnboardingState,
  requiredVersion?: string,
  custom?: (state: PersistedOnboardingState) => boolean,
  requiredDocumentsHash?: string,
): boolean {
  // A reopened agreement (`reopenLegalAcceptance`) is not accepted until the user agrees again, whatever the host's check says.
  if (state.legalReopened === true) return false;
  // The receipt rules always apply; a host's `custom` check can only narrow them, never replace
  // them (finding F09: before 0.6.13 a custom check returned before the hash, version and
  // timestamp rules, so a host check could accept a stale or malformed receipt).
  if (!receiptSatisfies(state, requiredVersion, requiredDocumentsHash)) return false;
  if (!custom) return true;
  try {
    return custom(state) === true;
  } catch {
    // A failing host check is not an acceptance.
    return false;
  }
}

function receiptSatisfies(state: PersistedOnboardingState, requiredVersion?: string, requiredDocumentsHash?: string): boolean {
  // A stored record whose timestamp is not canonical UTC is not an acceptance,
  // even when the host passes no version/hash requirement (same rule as legal receipts).
  if (state.legalAcceptance !== undefined && !isCanonicalUtc(state.legalAcceptance.acceptedAt)) return false;
  // A host that supplies the documents' hash is asking for the text itself to be what was accepted:
  // a changed text re-prompts even when the version string did not move.
  if (requiredDocumentsHash !== undefined && state.legalAcceptance?.documentsHash !== requiredDocumentsHash) return false;
  if (requiredVersion !== undefined) return state.legalAcceptance?.version === requiredVersion;
  // With no version or hash requirement a recorded acceptance is still required: a bare legacy
  // `legalAccepted` flag carries no version, time or basis, so it re-prompts once (as re-acceptance).
  return state.legalAcceptance !== undefined;
}

/**
 * True when the setup step `stepId` is settled in a persisted onboarding state: the step is completed or skipped, or the
 * whole setup was set aside ("Set up later", `skipped: true`). Reads the raw persisted value, so callers need no cast.
 * Missing or malformed input is false; it never throws. Which steps gate an app stays with the app.
 */
export function isStepSettled(state: unknown, stepId: string): boolean {
  try {
    if (typeof state !== "object" || state === null || typeof stepId !== "string") return false;
    const candidate = state as Partial<PersistedOnboardingState>;
    if (candidate.skipped === true) return true;
    const completed = Array.isArray(candidate.completed) && candidate.completed.includes(stepId);
    const skipped = Array.isArray(candidate.skippedSteps) && candidate.skippedSteps.includes(stepId);
    return completed || skipped;
  } catch {
    return false;
  }
}

/**
 * Restarts setup at its first step while keeping its legal receipt.
 *
 * Hosts with a separate flow draft can update that draft in the same patch. The
 * `existingProgress` variant keeps fields it doesn't reset and leaves absent
 * progress absent. It also allows going to a step without clearing its history.
 */
export async function restartOnboardingSetup({
  settings,
  existingProgress,
  alongside = {},
}: {
  settings: SettingsBackend<SettingsRevision>;
  existingProgress?: { firstStep: number; resetStepProgress: boolean };
  alongside?: SettingsValues;
}): Promise<void> {
  const key = onboardingStateKey();
  const snapshot = await settings.load();
  const saved = snapshot.values[key];
  if (!existingProgress) {
    const state = readState(saved);
    await settings.patch({
      ...alongside,
      [key]: {
        ...state,
        currentStep: 0,
        skipped: false,
        skippedSteps: [],
        completed: state.completed.filter((id) => id === "legal"),
      },
    }, snapshot.revision);
    return;
  }
  const patch = { ...alongside };
  if (saved && typeof saved === "object" && !Array.isArray(saved)) {
    patch[key] = {
      ...saved,
      currentStep: existingProgress.firstStep,
      skipped: false,
      ...(existingProgress.resetStepProgress ? { completed: [], skippedSteps: [] } : {}),
    };
  }
  if (Object.keys(patch).length > 0) await settings.patch(patch, snapshot.revision);
}

/** FNV-1a fallback when SubtleCrypto is unavailable. */
function fnv(text: string): string {
  let h = 0x811c9dc5;
  for (let i = 0; i < text.length; i += 1) { h ^= text.charCodeAt(i); h = Math.imul(h, 0x01000193) >>> 0; }
  return `fnv1a:${h.toString(16).padStart(8, "0")}`;
}

async function hashDocuments(documents: readonly { title: string; url?: string }[]): Promise<string> {
  const text = JSON.stringify(documents.map((d) => [d.title, d.url ?? ""]));
  try {
    const subtle = globalThis.crypto?.subtle;
    if (subtle) {
      const digest = await subtle.digest("SHA-256", new TextEncoder().encode(text));
      return `sha256:${[...new Uint8Array(digest)].map((b) => b.toString(16).padStart(2, "0")).join("")}`;
    }
  } catch { /* fall through */ }
  return fnv(text);
}

export function onboardingStateKey(): string { return KEY; }

function TitleStrip({ titlebar, dragRegion }: { titlebar?: ReactNode; dragRegion?: boolean }) {
  if (!titlebar && !dragRegion) return null;
  return <div className="rk-onboarding__titlebar" data-testid="onboarding-titlebar" {...(dragRegion ? { "data-tauri-drag-region": "" } : {})}>{titlebar}</div>;
}

function NoticeList({ documents }: { documents: readonly LegalGateDocument[] }) {
  if (!documents.length) return <p className="rk-onboarding__muted">No notices to show.</p>;
  return <ul className="rk-onboarding__notices">{documents.map((d) => <li key={d.title}>{d.onOpen ? <button type="button" onClick={d.onOpen}>{d.title}</button> : d.url ? <a href={d.url} target="_blank" rel="noreferrer">{d.title}</a> : d.title}</li>)}</ul>;
}

export function Onboarding({ settings, legal, legalMode = "gate", appName, steps = [], permissions, models, license, signIn, receiptDocuments, onLegalAccepted, onComplete, onSkip, className, layout = "window", requiredVersion, requiredDocumentsHash, isAccepted, documentsHash, beforeLegalGate, requireModel, autoStartDownload, shouldAutoStart, onModelsStepEnter, modelsIntro, allowSkip = true, titlebar, dragRegion, legalDragRegion = false, legalReceipt, labels: labelOverrides, frame = "rail", density = "default", trafficLightInset = false, bounded = false, theme, rootRef }: OnboardingProps) {
  if (legalMode === "gate" && !legal) throw new Error("Onboarding: `legal` is required when legalMode is \"gate\"");
  const L: OnboardingLabels = { ...DEFAULT_LABELS, ...labelOverrides };
  const gated = legalMode === "gate";
  /** Leading steps the user cannot navigate to: the Agreement stand-in in gate mode. */
  const lead = gated ? 1 : 0;
  const [state, setState] = useState<PersistedOnboardingState | null>(null);
  const [saving, setSaving] = useState(false);
  const [error, setError] = useState<string | null>(null);
  const [readyMap, setReadyMap] = useState<Record<string, boolean>>({});
  /** The latest readiness, for the finish gate: it runs after awaits, when the closure's map may be old. */
  const latestReady = useRef(readyMap);
  latestReady.current = readyMap;
  const [gateCleared, setGateCleared] = useState(false);
  /** One auto-start per mount, even when the models step unmounts (Back/Next) or the step list is rebuilt. */
  const modelsStarted = useRef(false);
  /** Values passed to `ctx.setResult`, keyed by step id; handed to `onComplete`. */
  const stepResults = useRef<Record<string, unknown>>({});
  const [continuing, setContinuing] = useState(false);
  const [legalCallbackPending, setLegalCallbackPending] = useState(false);
  /** The user agreed on this mount; with no other step, nothing is drawn while the callbacks run and after. */
  const [agreed, setAgreed] = useState(false);
  const legalCallbackLock = useRef(false);
  /** A receipt the native service already created for this agreement when saving the settings failed; a retry reuses it instead of stamping a second one. */
  const createdReceipt = useRef<{ key: string; record: LegalAcceptanceRecord } | null>(null);
  /** Persists a patch; throws when the settings backend rejects it. */
  const persist = useCallback(async (patch: Partial<PersistedOnboardingState>) => {
    setSaving(true); setError(null);
    const next = { ...(state ?? INITIAL), ...patch };
    try {
      const snap = await settings.patch({ [KEY]: next });
      setState(readState(snap.values[KEY]));
    } catch (e) {
      setError(e instanceof Error ? e.message : String(e));
      throw e;
    } finally { setSaving(false); }
  }, [settings, state]);
  /** Like `persist` but reports success as a boolean; the failure is already visible via `error`. */
  const save = useCallback(async (patch: Partial<PersistedOnboardingState>): Promise<boolean> => {
    try { await persist(patch); return true; } catch { return false; }
  }, [persist]);
  const saveStep = useCallback(async (patch: Partial<PersistedOnboardingState>): Promise<void> => { await save(patch); }, [save]);
  useEffect(() => {
    let live = true;
    void (async () => {
      try {
        const loaded = readState((await settings.load()).values[KEY]);
        if (!legalReceipt) { if (live) setState(loaded); return; }
        // The app's receipt is the source of truth for acceptance; an unreadable receipt counts as none.
        let record: LegalAcceptanceRecord | undefined;
        let historical = false;
        try {
          const value: unknown = await legalReceipt.read();
          if (isHistoricalReceipt(value)) { record = readAcceptance(value.record); historical = record !== undefined; }
          else record = readAcceptance(value);
        } catch { record = undefined; historical = false; }
        if (live) setState(withReceipt(loaded, record, historical));
      } catch (e) { if (live) setError(e instanceof Error ? e.message : String(e)); }
    })();
    return () => { live = false; };
  }, [settings, legalReceipt]);

  const builtins = useMemo<OnboardingStep[]>(() => [
    ...(gated ? [{ id: "legal", label: "Agreement", title: "Review agreement", skippable: false, render: () => <p className="rk-onboarding__muted">Agreement accepted.</p> }] : []),
    ...(legalMode === "notice" ? [{ id: "notice", label: "Notice", title: "Notices", skippable: false, render: () => <NoticeList documents={legal?.documents ?? []} /> }] : []),
    ...(permissions ? [permissionsStep(permissions)] : []),
    ...(models ? [modelsStep(models, { required: requireModel, autoStartDownload, shouldAutoStart, onModelsStepEnter, intro: modelsIntro, startGuard: modelsStarted })] : []),
    ...(license ? [licenseStep(license)] : []),
    ...(signIn ? [signInStep(signIn)] : []),
    ...steps,
  ], [gated, legalMode, legal?.documents, license, signIn, models, permissions, steps, requireModel, autoStartDownload, shouldAutoStart, onModelsStepEnter, modelsIntro]);
  const activeState = state ?? INITIAL;
  const accepted = !gated || isLegalAccepted(activeState, requiredVersion, isAccepted, requiredDocumentsHash);
  const needsGate = state !== null && !accepted;
  // The agreement gate does not depend on the saved step: until it is accepted, the active step is the first.
  // Once accepted, the Agreement step (index 0) is never shown again when other steps exist.
  const index = !accepted ? 0 : builtins.length > lead ? Math.max(lead, Math.min(activeState.currentStep, builtins.length - 1)) : 0;
  const active = builtins[index];
  const activeId = active?.id ?? "";
  /** The step on screen now; an `onContinue` that resolves after the step changed is stale. */
  const activeIdRef = useRef(activeId);
  activeIdRef.current = activeId;
  const setReady = useCallback((ready: boolean) => setReadyMap((m) => m[activeId] === ready ? m : { ...m, [activeId]: ready }), [activeId]);
  useEffect(() => {
    if (!needsGate) { setGateCleared(false); return; }
    if (gateCleared) return;
    let live = true;
    void (async () => { try { await beforeLegalGate?.(); } catch (e) { if (live) setError(e instanceof Error ? e.message : String(e)); } if (live) setGateCleared(true); })();
    return () => { live = false; };
  }, [needsGate, gateCleared, beforeLegalGate]);

  const setResult = useCallback((value: unknown) => { stepResults.current[activeId] = value; }, [activeId]);
  const context: OnboardingStepContext = { state: activeState, settings, setState: saveStep, permissions, models, license, signIn, ready: readyMap, setReady, setResult, advance: () => advanceFromStep() };
  const canContinue = active?.canContinue ? active.canContinue(context) : true;
  const runCallback = async (callback: (() => void | Promise<void>) | undefined) => {
    try { await callback?.(); } catch (e) { setError(e instanceof Error ? e.message : String(e)); }
  };
  const resultOf = (completed: string[], skipped: string[]): OnboardingResult => ({ completed, skipped, steps: { ...stepResults.current } });
  /** Marks `mark.completed` done or `mark.skipped` skipped (never both), then moves to `nextIndex`; completing the last step calls `onComplete`. */
  const markAndMove = async (nextIndex: number, mark: { completed?: string; skipped?: string } = {}) => {
    const previousSkipped = activeState.skippedSteps ?? [];
    // A step is completed or skipped, never both: a skip removes an earlier completion of the same step.
    const completedBase = activeState.completed.filter((id) => id !== mark.skipped);
    const completed = mark.completed && !completedBase.includes(mark.completed) ? [...completedBase, mark.completed] : completedBase;
    const skippedBase = previousSkipped.filter((id) => id !== mark.completed);
    const skippedSteps = mark.skipped && !skippedBase.includes(mark.skipped) ? [...skippedBase, mark.skipped] : skippedBase;
    if (nextIndex >= builtins.length) {
      if (await save({ completed, skippedSteps, currentStep: Math.max(0, builtins.length - 1), skipped: false })) {
        const unmet = builtins.find((step) => step.finishRefusal && !latestReady.current[step.id]);
        if (unmet?.finishRefusal) setError(unmet.finishRefusal);
        else await runCallback(() => onComplete(resultOf(completed, skippedSteps)));
      }
      return;
    }
    await save({ completed, skippedSteps, currentStep: nextIndex, skipped: false });
  };
  /**
   * `context.advance`: completes the step that was on screen when this context was built and moves to the next one, as Continue
   * does without the `onContinue` veto. A no-op once another step is on screen (Back, the rail), so a late call never moves the user.
   */
  const advanceFromStep = async () => {
    if (!active || activeIdRef.current !== active.id) return;
    await markAndMove(index + 1, { completed: active.id });
  };
  /** Primary button: runs the step's `onContinue` veto first; `false` or a throw keeps the step. */
  const advance = async () => {
    if (active.onContinue) {
      const stepId = active.id;
      setContinuing(true); setError(null);
      let proceed = true;
      try { proceed = (await active.onContinue(context)) !== false; } catch (e) { if (activeIdRef.current === stepId) setError(e instanceof Error ? e.message : String(e)); return; } finally { setContinuing(false); }
      // The step changed while onContinue was awaited: discard this completion rather than move or save from stale state.
      if (!proceed || activeIdRef.current !== stepId) return;
    }
    await markAndMove(index + 1, { completed: active.id });
  };
  const rootClass = cx(
    "rk-onboarding",
    layout === "contained" && "rk-onboarding--contained",
    bounded && "rk-onboarding--bounded",
    density === "compact" && "rk-onboarding--compact",
    trafficLightInset && "rk-onboarding--lights",
    frame === "card" && "rk-onboarding--card",
    frame === "eyebrow" && "rk-onboarding--eyebrow",
    className,
  );
  const themeAttr = theme ? { "data-theme": theme } : {};
  const divRef = rootRef as Ref<HTMLDivElement> | undefined;
  // Legal is the only step and it is accepted: there is no step to frame. Blank after agreeing; a Finish button
  // when a callback failed, or when setup is mounted already accepted.
  if (gated && builtins.length === 1 && state && !needsGate) {
    if (legalCallbackPending || (agreed && !error)) return <div ref={divRef} className={rootClass} {...themeAttr} aria-busy="true"><TitleStrip titlebar={titlebar} dragRegion={legalDragRegion} /></div>;
    return <main ref={rootRef} className={rootClass} {...themeAttr} data-testid="onboarding"><TitleStrip titlebar={titlebar} dragRegion={dragRegion} />{error ? <p className="rk-onboarding__error" role="alert">{error}</p> : null}<Button variant="primary" disabled={saving} onClick={() => void markAndMove(1, { completed: "legal" })}>{L.finish}</Button></main>;
  }
  if (legalCallbackPending && !needsGate) return <div ref={divRef} className={rootClass} {...themeAttr} aria-busy="true"><TitleStrip titlebar={titlebar} dragRegion={legalDragRegion} /><p className="rk-onboarding__muted">{L.loading}</p></div>;
  if (error && !state) return <div ref={divRef} className={rootClass} {...themeAttr}><p className="rk-onboarding__error" role="alert">{error}</p><Button onClick={() => window.location.reload()}>Retry</Button></div>;
  if (state && !active) return <main ref={rootRef} className={rootClass} {...themeAttr} data-testid="onboarding"><p className="rk-onboarding__muted">Nothing to set up.</p><Button variant="primary" onClick={() => void runCallback(() => onComplete(resultOf(activeState.completed, activeState.skippedSteps ?? [])))}>{L.finish}</Button></main>;
  if (!state || !active) return <div ref={divRef} className={rootClass} {...themeAttr} aria-busy="true"><p className="rk-onboarding__muted">{L.loading}</p></div>;
  if (needsGate) {
    if (!gateCleared) return <div ref={divRef} className={rootClass} {...themeAttr} aria-busy="true"><TitleStrip titlebar={titlebar} dragRegion={legalDragRegion} /><p className="rk-onboarding__muted">{L.loading}</p></div>;
    if (!legal) return null;
    const reacceptance = activeState.legalAccepted || activeState.legalAcceptance !== undefined;
    /** Records the acceptance and returns the record to mirror into the settings state. A throw keeps the gate closed. */
    const recordAcceptance = async (gate: LegalStepConfig, basis: EligibilityBasis): Promise<LegalAcceptanceRecord> => {
      const version = requiredVersion ?? "1";
      const hash = documentsHash ?? requiredDocumentsHash ?? await hashDocuments(gate.documents);
      if (onLegalAccepted && requiredDocumentsHash !== undefined && hash !== requiredDocumentsHash) {
        throw new Error("The legal receipt does not match the agreement that was shown.");
      }
      if (legalReceipt?.create) {
        // Native path: the service stamps the time and stores the receipt; nothing is built in the renderer.
        const key = [version, hash, basis].join("\n");
        if (createdReceipt.current?.key === key) return createdReceipt.current.record;
        const declared = receiptDocuments ?? gate.documents.map((d) => ({ title: d.title, ...(d.url ? { url: d.url } : {}) }));
        const created = readAcceptance(await legalReceipt.create({ version, documentsHash: hash, documents: declared, eligibilityBasis: basis, surface: "first_run" }));
        if (!created) throw new Error("The legal receipt service returned an invalid record.");
        // Bind the response to the declaration sent and any independent required hash.
        if (created.eligibilityBasis !== basis || created.version !== version || created.documentsHash !== hash || (requiredDocumentsHash !== undefined && created.documentsHash !== requiredDocumentsHash)) {
          throw new Error("The legal receipt does not match the agreement that was shown.");
        }
        createdReceipt.current = { key, record: created };
        return created;
      }
      // LEGACY: the renderer builds the record with the webview clock. Deprecated; implement `legalReceipt.create`.
      const record: LegalAcceptanceRecord = { version, documentsHash: hash, acceptedAt: new Date().toISOString(), eligibilityBasis: basis };
      if (onLegalAccepted && !readAcceptance(record)) throw new Error("The legal acceptance record is invalid.");
      if (legalReceipt) {
        if (!legalReceipt.write) throw new Error("The legal receipt can neither create nor write an acceptance.");
        await legalReceipt.write(record);
      }
      return record;
    };
    return <div ref={divRef} className={cx("rk-onboarding rk-onboarding--legal", layout === "contained" && "rk-onboarding--contained", className)} {...themeAttr} data-testid="onboarding-legal" data-variant={reacceptance ? "re-acceptance" : "first-run"}><TitleStrip titlebar={titlebar} dragRegion={legalDragRegion} /><LegalGate {...legal} layout={layout} variant={reacceptance ? "re-acceptance" : "first-run"} onQuit={() => void legal.onQuit?.()} onAgree={async ({ eligibilityBasis }) => {
      if (onLegalAccepted && legalCallbackLock.current) return;
      if (onLegalAccepted) { legalCallbackLock.current = true; setLegalCallbackPending(true); }
      // Set before the save: the save's own state update renders the accepted screen.
      setAgreed(true);
      try {
        let legalAcceptance: LegalAcceptanceRecord;
        try { legalAcceptance = await recordAcceptance(legal, eligibilityBasis); } catch (e) { setError(e instanceof Error ? e.message : String(e)); throw e; }
        const progress = reacceptance ? {} : { completed: ["legal"], currentStep: builtins.length > 1 ? 1 : 0 };
        await persist({ legalAccepted: true, legalReopened: false, eligibilityBasis, legalAcceptance, ...progress });
        createdReceipt.current = null;
        if (onLegalAccepted) await runCallback(() => onLegalAccepted(legalAcceptance, reacceptance));
        if (builtins.length === 1) await runCallback(() => onComplete(resultOf(["legal"], [])));
      } finally {
        if (onLegalAccepted) { legalCallbackLock.current = false; setLegalCallbackPending(false); }
      }
    }} /></div>;
  }
  const body: ReactNode = active.render(context);
  const blockedHint = typeof active.blockedHint === "function" ? active.blockedHint(context) : active.blockedHint;
  const continueLabel = (typeof active.continueLabel === "function" ? active.continueLabel(context) : active.continueLabel) ?? (index === builtins.length - 1 ? L.finish : L.continue);
  if (frame === "card") {
    // The HeardRight v5 frame: one centred card, the app name on top, a dot pager and no step rail.
    return <main ref={rootRef} className={rootClass} {...themeAttr} data-testid="onboarding" data-step-id={active.id} data-frame="card">
      <TitleStrip titlebar={titlebar} dragRegion={dragRegion} />
      <section className="rk-onboarding__main rk-onboarding__main--card">
        <div className="rk-onboarding__brand rk-onboarding__brand--card">{appName ?? legal?.appName}</div>
        <div className="rk-onboarding__frame">
          {active.title ? <h1>{active.title}</h1> : null}
          {active.description ? <p className="rk-onboarding__description">{active.description}</p> : null}
          <div className="rk-onboarding__content">{body}</div>
          {error ? <p className="rk-onboarding__error" role="alert">{error}</p> : null}
          <footer>
            <Button variant="secondary" disabled={index <= lead || saving || continuing} onClick={() => void save({ currentStep: index - 1 })}>{L.back}</Button>
            <nav className="rk-onboarding__dots" aria-label="Setup progress">{builtins.map((step, i) => <button key={step.id} type="button" className={cx("rk-onboarding__dot", i === index && "is-active", activeState.completed.includes(step.id) && "is-done")} aria-label={`Step ${i + 1}: ${step.label}`} aria-current={i === index ? "step" : undefined} disabled={(gated && i === 0 && builtins.length > 1) || continuing} onClick={() => { if (!continuing && i >= lead && (i <= index || canContinue)) void save({ currentStep: i }); }} />)}</nav>
            <span className="rk-onboarding__hint">{!canContinue && blockedHint ? blockedHint : null}</span>
            {allowSkip ? <Button variant="ghost" disabled={saving || continuing} onClick={() => { void save({ currentStep: index, skipped: true }).then((ok) => ok ? runCallback(onSkip) : undefined); }}>{L.skip}</Button> : null}
            {active.skippable ? <Button variant="ghost" disabled={saving || continuing} onClick={() => void markAndMove(index + 1, { skipped: active.id })}>{L.skipStep}</Button> : null}
            <Button variant="primary" disabled={saving || continuing || !canContinue} onClick={() => void advance()}>{continueLabel}</Button>
          </footer>
        </div>
      </section>
    </main>;
  }
  if (frame === "eyebrow") {
    return <main ref={rootRef} className={rootClass} {...themeAttr} data-testid="onboarding" data-step-id={active.id} data-frame="eyebrow">
      <TitleStrip titlebar={titlebar} dragRegion={dragRegion} />
      <section className="rk-onboarding__main rk-onboarding__main--eyebrow">
        <header><p className="rk-onboarding__eyebrow">Step {index + 1 - lead} of {builtins.length - lead}</p>{active.title ? <h1>{active.title}</h1> : null}{active.description ? <p className="rk-onboarding__description">{active.description}</p> : null}</header>
        <div className="rk-onboarding__content">{body}</div>
        {error ? <p className="rk-onboarding__error" role="alert">{error}</p> : null}
        <footer>
          <Button variant="secondary" disabled={index <= lead || saving || continuing} onClick={() => void save({ currentStep: index - 1 })}>{L.back}</Button>
          <span className="rk-onboarding__hint">{!canContinue && blockedHint ? blockedHint : null}</span>
          {allowSkip ? <Button variant="ghost" disabled={saving || continuing} onClick={() => { void save({ currentStep: index, skipped: true }).then((ok) => ok ? runCallback(onSkip) : undefined); }}>{L.skip}</Button> : null}
          {active.skippable ? <Button variant="ghost" disabled={saving || continuing} onClick={() => void markAndMove(index + 1, { skipped: active.id })}>{L.skipStep}</Button> : null}
          <Button variant="primary" disabled={saving || continuing || !canContinue} onClick={() => void advance()}>{continueLabel}</Button>
        </footer>
      </section>
    </main>;
  }
  return <main ref={rootRef} className={rootClass} {...themeAttr} data-testid="onboarding" data-step-id={active.id}>
    <TitleStrip titlebar={titlebar} dragRegion={dragRegion} />
    <aside className="rk-onboarding__rail"><div className="rk-onboarding__brand">{appName ?? legal?.appName}</div><nav aria-label="Setup progress">{builtins.map((step, i) => <button key={step.id} type="button" className={cx("rk-onboarding__step", i === index && "is-active", activeState.completed.includes(step.id) && "is-done")} aria-current={i === index ? "step" : undefined} disabled={(gated && i === 0 && builtins.length > 1) || continuing} onClick={() => { if (!continuing && i >= lead && (i <= index || canContinue)) void save({ currentStep: i }); }}><span>{activeState.completed.includes(step.id) ? "✓" : i + 1}</span>{step.label}</button>)}</nav></aside>
    <section className="rk-onboarding__main"><header><p className="rk-onboarding__eyebrow">Step {index + 1 - lead} of {builtins.length - lead}</p>{active.title ? <h1>{active.title}</h1> : null}{active.description ? <p className="rk-onboarding__description">{active.description}</p> : null}</header><div className="rk-onboarding__content">{body}</div>{error ? <p className="rk-onboarding__error" role="alert">{error}</p> : null}<footer>{allowSkip ? <Button variant="ghost" disabled={saving || continuing} onClick={() => { void save({ currentStep: index, skipped: true }).then((ok) => ok ? runCallback(onSkip) : undefined); }}>{L.skip}</Button> : null}{active.skippable ? <Button variant="ghost" disabled={saving || continuing} onClick={() => void markAndMove(index + 1, { skipped: active.id })}>{L.skipStep}</Button> : null}<span className="rk-onboarding__hint">{!canContinue && blockedHint ? blockedHint : null}</span><Button variant="secondary" disabled={index <= lead || saving || continuing} onClick={() => void save({ currentStep: index - 1 })}>{L.back}</Button><Button variant="primary" disabled={saving || continuing || !canContinue} onClick={() => void advance()}>{continueLabel}</Button></footer></section>
  </main>;
}
