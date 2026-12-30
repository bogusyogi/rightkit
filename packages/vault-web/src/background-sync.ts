// Background sync: one timer, set to what the wasm package's `SyncTimer` answers. When to sync, how long to wait after a
// failure and when to stop are its rules (`schedule.rs`); this file runs the pass the app gives it.

/** The wasm package's `SyncTimer`. */
export interface SyncTimerLike {
  start(nowMs: number): void;
  stop(): void;
  local_change(nowMs: number): void;
  begin(nowMs: number): boolean;
  finished(outcome: string, retryAfterSeconds: number | undefined, nowMs: number): void;
  next_in(nowMs: number): number | undefined;
}

export interface BackgroundSync {
  /** The vault opened and has a sync address. */
  start(): void;
  /** The vault locked. */
  stop(): void;
  /** Something was saved or deleted here. */
  changed(): void;
}

/** `run` makes one pass and names its outcome, as `SyncOutcome`; a throw counts as a failed pass. */
export function createBackgroundSync(timer: SyncTimerLike, run: () => Promise<string>): BackgroundSync {
  let handle: ReturnType<typeof setTimeout> | undefined;
  let generation = 0;

  function arm(): void {
    clearTimeout(handle);
    const wait = timer.next_in(Date.now());
    if (wait !== undefined) handle = setTimeout(() => void tick(), wait);
  }

  async function tick(): Promise<void> {
    if (!timer.begin(Date.now())) return arm();
    const mine = generation;
    let outcome = "failed";
    try {
      outcome = await run();
    } catch {
      // Retried on the timer's terms.
    }
    // A pass that outlived a stop must not report into the next session's schedule.
    if (mine !== generation) return;
    timer.finished(outcome, undefined, Date.now());
    arm();
  }

  return {
    start() {
      generation += 1;
      timer.start(Date.now());
      arm();
    },
    stop() {
      generation += 1;
      clearTimeout(handle);
      timer.stop();
    },
    changed() {
      timer.local_change(Date.now());
      arm();
    },
  };
}
