/** Connecting the browser extension, per browser on this computer. No guard: it works while the vault is locked. */
import { useEffect, useState, useSyncExternalStore } from "react";
import type { Browser, BrowserClient, Pairings } from "./browsers.js";
import { errorText } from "./engine.js";
import { createStore } from "./requestQueue.js";

/** True when any browser holds this app's entry. */
export const isBrowserConnected = (list: readonly Browser[]): boolean => list.some((b) => b.state === "present" || b.state === "written");

export interface BrowsersState {
  list: Browser[];
  busy: boolean;
  /** Set when the last call failed: its words, empty when it had none. */
  problem: string | undefined;
}

export function createBrowsers(client: Pick<BrowserClient, "status" | "install" | "remove">) {
  const store = createStore<BrowsersState>({ list: [], busy: false, problem: undefined });
  const run = async (change: () => Promise<Browser[]>): Promise<void> => {
    store.set({ busy: true, problem: undefined });
    try {
      store.set({ list: await change() });
    } catch (e) {
      store.set({ problem: errorText(e) });
    } finally {
      store.set({ busy: false });
    }
  };
  return {
    getState: store.get,
    subscribe: store.subscribe,
    status: () => run(client.status),
    install: () => run(client.install),
    remove: () => run(client.remove),
  };
}

/** `createBrowsers` for a React view: the status is read on open. `client` is read once. */
export function useBrowsers(client: BrowserClient) {
  const [browsers] = useState(() => createBrowsers(client));
  useEffect(() => { void browsers.status(); }, [browsers]);
  const state = useSyncExternalStore(browsers.subscribe, browsers.getState);
  const { install, remove } = browsers;
  return { ...state, connected: isBrowserConnected(state.list), install, remove };
}

/** How often an open view looks for an extension asking to be paired. */
export const PAIRING_POLL_MS = 2000;

export interface PairingsState extends Pairings {
  /** Set when the last decision or removal failed: its words, empty when it had none. */
  problem: string | undefined;
}

export function createBrowserPairings(client: Pick<BrowserClient, "pairings" | "decide" | "unpair">) {
  const store = createStore<PairingsState>({ paired: [], pending: [], problem: undefined });
  const refresh = async (): Promise<void> => {
    try {
      store.set(await client.pairings());
    } catch (e) {
      store.set({ problem: errorText(e) });
    }
  };
  const change = async (work: () => Promise<void>): Promise<void> => {
    store.set({ problem: undefined });
    try {
      await work();
    } catch (e) {
      store.set({ problem: errorText(e) });
    }
    await refresh();
  };
  return {
    getState: store.get,
    subscribe: store.subscribe,
    refresh,
    decide: (key: string, approve: boolean) => change(() => client.decide(key, approve)),
    unpair: (key: string) => change(() => client.unpair(key)),
  };
}

/** `createBrowserPairings` for a React view, looked at again while the view is open. `client` is read once. */
export function useBrowserPairings(client: BrowserClient) {
  const [pairings] = useState(() => createBrowserPairings(client));
  useEffect(() => {
    void pairings.refresh();
    const timer = setInterval(() => void pairings.refresh(), PAIRING_POLL_MS);
    return () => clearInterval(timer);
  }, [pairings]);
  const state = useSyncExternalStore(pairings.subscribe, pairings.getState);
  return { ...state, decide: pairings.decide, unpair: pairings.unpair };
}
