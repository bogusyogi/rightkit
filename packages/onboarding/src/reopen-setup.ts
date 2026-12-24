// Opening setup again from outside it: on a start where the agreement is not accepted, and when the person asks to run
// setup once more. The port, the event name and the window that opens are the host's. Imports `react`.
import { useEffect, useRef } from "react";
import { restartOnboardingSetup } from "./Onboarding.js";
import { legalReceiptAccepted } from "./receipt-acceptance.js";
import type { LegalReceiptPort, SettingsBackend, SettingsRevision, SettingsValues } from "./types.js";

/** Opens setup unless the shell holds a receipt for the current agreement; an unreadable receipt is no receipt. */
export async function openSetupUnlessAccepted(receipt: LegalReceiptPort, open: () => Promise<unknown>): Promise<void> {
  const accepted = await legalReceiptAccepted(receipt).catch(() => false);
  if (!accepted) await open();
}

export interface RerunSetupOptions {
  settings: SettingsBackend<SettingsRevision>;
  /** Values written with the reset progress. */
  alongside?: SettingsValues;
  /** Clears the host's own "setup finished" flag. */
  markNotDone(): Promise<unknown>;
  open(): Promise<unknown>;
}

/** Starts setup again from its first step: progress reset, the finished flag cleared, the window opened. */
export async function rerunSetup({ settings, alongside, markNotDone, open }: RerunSetupOptions): Promise<void> {
  await restartOnboardingSetup({ settings, existingProgress: { firstStep: 1, resetStepProgress: true }, alongside });
  await markNotDone();
  await open();
}

/** Launch at login is wanted and Windows has not granted the startup entry, so it still needs the person. */
export const startupStillNeeded = (windows: boolean, wanted: boolean, startup: { status: string } | undefined): boolean =>
  windows && wanted && startup !== undefined && startup.status !== "granted";

export interface ReopenableSetupOptions {
  receipt: LegalReceiptPort;
  /** The window event that asks for setup again. */
  event: string;
  open(): Promise<unknown>;
  /** Built at the time of the request, so it carries the current wording. */
  rerun(): RerunSetupOptions;
}

/** Opens setup on mount when the agreement is not accepted, and runs it again on the host's event. Failures are ignored. */
export function useReopenableSetup(options: ReopenableSetupOptions): void {
  const latest = useRef(options);
  latest.current = options;
  useEffect(() => {
    void openSetupUnlessAccepted(latest.current.receipt, () => latest.current.open()).catch(() => {});
  }, []);
  useEffect(() => {
    const again = () => void rerunSetup(latest.current.rerun()).catch(() => {});
    window.addEventListener(options.event, again);
    return () => window.removeEventListener(options.event, again);
  }, [options.event]);
}
