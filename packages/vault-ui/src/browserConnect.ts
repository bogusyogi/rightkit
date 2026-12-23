/** Connecting the browser extension, per browser on this computer. No guard: it works while the vault is locked. */
import { useEffect, useState, useSyncExternalStore } from "react";
import type { Browser, BrowserClient } from "./browsers.js";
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

export function createBrowsers(client: BrowserClient) {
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
