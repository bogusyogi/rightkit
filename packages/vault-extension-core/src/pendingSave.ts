// A generated or captured secret held for ONE document until the owner confirms a save or an update. The core holds it and
// decides; this boxes the password in a Secret on the way out.
import { core } from "./loader.js";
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

export class DocumentSecretStore {
  readonly #held = new core.DocumentSecretStore();

  hold(key: HoldKey, source: HoldSource, username: string, password: string, now: number): boolean {
    return this.#held.hold(key, source, username, password, now);
  }

  take(key: HoldKey, now: number): Held | null {
    const held = this.#held.take(key, now) as (Omit<Held, "secret"> & { secret: string }) | null;
    return held && { ...held, secret: new Secret(held.secret) };
  }

  restore(key: HoldKey, held: Held, now: number): boolean {
    return this.#held.restore(key, { ...held, secret: held.secret.reveal() }, now);
  }

  navigated(tabId: number, documentId: string | null, origin: string | null): boolean {
    return this.#held.navigated(tabId, documentId, origin);
  }

  dropTab(tabId: number): boolean {
    return this.#held.drop_tab(tabId);
  }

  clear(): number[] {
    return this.#held.clear() as number[];
  }

  expired(now: number): number[] {
    return this.#held.expired(now) as number[];
  }

  get size(): number {
    return this.#held.size();
  }
}
