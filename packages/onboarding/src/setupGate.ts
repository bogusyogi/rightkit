import { useEffect, useState } from "react";
import { isLegalAccepted, isStepSettled, onboardingStateKey } from "./Onboarding.js";
import type { PersistedOnboardingState, SettingsBackend, SettingsRevision } from "./types.js";

export interface SetupRequirements {
  requiredVersion?: string;
  requiredDocumentsHash?: string;
}

/**
 * True when the stored progress already covers what a startup would show: the current agreement and, with `licensing`,
 * the `license` step. Setting the whole setup aside does not settle the licence step here.
 */
export function isSetupComplete(
  state: PersistedOnboardingState | undefined,
  licensing: boolean,
  { requiredVersion, requiredDocumentsHash }: SetupRequirements = {},
): boolean {
  if (!state || !isLegalAccepted(state, requiredVersion, undefined, requiredDocumentsHash)) return false;
  return !licensing || isStepSettled({ ...state, skipped: false }, "license");
}

export type SetupGatePhase =
  | { kind: "loading" }
  | { kind: "setup" | "app"; licensing: boolean }
  | { kind: "error"; error: unknown };

export interface SetupGateSources {
  settings: Pick<SettingsBackend<SettingsRevision>, "load">;
  /** Whether licensing is configured in this build. */
  licensingEnabled: () => Promise<boolean>;
  requirements?: SetupRequirements;
}

/** Decides what a startup shows. It never rejects: a failed read is the `error` phase. */
export async function readSetupGate({ settings, licensingEnabled, requirements }: SetupGateSources): Promise<SetupGatePhase> {
  try {
    const licensing = await licensingEnabled();
    const state = (await settings.load()).values[onboardingStateKey()] as PersistedOnboardingState | undefined;
    return { kind: isSetupComplete(state, licensing, requirements) ? "app" : "setup", licensing };
  } catch (error) {
    return { kind: "error", error };
  }
}

/** `readSetupGate` once, on mount. `finish` moves from setup to the app. `sources` is read once. */
export function useSetupGate(sources: SetupGateSources) {
  const [phase, setPhase] = useState<SetupGatePhase>({ kind: "loading" });
  useEffect(() => {
    let live = true;
    void readSetupGate(sources).then((next) => { if (live) setPhase(next); });
    return () => { live = false; };
  }, []);
  const finish = () => setPhase((now) => (now.kind === "setup" ? { kind: "app", licensing: now.licensing } : now));
  return { phase, finish };
}
