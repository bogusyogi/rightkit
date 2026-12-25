/** What a demo-mode host shows for a session state, and its one-at-a-time button actions. */
import { useEffect, useState } from "react";
import { demoCatalog, demoErrorMessage, type DemoBundle, type DemoCatalogItem, type DemoState } from "./bindings.js";

const isLive = (state: DemoState) => state.phase === "armed" || state.phase === "recording" || state.phase === "stopping";

/** A session is live or waiting on consent: another cannot start and the last recording cannot be discarded. */
export const demoActive = (state: DemoState) => isLive(state) || state.phase === "awaiting_consent";

export function demoView(state: DemoState, hasConsent: boolean) {
  /** A session is armed, recording or stopping: stop and kill are offered. */
  const live = isLive(state);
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

/** The apps demo mode can record, the first one selected. A catalog that cannot be read is empty. */
export function useDemoCatalog() {
  const [catalog, setCatalog] = useState<DemoCatalogItem[]>([]);
  const [app, setApp] = useState("");
  useEffect(() => {
    demoCatalog()
      .then((items) => {
        setCatalog(items);
        setApp((current) => current || items[0]?.id || "");
      })
      .catch(() => setCatalog([]));
  }, []);
  return { catalog, app, setApp };
}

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
