// A generated or captured secret held for ONE document until the owner confirms a save or an update. Memory only, one
// secret per tab, bound to the exact tab, document and origin it was held for, dropped after HOLD_TTL_MS, on navigation to
// another document or origin, and on clear(). The owner's confirmation takes the secret out once (take); a save that fails
// hands it back (restore) so the owner can retry without generating again. The password is a Secret and never prints,
// serializes or logs by accident. Pure: the caller passes a monotonic time in milliseconds.

import { validCaptureFields } from "./frames.js";
import { Secret } from "./secret.js";

export const HOLD_TTL_MS = 120_000;

export type HoldSource = "generated" | "captured";

export interface HoldKey {
  tabId: number;
  documentId: string;
  origin: string;
}

export interface Held {
  source: HoldSource;
  username: string;
  secret: Secret;
  key: HoldKey;
  heldAt: number;
}

function sameKey(a: HoldKey, b: HoldKey): boolean {
  return a.tabId === b.tabId && a.documentId === b.documentId && a.origin === b.origin;
}

function isLive(held: { heldAt: number }, now: number): boolean {
  return now >= held.heldAt && now - held.heldAt < HOLD_TTL_MS;
}

export class DocumentSecretStore {
  #byTab = new Map<number, Held>();

  // Holds a secret for the tab's current document. Refused when the user name or the password is not a valid capture
  // (the same limits the host enforces). A later hold for the same tab replaces the earlier one.
  hold(key: HoldKey, source: HoldSource, username: string, password: string, now: number): boolean {
    if (!validCaptureFields(username, password)) return false;
    this.#byTab.set(key.tabId, {
      source,
      username,
      secret: new Secret(password),
      key: { ...key },
      heldAt: now,
    });
    return true;
  }

  // The owner confirmed: the held secret is returned once and removed. Null when none is held for this exact document,
  // or when it has expired.
  take(key: HoldKey, now: number): Held | null {
    const held = this.#live(key, now);
    if (!held) return null;
    this.#byTab.delete(key.tabId);
    return held;
  }

  // Failure recovery: a save that failed gives the held secret back. Only for the same document, only while still inside
  // its window, and only when the tab holds nothing newer.
  restore(key: HoldKey, held: Held, now: number): boolean {
    if (!sameKey(held.key, key) || !isLive(held, now)) return false;
    if (this.#byTab.has(key.tabId)) return false;
    this.#byTab.set(key.tabId, held);
    return true;
  }

  // A top-frame navigation committed. A same-document, same-origin step keeps the secret; anything else drops it.
  navigated(tabId: number, documentId: string | null, origin: string | null): boolean {
    const held = this.#byTab.get(tabId);
    if (!held) return false;
    if (documentId !== null && origin !== null && documentId === held.key.documentId && origin === held.key.origin) {
      return false;
    }
    return this.#byTab.delete(tabId);
  }

  dropTab(tabId: number): boolean {
    return this.#byTab.delete(tabId);
  }

  // Everything, at once. Returns the tabs that held one.
  clear(): number[] {
    const tabs = Array.from(this.#byTab.keys());
    this.#byTab.clear();
    return tabs;
  }

  // Tabs whose hold has expired at `now`.
  expired(now: number): number[] {
    const out: number[] = [];
    for (const [tabId, held] of this.#byTab) {
      if (!isLive(held, now)) out.push(tabId);
    }
    return out;
  }

  get size(): number {
    return this.#byTab.size;
  }

  #live(key: HoldKey, now: number): Held | null {
    const held = this.#byTab.get(key.tabId);
    if (!held) return null;
    if (!isLive(held, now) || !sameKey(held.key, key)) {
      this.#byTab.delete(key.tabId);
      return null;
    }
    return held;
  }
}
