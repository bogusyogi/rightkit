// Which first-run gate a window renders: nothing until the settings are read, then setup, then the legal
// re-acceptance, then the app. Imports only `react`.
import { useCallback, useState } from "react";

export type FirstRunGate = "loading" | "onboarding" | "legal" | "ready";
export type FirstRunLegalVariant = "first-run" | "re-acceptance";

/** What the host read from its settings. */
export interface FirstRunReading {
  onboarded: boolean;
  /** The stored acceptance covers the current documents. */
  legalAccepted: boolean;
  /** Some earlier acceptance is stored, so a new one is a re-acceptance. */
  priorAcceptance: boolean;
}

/** `undefined` is "not read yet". Setup comes before the legal gate: setup has its own acceptance. */
export function firstRunGate(onboarded: boolean | undefined, legalAccepted: boolean | undefined): FirstRunGate {
  if (onboarded === undefined || legalAccepted === undefined) return "loading";
  if (!onboarded) return "onboarding";
  return legalAccepted ? "ready" : "legal";
}

export function useFirstRunGate() {
  const [onboarded, setOnboarded] = useState<boolean | undefined>(undefined);
  const [legalAccepted, setLegalAccepted] = useState<boolean | undefined>(undefined);
  const [legalVariant, setLegalVariant] = useState<FirstRunLegalVariant>("first-run");
  const read = useCallback((reading: FirstRunReading) => {
    setOnboarded(reading.onboarded);
    setLegalVariant(reading.priorAcceptance ? "re-acceptance" : "first-run");
    setLegalAccepted(reading.legalAccepted);
  }, []);
  /** Setup finished: it included the legal acceptance. */
  const completeOnboarding = useCallback(() => {
    setOnboarded(true);
    setLegalAccepted(true);
  }, []);
  const acceptLegal = useCallback(() => setLegalAccepted(true), []);
  return {
    gate: firstRunGate(onboarded, legalAccepted),
    onboarded,
    legalAccepted,
    legalVariant,
    read,
    completeOnboarding,
    acceptLegal,
  };
}
