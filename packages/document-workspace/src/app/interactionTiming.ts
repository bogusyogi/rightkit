/** Timings of what the user waits for. They carry durations only, never a path or any text. */

/** An activation later than this after the last press was not caused by it. */
const MAX_WAIT_MS = 10_000;
/** The shortest freeze worth a line in the log. */
export const BLOCKED_MIN_MS = 500;
const TICK_MS = 1_000;
/** A longer gap is the computer asleep, not a freeze. */
const MAX_BLOCKED_MS = 60_000;

/** Remembers when the user last pressed a button or a key, on `performance.now`'s clock. */
export function trackLastPress(target: Window = window) {
  let at: number | null = null;
  const note = (event: Event) => {
    at = event.timeStamp;
  };
  target.addEventListener("pointerdown", note, true);
  target.addEventListener("keydown", note, true);
  return {
    /** The press that led here, given once; null when there was none or it is too old. */
    take(now = performance.now()): number | null {
      const press = at;
      at = null;
      return press !== null && now - press <= MAX_WAIT_MS ? press : null;
    },
    stop() {
      target.removeEventListener("pointerdown", note, true);
      target.removeEventListener("keydown", note, true);
    },
  };
}

/** The freeze a late timer shows, or null. */
export function blockedFor(gapMs: number, tickMs = TICK_MS): number | null {
  const late = gapMs - tickMs;
  return late >= BLOCKED_MIN_MS && late <= MAX_BLOCKED_MS ? late : null;
}

/**
 * Reports every stretch in which the page could not react for `BLOCKED_MIN_MS` or more. Chromium
 * lists such tasks itself; WebKit does not, so there a timer that comes late shows them. A hidden
 * page's timers are slowed on purpose, so it is not measured.
 */
export function watchBlocked(report: (durationMs: number) => void): () => void {
  if (
    typeof PerformanceObserver !== "undefined" &&
    PerformanceObserver.supportedEntryTypes?.includes("longtask")
  ) {
    const observer = new PerformanceObserver((list) => {
      for (const task of list.getEntries()) {
        if (task.duration >= BLOCKED_MIN_MS) report(task.duration);
      }
    });
    observer.observe({ type: "longtask", buffered: true });
    return () => observer.disconnect();
  }
  let last: number | null = null;
  const timer = window.setInterval(() => {
    const now = performance.now();
    const blocked = last === null || document.hidden ? null : blockedFor(now - last);
    last = document.hidden ? null : now;
    if (blocked !== null) report(blocked);
  }, TICK_MS);
  return () => window.clearInterval(timer);
}
