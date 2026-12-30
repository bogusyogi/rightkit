/**
 * The sync screens, driven: the status and "sync now", the server and its write-only token, the conflicts and the
 * devices. The engine decides when to sync and owns every key; these only look and ask. No wording lives here: the app
 * passes the one fallback for a refusal the engine gave no words to, and maps each outcome to its own.
 */
import type { ViewGuard } from "./records.js";
import { createStore, pageHost, startVisiblePoll, useController, type PollHost } from "./requestQueue.js";
import type { ConflictHead, SyncClient, SyncDevice, SyncStatus, VaultConflict } from "./sync.js";

export interface SyncViewWords {
  /** Shown when a call was refused with nothing better to say. */
  failed: string;
}

/** How often the sync screens read the engine while the window is visible. The engine decides when to sync; these only look. */
export const SYNC_POLL_MS = 5_000;

export interface SyncPollOptions {
  guard: ViewGuard;
  /** How often the engine is read while the window is visible. `SYNC_POLL_MS` when omitted. */
  pollMs?: number;
  host?: PollHost;
}

/** One poll for as long as the view is mounted. */
function visiblePoll(load: () => Promise<void>, pollMs: number, host: PollHost) {
  let stopPoll = () => {};
  const stop = () => { stopPoll(); stopPoll = () => {}; };
  return { start: () => { stop(); stopPoll = startVisiblePoll(() => void load(), pollMs, host); }, stop };
}

export interface SyncStatusOptions extends SyncPollOptions {
  sync: Pick<SyncClient, "status" | "now">;
  words: SyncViewWords;
}

export interface SyncStatusState {
  status: SyncStatus | undefined;
  busy: boolean;
  notice: string;
}

export function createSyncStatus({ sync, guard, words, pollMs = SYNC_POLL_MS, host = pageHost }: SyncStatusOptions) {
  const store = createStore<SyncStatusState>({ status: undefined, busy: false, notice: "" });
  const load = async () => {
    const next = await guard(() => sync.status(), (notice) => store.set({ notice }));
    if (next) store.set({ notice: "", status: next });
  };
  return {
    get: store.get,
    subscribe: store.subscribe,
    ...visiblePoll(load, pollMs, host),
    load,
    now: async () => {
      store.set({ busy: true, notice: "" });
      const next = await guard(() => sync.now(), () => store.set({ notice: words.failed }));
      store.set({ busy: false, ...(next ? { status: next } : {}) });
    },
  };
}

export type SyncStatusController = ReturnType<typeof createSyncStatus>;

export const useSyncStatus = (options: SyncStatusOptions) => useController<SyncStatusState, SyncStatusController>(() => createSyncStatus(options));

export interface SyncSettingsOptions {
  sync: Pick<SyncClient, "status" | "configure" | "setToken">;
  guard: ViewGuard;
  words: SyncViewWords;
}

export interface SyncSettingsState {
  host: string;
  /** What is typed. It is write-only: it leaves state after every write, accepted or refused. */
  token: string;
  tokenPresent: boolean;
  loaded: boolean;
  busy: boolean;
  notice: string;
  done: "saved" | "token_stored" | "token_cleared" | undefined;
}

/** Which writes of the settings may be asked. An empty token is not saved: only `clearToken` removes the stored one. */
export const syncSettingsReady = ({ loaded, busy, token, tokenPresent }: SyncSettingsState) => ({
  saveHost: !busy && loaded,
  saveToken: !busy && token.trim() !== "",
  clearToken: !busy && tokenPresent,
});

export function createSyncSettings({ sync, guard, words }: SyncSettingsOptions) {
  const store = createStore<SyncSettingsState>({ host: "", token: "", tokenPresent: false, loaded: false, busy: false, notice: "", done: undefined });
  /** Bumped by `stop`, so a first read that arrives for an abandoned view is dropped. */
  let epoch = 0;

  const act = async (work: () => Promise<void>) => {
    store.set({ busy: true, notice: "", done: undefined });
    await guard(work, (message) => store.set({ notice: message || words.failed }));
    store.set({ busy: false });
  };
  const writeToken = (token: string, done: "token_stored" | "token_cleared") => act(async () => {
    try {
      const r = await sync.setToken(token);
      store.set({ tokenPresent: r.token_present, done });
    } finally {
      store.set({ token: "" });
    }
  });

  return {
    get: store.get,
    subscribe: store.subscribe,
    start: () => {
      const mine = ++epoch;
      void guard(() => sync.status(), (notice) => store.set({ notice })).then((status) => {
        if (mine !== epoch || !status) return;
        store.set({ host: status.host ?? "", tokenPresent: status.token_present === true, loaded: true });
      });
    },
    stop: () => { epoch += 1; store.set({ token: "" }); },
    setHost: (host: string) => store.set({ host }),
    setToken: (token: string) => store.set({ token }),
    saveHost: () => act(async () => {
      const status = await sync.configure(store.get().host.trim());
      store.set({ host: status.host ?? "", done: "saved" });
    }),
    /** Does nothing with nothing typed: an empty write would clear the stored token. */
    saveToken: async () => {
      const token = store.get().token.trim();
      if (token !== "") await writeToken(token, "token_stored");
    },
    clearToken: () => writeToken("", "token_cleared"),
  };
}

export type SyncSettingsController = ReturnType<typeof createSyncSettings>;

export const useSyncSettings = (options: SyncSettingsOptions) => useController<SyncSettingsState, SyncSettingsController>(() => createSyncSettings(options));

export interface SyncConflictsOptions extends SyncPollOptions {
  sync: Pick<SyncClient, "conflicts" | "resolve">;
  words: SyncViewWords;
}

export interface SyncConflictsState {
  list: readonly VaultConflict[];
  loaded: boolean;
  notice: string;
}

export function createSyncConflicts({ sync, guard, words, pollMs = SYNC_POLL_MS, host = pageHost }: SyncConflictsOptions) {
  const store = createStore<SyncConflictsState>({ list: [], loaded: false, notice: "" });
  const load = async () => {
    const next = await guard(() => sync.conflicts(), (notice) => store.set({ notice }));
    if (next) store.set({ notice: "", list: next, loaded: true });
  };
  return {
    get: store.get,
    subscribe: store.subscribe,
    ...visiblePoll(load, pollMs, host),
    load,
    /** Keeps the head the person picked. Ask them first: nothing is ever chosen for them. */
    resolve: async (conflict: Pick<VaultConflict, "id">, head: Pick<ConflictHead, "revision">) => {
      store.set({ notice: "" });
      await guard(async () => { await sync.resolve(conflict.id, head.revision); await load(); }, () => store.set({ notice: words.failed }));
    },
  };
}

export type SyncConflictsController = ReturnType<typeof createSyncConflicts>;

export const useSyncConflicts = (options: SyncConflictsOptions) => useController<SyncConflictsState, SyncConflictsController>(() => createSyncConflicts(options));

export interface SyncDevicesOptions extends SyncPollOptions {
  sync: Pick<SyncClient, "devicesOrOff" | "revoke">;
  words: SyncViewWords;
}

export interface SyncDevicesState {
  list: readonly SyncDevice[];
  loaded: boolean;
  /** No sync server is configured: a normal state, not a fault. */
  off: boolean;
  notice: string;
  /** How many collections the last revocation gave new keys. Undefined when there was none. */
  rotated: number | undefined;
}

export function createSyncDevices({ sync, guard, words, pollMs = SYNC_POLL_MS, host = pageHost }: SyncDevicesOptions) {
  const store = createStore<SyncDevicesState>({ list: [], loaded: false, off: false, notice: "", rotated: undefined });
  const load = async () => {
    const next = await guard(() => sync.devicesOrOff(), (notice) => store.set({ notice }));
    if (next === undefined) return;
    store.set({ notice: "", off: next === "off", list: next === "off" ? [] : next, loaded: true });
  };
  return {
    get: store.get,
    subscribe: store.subscribe,
    ...visiblePoll(load, pollMs, host),
    load,
    /** Removes a device. Ask the person first, and for the master password. A refusal's words are the engine's. */
    revoke: async (device: Pick<SyncDevice, "id">, password: string) => {
      store.set({ notice: "", rotated: undefined });
      await guard(async () => {
        const done = await sync.revoke(device.id, password);
        store.set({ rotated: done.rotated_collections });
        await load();
      }, (message) => store.set({ notice: message || words.failed }));
    },
  };
}

export type SyncDevicesController = ReturnType<typeof createSyncDevices>;

export const useSyncDevices = (options: SyncDevicesOptions) => useController<SyncDevicesState, SyncDevicesController>(() => createSyncDevices(options));
