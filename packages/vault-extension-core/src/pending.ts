// A login captured on submit, waiting for the person to send it to the app. Held by the core, in memory only, bound to one
// tab and one origin.
import { core } from "./loader.js";

export const PENDING_TTL_MS = 120_000;

export interface Captured {
  origin: string;
  username: string;
  password: string;
  at: number;
  // The capture's own number, which every answer to it names.
  id?: number;
  // What the app said keeping it would do, where the app decides that.
  offer?: { kind: "new" | "update"; title: string; offer?: number; candidates?: { id: string; title: string; username: string }[] };
}

export class PendingStore {
  readonly #held = new core.PendingStore();

  set(tabId: number, captured: Captured): void {
    this.#held.set(tabId, captured);
  }

  get(tabId: number, now: number, origin: string): Captured | null {
    return this.#held.get(tabId, now, origin) as Captured | null;
  }

  drop(tabId: number): boolean {
    return this.#held.drop_tab(tabId);
  }

  navigated(tabId: number, newOrigin: string | null): boolean {
    return this.#held.navigated(tabId, newOrigin);
  }

  clear(): number[] {
    return this.#held.clear() as number[];
  }

  get size(): number {
    return this.#held.size();
  }

  expired(now: number): number[] {
    return this.#held.expired(now) as number[];
  }
}
