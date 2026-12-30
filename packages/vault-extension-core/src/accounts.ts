// Account choice and the multi-page sign-in (username page, then password page), decided by the core. The caller passes the
// time and the tab, document and origin it read from the browser.
import type { Summary } from "./frames.js";
import { core } from "./loader.js";

export const MAX_OFFERED_ACCOUNTS = 200;

export interface AccountChoice {
  // Every candidate, in a stable order: title, then user name, then id, each compared by code unit.
  candidates: Summary[];
  // Set only when exactly one candidate matched.
  only: Summary | null;
  refused: "too_many" | null;
}

export function chooseAccounts(username: string, offered: readonly Summary[]): AccountChoice {
  return core.choose_accounts(username, offered) as AccountChoice;
}

export const FLOW_TTL_MS = 180_000;

// The identity a flow is bound to.
export interface FlowKey {
  tabId: number;
  documentId: string;
  origin: string;
}

export interface FlowState {
  stage: "username" | "password";
  username: string;
}

export class SignInFlows {
  readonly #flows = new core.SignInFlows();

  begin(key: FlowKey, now: number): void {
    this.#flows.begin(key, now);
  }

  advance(key: FlowKey, username: string, now: number): boolean {
    return this.#flows.advance(key, username, now);
  }

  current(key: FlowKey, now: number): FlowState | null {
    return this.#flows.current(key, now) as FlowState | null;
  }

  finish(key: FlowKey): boolean {
    return this.#flows.finish(key);
  }

  navigated(tabId: number, documentId: string | null, origin: string | null): boolean {
    return this.#flows.navigated(tabId, documentId, origin);
  }

  dropTab(tabId: number): boolean {
    return this.#flows.drop_tab(tabId);
  }

  clear(): number[] {
    return this.#flows.clear() as number[];
  }

  get size(): number {
    return this.#flows.size();
  }
}
