// The logic of a settings page over native commands, without markup, wording or command names: revisioned
// save-on-change, account status, runtime status, device sync and the credential bridge. Imports only `react`.
import { useCallback, useEffect, useReducer, useRef, useState } from "react";
import {
  authReducer,
  initialAuthState,
  initialRequestState,
  initialSyncState,
  requestReducer,
  syncReducer,
} from "./status-state.js";

export interface RevisionedSnapshot<S> {
  settings: S;
  /** The token of the version these settings were read or saved at. */
  revision: string;
}

export interface RevisionedSettingsIo<S> {
  /** Read the settings and their revision in one call. */
  load(): Promise<RevisionedSnapshot<S>>;
  /** Persist on top of `expectedRevision`; resolves the new revision. */
  save(settings: S, expectedRevision: string): Promise<string>;
  /** Show these settings (an updater, so an edit lands on top of what is shown). */
  show(update: (current: S | null) => S | null): void;
  /** The text of a failed save, or null when a new save starts. */
  saveError(message: string | null): void;
  /** A save error containing this text means another writer changed the settings. */
  conflictCode: string;
  /** The text shown after such a conflict. */
  conflictMessage: string;
}

export interface RevisionedSettings<S> {
  load(): Promise<S>;
  /** Show the edit now, then persist it on top of the last committed values. Ignored before the first load. */
  save(patch: Partial<S>): void;
  /** Resolves when the saves queued so far have run. */
  settled(): Promise<void>;
}

/**
 * Save-on-change over a revisioned store. Saves run one after another. On a conflict the edits queued behind it
 * are dropped, the saved settings are read again and the user redoes the change. After any other failure the page
 * shows the saved value of the refused keys again.
 */
export function createRevisionedSettings<S extends object>(io: RevisionedSettingsIo<S>): RevisionedSettings<S> {
  // The last committed settings and their revision are one value, so a save is always based on values and a
  // token that belong together.
  let committed: RevisionedSnapshot<S> | null = null;
  let chain: Promise<void> = Promise.resolve();
  let generation = 0;
  // Per key, the newest edit: a refused edit is taken off the screen unless a later one already replaced it.
  const newest = new Map<keyof S, number>();
  let edits = 0;

  const load = async (): Promise<S> => {
    const snapshot = await io.load();
    committed = snapshot;
    io.show(() => snapshot.settings);
    return snapshot.settings;
  };

  const save = (patch: Partial<S>): void => {
    if (!committed) return;
    io.show((current) => (current ? { ...current, ...patch } : current));
    io.saveError(null);
    const queuedAt = generation;
    const edit = ++edits;
    const keys = Object.keys(patch) as (keyof S)[];
    for (const key of keys) newest.set(key, edit);
    chain = chain.then(async () => {
      const base = committed;
      if (!base || queuedAt !== generation) return;
      const updated: S = { ...base.settings, ...patch };
      try {
        const revision = await io.save(updated, base.revision);
        committed = { settings: updated, revision };
        // The read after a conflict can have replaced an edit made while it ran, so show what was saved.
        const saved = Object.fromEntries(keys.filter((key) => newest.get(key) === edit).map((key) => [key, patch[key]]));
        io.show((current) => (current ? { ...current, ...saved } : current));
      } catch (e) {
        const message = String(e);
        if (message.includes(io.conflictCode)) {
          generation += 1;
          await load().catch(() => undefined);
          io.saveError(io.conflictMessage);
        } else {
          io.show((current) => {
            if (!current) return current;
            const shown = { ...current };
            for (const key of keys) {
              if (newest.get(key) !== edit) continue;
              if (key in base.settings) shown[key] = base.settings[key];
              else delete shown[key];
            }
            return shown;
          });
          io.saveError(message);
        }
      }
    });
  };

  return { load, save, settled: () => chain };
}

export interface SettingsControllerCommands {
  /** Answers `{ settings, revision }`. */
  settingsSnapshot: string;
  /** Takes `{ settings, expectedRevision }`, answers the new revision. */
  setSettings: string;
  /** Takes `{ platform }`, answers that account's status. */
  authStatus: string;
  runtimeStatus: string;
  syncStatus: string;
  /** Takes `{ merge }`: the answer after the signed-in cloud account changed. */
  syncGrantConsent: string;
  /** Takes `{ enabled }`. */
  setSyncEnabled: string;
  syncNow: string;
  bridgeStatus: string;
  /** Takes `{ enabled }`: the credential channel of the bridge. */
  bridgeSetKeychainSync: string;
  /** Takes `{ enabled }`: the Pro-resolution channel of the bridge. */
  bridgeSetProResolution: string;
}

export interface SettingsControllerOptions {
  invoke: <T>(command: string, args?: Record<string, unknown>) => Promise<T>;
  commands: SettingsControllerCommands;
  /** The platforms whose account status is read. */
  authPlatforms: readonly string[];
  /** See `RevisionedSettingsIo.conflictCode`. */
  conflictCode: string;
  conflictMessage: string;
}

/**
 * The state and actions of a settings page. On mount it loads the settings, then reads accounts, runtime and
 * sync. The bridge is read only once sync reports `supported`. Options are read at call time.
 */
export function useSettingsController<
  S extends object,
  Auth,
  Runtime,
  Sync extends { supported?: boolean },
  Bridge,
>(options: SettingsControllerOptions) {
  const opts = useRef(options);
  opts.current = options;
  const [settings, setSettings] = useState<S | null>(null);
  const [settingsErr, setSettingsErr] = useState<string | null>(null);
  const [saveErr, setSaveErr] = useState<string | null>(null);
  const [auth, dispatchAuth] = useReducer(authReducer<Auth>, undefined, initialAuthState<Auth>);
  const [runtime, dispatchRuntime] = useReducer(requestReducer<Runtime>, undefined, initialRequestState<Runtime>);
  const [sync, dispatchSync] = useReducer(syncReducer<Sync>, undefined, initialSyncState<Sync>);
  const [bridgeStatus, setBridgeStatus] = useState<Bridge | null>(null);

  const [store] = useState(() =>
    createRevisionedSettings<S>({
      load: () => opts.current.invoke<RevisionedSnapshot<S>>(opts.current.commands.settingsSnapshot),
      save: (next, expectedRevision) =>
        opts.current.invoke<string>(opts.current.commands.setSettings, { settings: next, expectedRevision }),
      show: setSettings,
      saveError: setSaveErr,
      get conflictCode() {
        return opts.current.conflictCode;
      },
      get conflictMessage() {
        return opts.current.conflictMessage;
      },
    }),
  );

  const refreshAuth = useCallback(() => {
    const { invoke, commands, authPlatforms } = opts.current;
    Promise.all(authPlatforms.map((platform) => invoke<Auth>(commands.authStatus, { platform })))
      .then((statuses) => dispatchAuth({ type: "loaded", statuses }))
      .catch((e) => dispatchAuth({ type: "fail", message: String(e) }));
  }, []);

  const runRuntime = useCallback(() => {
    dispatchRuntime({ type: "start" });
    opts.current
      .invoke<Runtime>(opts.current.commands.runtimeStatus)
      .then((status) => dispatchRuntime({ type: "succeed", status }))
      .catch((e) => dispatchRuntime({ type: "fail", message: String(e) }))
      .finally(() => dispatchRuntime({ type: "finish" }));
  }, []);

  /** Run an account command for one platform, then re-read every account. */
  const authAction = useCallback(
    (command: string, platform: string) => {
      dispatchAuth({ type: "clearErr" });
      opts.current
        .invoke<Auth | undefined>(command, { platform })
        .then(() => refreshAuth())
        .catch((e) => dispatchAuth({ type: "fail", message: String(e) }));
    },
    [refreshAuth],
  );

  const refreshSync = useCallback(() => {
    opts.current
      .invoke<Sync>(opts.current.commands.syncStatus)
      .then((status) => dispatchSync({ type: "status", status, clearErr: true }))
      .catch((e) => dispatchSync({ type: "fail", message: String(e) }));
  }, []);

  /** Sync waits for this answer after the signed-in cloud account changed. */
  const answerAccountChange = useCallback((merge: boolean) => {
    dispatchSync({ type: "clearErr" });
    opts.current
      .invoke<Sync>(opts.current.commands.syncGrantConsent, { merge })
      .then((status) => dispatchSync({ type: "status", status }))
      .catch((e) => dispatchSync({ type: "fail", message: String(e) }));
  }, []);

  const toggleSync = useCallback((enabled: boolean) => {
    dispatchSync({ type: "clearErr" });
    opts.current
      .invoke<Sync>(opts.current.commands.setSyncEnabled, { enabled })
      .then((status) => dispatchSync({ type: "status", status }))
      .catch((e) => dispatchSync({ type: "fail", message: String(e) }));
  }, []);

  const syncNow = useCallback(() => {
    dispatchSync({ type: "clearErr" });
    opts.current
      .invoke<void>(opts.current.commands.syncNow)
      .then(() => refreshSync())
      .catch((e) => dispatchSync({ type: "fail", message: String(e) }));
  }, [refreshSync]);

  const refreshBridge = useCallback(() => {
    opts.current
      .invoke<Bridge>(opts.current.commands.bridgeStatus)
      .then((status) => setBridgeStatus(status))
      .catch(() => setBridgeStatus(null));
  }, []);

  // One switch drives both independent channels: turning on opens the credential channel first (the credential
  // must be reachable), turning off closes Pro resolution first.
  const toggleBridge = useCallback(
    (enabled: boolean) => {
      const { invoke, commands } = opts.current;
      dispatchSync({ type: "clearErr" });
      const [first, second] = enabled
        ? [commands.bridgeSetKeychainSync, commands.bridgeSetProResolution]
        : [commands.bridgeSetProResolution, commands.bridgeSetKeychainSync];
      invoke<void>(first, { enabled })
        .then(() => invoke<void>(second, { enabled }))
        .then(() => refreshBridge())
        .catch((e) => dispatchSync({ type: "fail", message: String(e) }));
    },
    [refreshBridge],
  );

  // The one switch reads on only when both channels are on.
  const channels = bridgeStatus as { keychainSyncEnabled?: boolean; proResolutionEnabled?: boolean } | null;
  const bridgeOn = Boolean(channels?.keychainSyncEnabled && channels.proResolutionEnabled);
  const supported = sync.status?.supported;
  useEffect(() => {
    if (supported) refreshBridge();
  }, [supported, refreshBridge]);

  useEffect(() => {
    let cancelled = false;
    store
      .load()
      .then(() => {
        if (cancelled) return;
        refreshAuth();
        runRuntime();
        refreshSync();
      })
      .catch((e) => {
        if (!cancelled) setSettingsErr(String(e));
      });
    return () => {
      cancelled = true;
    };
  }, [store, refreshAuth, runRuntime, refreshSync]);

  return {
    settings,
    settingsErr,
    saveErr,
    saveSettings: store.save,
    auth,
    refreshAuth,
    authAction,
    runtime,
    sync,
    answerAccountChange,
    toggleSync,
    syncNow,
    bridgeStatus,
    bridgeOn,
    toggleBridge,
  };
}
