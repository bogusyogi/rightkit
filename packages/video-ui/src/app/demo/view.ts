/** What a demo-mode host shows for a session state, and its one-at-a-time button actions. */
import { useState } from "react";
import { demoErrorMessage, type DemoBundle, type DemoState } from "./bindings.js";

export function demoView(state: DemoState, hasConsent: boolean) {
  /** A session is armed, recording or stopping: stop and kill are offered. */
  const live = state.phase === "armed" || state.phase === "recording" || state.phase === "stopping";
  /** The last recording's result is due. */
  const finished = Boolean(state.bundle) && (state.phase === "sealed" || state.phase === "killed" || state.phase === "idle");
  return {
    live,
    finished,
    stopping: state.phase === "stopping",
    showMessage: Boolean(state.message) && !live && !hasConsent && !finished,
  };
}

/** A recording is good only when it is complete and its check passed. */
export const demoBundleOk = (bundle: DemoBundle) => bundle.state === "complete" && bundle.verified;

export function useDemoAction(fallbackMessage: string) {
  const [error, setError] = useState<string | null>(null);
  const [busy, setBusy] = useState(false);
  const run = async (action: () => Promise<unknown>) => {
    setBusy(true);
    setError(null);
    try {
      await action();
    } catch (e) {
      setError(demoErrorMessage(e, fallbackMessage));
    } finally {
      setBusy(false);
    }
  };
  return { busy, error, run };
}
