// The auto-lock controller of a browser vault. It locks the session after a period with no input in this tab, when the page
// resumes past that period, when the page is hidden or restored from the back-forward cache, and when another tab locks.
// The app decides what locking means (it ends its own exposures and drops its keys in `lockHere`); this file decides when.
// The cross-tab message carries the word "lock" and nothing else.

/** Default idle auto-lock timeout for browser vaults (30 minutes). The rule itself is the wasm package's. */
export const DEFAULT_AUTO_LOCK_MS = 30 * 60_000;

/** The wasm package's `LockGuard`: owns both lock timing and session phase transitions in Rust. */
export interface LockGuardLike {
  event(event: string, nowMs: number): string | null | undefined;
  phase(): string;
  isUnlocked(): boolean;
  lockSeq(): number;
  sessionEvent(event: string): string;
}

export interface AutoLockOptions {
  /** `new LockGuard()` from the app's wasm package. */
  readonly guard: LockGuardLike;
  /** How often the idle check runs. Defaults to 15 seconds. */
  readonly checkEveryMs?: number;
  /** Whether the session is unlocked right now. The controller does not ask: `lockHere` leaves a locked page alone. */
  readonly isUnlocked: () => boolean;
  /** The BroadcastChannel that carries the lock between tabs. Every tab of one vault passes the same name. */
  readonly channel: string;
  /**
   * Lock this tab. The app ends the exposure of anything it showed, then terminates its vault worker, so keys and the search
   * index are discarded. Called with an empty reason on page hide and on a lock from another tab.
   */
  readonly lockHere: (reason: string) => void;
  /** The notice the app shows when the idle timeout locks the session. */
  readonly idleReason: string;
}

export interface AutoLock {
  /** Record activity. The app calls it on each command. */
  touch(): void;
  /** The worker is about to hold keys: the lock rules apply from here. */
  keysHeld(): void;
  /** Lock this tab and tell every other tab on the channel to lock. */
  lockEverywhere(reason?: string): void;
  /** Remove every listener and close the channel. */
  dispose(): void;
}

const ACTIVITY = ["pointerdown", "keydown", "wheel", "touchstart"] as const;

/** Start the controller. It runs until `dispose`. It carries events to the guard and decides nothing. */
export function startAutoLock(options: AutoLockOptions): AutoLock {
  const channel: BroadcastChannel | undefined = typeof BroadcastChannel === "undefined" ? undefined : new BroadcastChannel(options.channel);

  function feed(event: string): void {
    const reason = options.guard.event(event, Date.now());
    if (reason === null || reason === undefined) return;
    options.lockHere(reason === "idle" ? options.idleReason : "");
    if (reason === "idle") channel?.postMessage("lock");
  }

  function lockEverywhere(reason = ""): void {
    options.guard.event("lock", Date.now());
    options.lockHere(reason);
    channel?.postMessage("lock");
  }

  const touch = (): void => feed("activity");
  const onVisible = (): void => { if (!document.hidden) feed("tick"); };
  const onPageHide = (): void => feed("page_hidden");
  const onPageShow = (e: PageTransitionEvent): void => feed(e.persisted ? "page_hidden" : "tick");
  const timer = window.setInterval(() => feed("tick"), options.checkEveryMs ?? 15_000);

  ACTIVITY.forEach((name) => window.addEventListener(name, touch, { passive: true }));
  document.addEventListener("visibilitychange", onVisible);
  window.addEventListener("pagehide", onPageHide);
  window.addEventListener("pageshow", onPageShow);
  if (channel) channel.onmessage = (m: MessageEvent<unknown>) => { if (m.data === "lock") feed("other_tab"); };

  return {
    touch,
    keysHeld: () => feed("keys_held"),
    lockEverywhere,
    dispose(): void {
      ACTIVITY.forEach((name) => window.removeEventListener(name, touch));
      document.removeEventListener("visibilitychange", onVisible);
      window.removeEventListener("pagehide", onPageHide);
      window.removeEventListener("pageshow", onPageShow);
      window.clearInterval(timer);
      channel?.close();
    },
  };
}
