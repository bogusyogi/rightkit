/**
 * The grants agents hold, and taking them back (`vault.grant.*` as the window calls them). The engine holds every rule;
 * a grant never carries a stored secret.
 */
import { useEffect, useState, useSyncExternalStore } from "react";
import type { EngineCall } from "./engine.js";

export interface HeldGrant {
  grant_id: string;
  agent: string | null;
  service: string;
  use: string;
  field: string;
  host: string | null;
  /** The pinned command line, for a grant that runs one. */
  command: string | null;
  expires_at: number;
  uses_left: number | null;
  reason: string | null;
}

export type GrantCommand = "vault.grant.list" | "vault.grant.revoke";

export interface GrantList {
  grants: HeldGrant[] | undefined;
  failed: boolean;
  busy: boolean;
}

export function createGrantList(call: EngineCall<GrantCommand>) {
  let list: GrantList = { grants: undefined, failed: false, busy: false };
  const listeners = new Set<() => void>();
  const set = (patch: Partial<GrantList>) => {
    list = { ...list, ...patch };
    for (const listener of listeners) listener();
  };
  const load = async () => {
    try {
      set({ grants: (await call<{ grants: HeldGrant[] }>("vault.grant.list")).grants, failed: false });
    } catch {
      set({ failed: true });
    }
  };
  const revoke = async (params: { grant_id: string } | { all: true }) => {
    set({ busy: true });
    let refused = false;
    try {
      await call("vault.grant.revoke", params);
    } catch {
      refused = true;
    }
    await load();
    set({ busy: false, failed: list.failed || refused });
  };
  return {
    getState: () => list,
    subscribe: (listener: () => void) => {
      listeners.add(listener);
      return () => { listeners.delete(listener); };
    },
    load,
    revoke: (id: string) => revoke({ grant_id: id }),
    revokeAll: () => revoke({ all: true }),
  };
}

/** `createGrantList` for a React view, loaded when the view opens. */
export function useGrantList(call: EngineCall<GrantCommand>) {
  const [grants] = useState(() => createGrantList(call));
  const list = useSyncExternalStore(grants.subscribe, grants.getState);
  useEffect(() => { void grants.load(); }, [grants]);
  return { ...list, reload: grants.load, revoke: grants.revoke, revokeAll: grants.revokeAll };
}
