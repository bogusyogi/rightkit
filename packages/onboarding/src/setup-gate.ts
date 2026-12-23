import { useEffect, useRef, useState } from "react";

export type SetupPhase = "reading" | "setup" | "done";
export type SetupSurface = "legal" | "onboarding" | "app";

export interface SetupGateOptions {
  /** Whether the agreement is already accepted. A rejection counts as not accepted. */
  accepted: () => Promise<boolean>;
  setSurface: (surface: SetupSurface) => Promise<unknown>;
  /** Records completion. A rejection does not keep the gate up. */
  complete: () => Promise<unknown>;
}

/** First-run gate phases: render nothing while `reading`, onboarding in `setup`, the app when `done`. */
export function useSetupGate(options: SetupGateOptions) {
  const [phase, setPhase] = useState<SetupPhase>("reading");
  const [legalDone, setLegalDone] = useState(false);
  const optionsRef = useRef(options);
  optionsRef.current = options;

  useEffect(() => {
    let mounted = true;
    // An unreadable receipt is no receipt: the gate shows.
    optionsRef.current
      .accepted()
      .catch(() => false)
      .then((accepted) => {
        if (mounted) setPhase(accepted ? "done" : "setup");
      });
    return () => {
      mounted = false;
    };
  }, []);

  useEffect(() => {
    if (phase === "reading") return;
    const setupSurface = legalDone ? "onboarding" : "legal";
    const surface = phase === "done" ? "app" : setupSurface;
    void optionsRef.current.setSurface(surface).catch(() => undefined);
  }, [phase, legalDone]);

  const finish = async () => {
    await optionsRef.current.complete().catch(() => undefined);
    setPhase("done");
  };

  return { phase, legalDone, onLegalAccepted: () => setLegalDone(true), finish };
}
