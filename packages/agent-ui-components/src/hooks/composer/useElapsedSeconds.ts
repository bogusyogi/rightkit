import { useEffect, useState } from "react";

/** Whole seconds since `running` became true; 0 while it is false. */
export function useElapsedSeconds(running: boolean): number {
  const [startedAt, setStartedAt] = useState<number | null>(null);
  const [elapsedSeconds, setElapsedSeconds] = useState(0);
  useEffect(() => {
    if (running && startedAt === null) setStartedAt(Date.now());
    if (!running && startedAt !== null) {
      setStartedAt(null);
      setElapsedSeconds(0);
    }
  }, [running, startedAt]);
  useEffect(() => {
    if (!running || startedAt === null) return;
    const tick = window.setInterval(() => {
      setElapsedSeconds(Math.max(0, Math.floor((Date.now() - startedAt) / 1000)));
    }, 1000);
    return () => window.clearInterval(tick);
  }, [running, startedAt]);
  return elapsedSeconds;
}
