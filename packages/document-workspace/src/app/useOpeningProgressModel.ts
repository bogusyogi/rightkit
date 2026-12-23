import { useEffect, useState } from "react";

/** Delay before the indicator appears, so fast opens never flash a progress bar. */
export const OPENING_PROGRESS_DELAY_MS = 300;

/** True once a load that is still running has lasted `delayMs`. */
export function useOpeningProgressModel(delayMs: number) {
  const [visible, setVisible] = useState(false);

  useEffect(() => {
    setVisible(false);
    const timer = window.setTimeout(() => setVisible(true), delayMs);
    return () => window.clearTimeout(timer);
  }, [delayMs]);

  return visible;
}
