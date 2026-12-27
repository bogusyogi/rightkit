// The auto-lock controller of a browser vault. It locks the session after a period with no input in this tab, when the page
// resumes past that period, when the page is hidden or restored from the back-forward cache, and when another tab locks.
// The app decides what locking means (it ends its own exposures and drops its keys in `lockHere`); this file decides when.
// The cross-tab message carries the word "lock" and nothing else.

/** Default idle auto-lock timeout for browser vaults (5 minutes). */
export const DEFAULT_AUTO_LOCK_MS = 5 * 60_000;

export interface AutoLockOptions {
  /** Lock after this long with no input in this tab. Defaults to `DEFAULT_AUTO_LOCK_MS` (5 minutes). */
  readonly idleMs?: number;
  /** How often the idle check runs. Defaults to 15 seconds. */
  readonly checkEveryMs?: number;
  /** The BroadcastChannel that carries the lock between tabs. Every tab of one vault passes the same name. */
  readonly channel: string;
  /** Whether the session is unlocked right now. Nothing is locked while it is not. */
  readonly isUnlocked: () => boolean;
  /**
   * Lock this tab. The app ends the exposure of anything it showed, then terminates its vault worker, so keys and the search
   * index are discarded. Called with an empty reason on page hide and on a lock from another tab.
   */
  readonly lockHere: (reason: string) => void;
  /** The notice the app shows when the idle timeout locks the session. */
  readonly idleReason: string;
}

export interface AutoLock {
  /** Record activity. The app calls it on each command and on each unlock. */
  touch(): void;
  /** Lock this tab and tell every other tab on the channel to lock. */
  lockEverywhere(reason?: string): void;
  /** Remove every listener and close the channel. */
  dispose(): void;
}

const ACTIVITY = ["pointerdown", "keydown", "wheel", "touchstart"] as const;

/** Start the controller. It runs until `dispose`. */
export function startAutoLock(options: AutoLockOptions): AutoLock {
  const idleMs = options.idleMs ?? DEFAULT_AUTO_LOCK_MS;
  let last = Date.now();
  const touch = (): void => { last = Date.now(); };
  const expired = (): boolean => Date.now() - last > idleMs;

  const channel: BroadcastChannel | undefined = typeof BroadcastChannel === "undefined" ? undefined : new BroadcastChannel(options.channel);

  function lockEverywhere(reason = ""): void {
    options.lockHere(reason);
    channel?.postMessage("lock");
  }

  const check = (): void => {
    if (options.isUnlocked() && expired()) lockEverywhere(options.idleReason);
  };
  const onVisible = (): void => { if (!document.hidden) check(); };
  const onPageHide = (): void => options.lockHere("");
  const onPageShow = (e: PageTransitionEvent): void => { if (e.persisted) options.lockHere(""); else check(); };
  const timer = window.setInterval(check, options.checkEveryMs ?? 15_000);

  ACTIVITY.forEach((name) => window.addEventListener(name, touch, { passive: true }));
  document.addEventListener("visibilitychange", onVisible);
  window.addEventListener("pagehide", onPageHide);
  window.addEventListener("pageshow", onPageShow);
  if (channel) channel.onmessage = (m: MessageEvent<unknown>) => { if (m.data === "lock") options.lockHere(""); };

  return {
    touch,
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
