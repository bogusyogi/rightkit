// Account choice and the multi-page sign-in state (username page, then password page). Pure: the caller passes the time and
// the tab, document and origin it read from the browser; nothing here touches a browser API.

import { type Summary, validCaptureFields } from "./frames.js";

// Above this many offered accounts the choice is refused, not truncated: a list the owner cannot see whole is not shown.
export const MAX_OFFERED_ACCOUNTS = 200;

export interface AccountChoice {
  // Every candidate, in a stable order: title, then user name, then id, each compared by code unit.
  candidates: Summary[];
  // Set only when exactly one candidate matched. With several, the owner picks; nothing is chosen for them.
  only: Summary | null;
  refused: "too_many" | null;
}

function byText(a: string, b: string): number {
  return a < b ? -1 : a > b ? 1 : 0;
}

// The offered logins for a page. An empty user name lists all of them; otherwise only those whose user name is exactly
// `username`. Never returns a pick when there are several candidates.
export function chooseAccounts(username: string, offered: readonly Summary[]): AccountChoice {
  if (offered.length > MAX_OFFERED_ACCOUNTS) return { candidates: [], only: null, refused: "too_many" };
  const candidates = offered
    .filter((item) => username === "" || item.username === username)
    .sort((a, b) => byText(a.title, b.title) || byText(a.username, b.username) || byText(a.id, b.id));
  const only = candidates.length === 1 ? (candidates[0] ?? null) : null;
  return { candidates, only, refused: null };
}

// How long a multi-page sign-in may take from its first page. Fixed at the start: a flow never extends itself.
export const FLOW_TTL_MS = 180_000;

// The identity a flow is bound to. A flow is used only for the exact tab, document and origin it was started on.
export interface FlowKey {
  tabId: number;
  documentId: string;
  origin: string;
}

export type FlowStage = "username" | "password";

export interface FlowState {
  stage: FlowStage;
  username: string;
}

interface Flow {
  key: FlowKey;
  stage: FlowStage;
  username: string;
  startedAt: number;
}

function sameKey(a: FlowKey, b: FlowKey): boolean {
  return a.tabId === b.tabId && a.documentId === b.documentId && a.origin === b.origin;
}

// Sign-in state across a username page and the password page that follows it. Memory only, one flow per tab. A flow
// that is expired, or read with another tab, document or origin, is dropped on the way and reads as nothing, so a
// document swap or a cross-origin hop can never reuse a half-finished sign-in.
export class SignInFlows {
  #byTab = new Map<number, Flow>();

  // Starts (or restarts) a flow at the username page.
  begin(key: FlowKey, now: number): void {
    this.#byTab.set(key.tabId, { key: { ...key }, stage: "username", username: "", startedAt: now });
  }

  // The username page was submitted: the flow moves to the password page with that user name. Refused when no live
  // flow matches, when the flow is already past the username page, or when the user name is not a valid name.
  advance(key: FlowKey, username: string, now: number): boolean {
    if (username === "" || !validCaptureFields(username, "x")) return false;
    const flow = this.#live(key, now);
    if (!flow || flow.stage !== "username") return false;
    flow.stage = "password";
    flow.username = username;
    return true;
  }

  // The live flow for this exact identity, or null.
  current(key: FlowKey, now: number): FlowState | null {
    const flow = this.#live(key, now);
    return flow ? { stage: flow.stage, username: flow.username } : null;
  }

  // The sign-in completed or was abandoned: the flow is removed when it matches the identity.
  finish(key: FlowKey): boolean {
    const flow = this.#byTab.get(key.tabId);
    if (!flow || !sameKey(flow.key, key)) return false;
    return this.#byTab.delete(key.tabId);
  }

  // A top-frame navigation committed. A same-document, same-origin step (a single-page app re-rendering its form) keeps
  // the flow; anything else, including an unknown document or origin, drops it.
  navigated(tabId: number, documentId: string | null, origin: string | null): boolean {
    const flow = this.#byTab.get(tabId);
    if (!flow) return false;
    if (documentId !== null && origin !== null && documentId === flow.key.documentId && origin === flow.key.origin) {
      return false;
    }
    return this.#byTab.delete(tabId);
  }

  dropTab(tabId: number): boolean {
    return this.#byTab.delete(tabId);
  }

  // Everything, at once (a lockdown does this). Returns the tabs that held a flow.
  clear(): number[] {
    const tabs = Array.from(this.#byTab.keys());
    this.#byTab.clear();
    return tabs;
  }

  get size(): number {
    return this.#byTab.size;
  }

  #live(key: FlowKey, now: number): Flow | null {
    const flow = this.#byTab.get(key.tabId);
    if (!flow) return null;
    const expired = !(now >= flow.startedAt) || now - flow.startedAt >= FLOW_TTL_MS;
    if (expired || !sameKey(flow.key, key)) {
      this.#byTab.delete(key.tabId);
      return null;
    }
    return flow;
  }
}
