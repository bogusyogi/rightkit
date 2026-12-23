/** The subset of the window object that idle scheduling needs. */
export type IdleHost = {
  requestIdleCallback?: (callback: () => void, options: { timeout: number }) => unknown;
};

/**
 * Run non-critical boot work after the browser is idle. Falls back to a zero-delay timer where
 * requestIdleCallback is missing, so the task still runs exactly once.
 */
export function runWhenIdle(task: () => void, host: IdleHost = globalThis, timeout = 2000): void {
  if (typeof host.requestIdleCallback === "function") {
    host.requestIdleCallback(task, { timeout });
    return;
  }
  setTimeout(task, 1);
}
