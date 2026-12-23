// Which first-run gate a window renders: nothing until the settings are read, then setup, then the legal
// re-acceptance, then the app. Imports only `react`.
import { useCallback, useState } from "react";

export type SetupGate = "loading" | "onboarding" | "legal" | "ready";
export type SetupGateLegalVariant = "first-run" | "re-acceptance";

/** What the host read from its settings. */
export interface SetupGateReading {
  onboarded: boolean;
  /** The stored acceptance covers the current documents. */
  legalAccepted: boolean;
  /** Some earlier acceptance is stored, so a new one is a re-acceptance. */
  priorAcceptance: boolean;
}

/** `undefined` is "not read yet". Setup comes before the legal gate: setup has its own acceptance. */
export function setupGate(onboarded: boolean | undefined, legalAccepted: boolean | undefined): SetupGate {
  if (onboarded === undefined || legalAccepted === undefined) return "loading";
  if (!onboarded) return "onboarding";
  return legalAccepted ? "ready" : "legal";
}

export function useSetupGate() {
  const [onboarded, setOnboarded] = useState<boolean | undefined>(undefined);
  const [legalAccepted, setLegalAccepted] = useState<boolean | undefined>(undefined);
  const [legalVariant, setLegalVariant] = useState<SetupGateLegalVariant>("first-run");
  const read = useCallback((reading: SetupGateReading) => {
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
    gate: setupGate(onboarded, legalAccepted),
    onboarded,
    legalAccepted,
    legalVariant,
    read,
    completeOnboarding,
    acceptLegal,
  };
}
