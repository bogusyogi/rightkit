// The one piece of state that holds a secret: a login captured on submit, waiting for the person to send it to the app.
// Memory only (never chrome.storage, never a file), bound to one tab and one origin, dropped after PENDING_TTL_MS, on
// navigation to another origin, on tab close, on a lockdown or an unconfirmed lockdown, and when the host goes away.
// Pure: the caller passes a monotonic time in milliseconds.

export const PENDING_TTL_MS = 120_000;

export interface Captured {
  origin: string;
  username: string;
  password: string;
  at: number;
}

export class PendingStore {
  #byTab = new Map<number, Captured>();

  set(tabId: number, captured: Captured): void {
    this.#byTab.set(tabId, captured);
  }

  // The capture for a tab, if it is still alive at `now` and still for `origin`. An expired one, or one for another
  // origin, is dropped on the way and reads as nothing.
  get(tabId: number, now: number, origin: string): Captured | null {
    const found = this.#byTab.get(tabId);
    if (!found) return null;
    if (!(now >= found.at) || now - found.at >= PENDING_TTL_MS || found.origin !== origin) {
      this.#byTab.delete(tabId);
      return null;
    }
    return found;
  }

  drop(tabId: number): boolean {
    return this.#byTab.delete(tabId);
  }

  // A top-frame navigation committed. A capture never follows the person to another origin.
  navigated(tabId: number, newOrigin: string | null): boolean {
    const found = this.#byTab.get(tabId);
    if (!found || (newOrigin !== null && newOrigin === found.origin)) return false;
    return this.#byTab.delete(tabId);
  }

  // Everything, at once. Returns the tabs that held one, so their badges can be cleared.
  clear(): number[] {
    const tabs = Array.from(this.#byTab.keys());
    this.#byTab.clear();
    return tabs;
  }

  get size(): number {
    return this.#byTab.size;
  }

  // Tabs whose capture has expired at `now`.
  expired(now: number): number[] {
    const out: number[] = [];
    for (const [tabId, found] of this.#byTab) {
      if (!(now >= found.at) || now - found.at >= PENDING_TTL_MS) out.push(tabId);
    }
    return out;
  }
}
