/**
 * The window's vault session: what it holds, when it reads it and when it drops it. The engine's status is the truth.
 * A lock drops everything held and runs the host's own drop, and a reply asked for before the drop is not kept.
 */
import { useEffect, useRef, useState, useSyncExternalStore } from "react";
import type { SecretClipboard } from "./clipboard.js";
import { errorText, isLocked } from "./engine.js";
import type { SyncStatus } from "./sync.js";
import type { CapturedLogin, Collection, ItemSummary, VaultClient, VaultStatus } from "./vault.js";

/** How often each read is repeated while the vault is unlocked. */
export const SESSION_POLL_MS = { status: 10_000, approvals: 3_000, captures: 4_000, sync: 10_000 } as const;

export interface VaultSessionSources {
  vault: Pick<VaultClient, "status" | "collections" | "list" | "lock" | "takeCaptures">;
  /** The agent requests waiting. Only their number is kept. */
  approvals: () => Promise<readonly unknown[]>;
  /** The sync status, a read that starts no sync pass. */
  syncStatus: () => Promise<SyncStatus>;
  /** Runs every time the window drops what it holds: take a copied secret off the clipboard, close overlays. */
  onDrop: () => void;
  /** The window's secret clipboard. A secret it copied is cleared on every drop, before `onDrop` runs. */
  clipboard?: Pick<SecretClipboard, "clearIfOurs">;
  /** Whether the window is on screen. Defaults to the page's visibility. */
  visible?: () => boolean;
}

/** `unchecked` before the first answer. `failed`: it could not be checked, so `syncStatus` is an earlier answer. */
export type SyncCheck = "unchecked" | "checked" | "failed";

export interface VaultSessionState {
  status: VaultStatus | undefined;
  collections: readonly Collection[];
  items: readonly ItemSummary[];
  /** Captured logins waiting for the owner's confirmation. Never saved on their own. */
  captures: readonly CapturedLogin[];
  pending: number;
  syncStatus: SyncStatus | undefined;
  /** Whether the last read of the sync status worked. */
  syncCheck: SyncCheck;
  /** When the vault last synced, in Unix seconds. Kept while the status cannot be read. */
  lastSyncedAt: number | undefined;
  /** Why the vault could not be read. */
  error: string;
  /** Why the last `lock` was refused. */
  lockError: string;
}

const EMPTY = { collections: [], items: [], captures: [], pending: 0, syncStatus: undefined, syncCheck: "unchecked", lastSyncedAt: undefined } as const;
const ignore = () => undefined;
const pageVisible = () => document.visibilityState === "visible";

/** What the window shows: nothing but the error, the wait, the unlock screen or the vault. */
export function vaultPhase({ status, error }: Pick<VaultSessionState, "status" | "error">): "error" | "loading" | "locked" | "open" {
  if (error) return "error";
  if (!status) return "loading";
  return status.unlocked ? "open" : "locked";
}

export type VaultPhase = ReturnType<typeof vaultPhase>;

/** Which view fills the window, and whether what needs an open vault (overlays, shortcuts) may be offered. */
export type ContentView<S> =
  | { view: "settings" | "error" | "loading" | "open"; unlocked: boolean }
  | { view: "locked"; unlocked: boolean; status: S };

/** Settings holds no vault data, so it is shown whatever the phase; then the error, the wait, the unlock screen. */
export function contentView<S extends { unlocked: boolean }>(settings: boolean, phase: VaultPhase, status: S | undefined): ContentView<S> {
  const unlocked = status?.unlocked === true;
  if (settings) return { view: "settings", unlocked };
  if (phase === "error") return { view: "error", unlocked };
  if (phase === "loading" || !status) return { view: "loading", unlocked };
  if (phase === "locked") return { view: "locked", unlocked, status };
  return { view: "open", unlocked };
}

/** The captured login to ask about now: the oldest, and only while unlocked. */
export const activeCapture = ({ status, captures }: Pick<VaultSessionState, "status" | "captures">): CapturedLogin | undefined =>
  status?.unlocked === true ? captures[0] : undefined;

export function createVaultSession({ vault, approvals, syncStatus, onDrop, clipboard, visible = pageVisible }: VaultSessionSources) {
  let state: VaultSessionState = { ...EMPTY, status: undefined, error: "", lockError: "" };
  const listeners = new Set<() => void>();
  let running = false;
  let timers: ReturnType<typeof setInterval>[] = [];
  // Moves on every drop.
  let epoch = 0;

  const set = (patch: Partial<VaultSessionState>) => {
    // A poll that finds nothing new must not reach the host: a re-render can repeat engine calls that hold off the idle lock.
    const changed = (Object.keys(patch) as (keyof VaultSessionState)[]).some((key) =>
      key === "syncStatus" ? JSON.stringify(patch[key]) !== JSON.stringify(state[key]) : !Object.is(patch[key], state[key]));
    if (!changed) return;
    state = { ...state, ...patch };
    watch();
    for (const listener of listeners) listener();
  };

  const drop = () => {
    epoch += 1;
    set(EMPTY);
    void clipboard?.clearIfOurs();
    onDrop();
  };

  const markLocked = () => {
    if (state.status) set({ status: { ...state.status, unlocked: false } });
    drop();
  };

  // Notice a lock that happened elsewhere (sleep, idle, another process): status only, never the item list.
  const readStatus = () => {
    void vault.status().then(
      (next) => { if (!next.unlocked) { set({ status: next }); drop(); } },
      (e) => { if (isLocked(e)) markLocked(); },
    );
  };
  const readApprovals = () => {
    if (!visible()) return;
    const mine = epoch;
    void approvals().then((waiting) => { if (mine === epoch) set({ pending: waiting.length }); }, ignore);
  };
  const readCaptures = () => {
    if (!visible()) return;
    const mine = epoch;
    void vault.takeCaptures().then(
      (fresh) => { if (mine === epoch && fresh.length > 0) set({ captures: [...state.captures, ...fresh] }); },
      ignore,
    );
  };
  const readSync = () => {
    if (!visible()) return;
    const mine = epoch;
    void syncStatus().then(
      (next) => {
        if (mine !== epoch) return;
        const lastSyncedAt = next.configured ? next.last_sync_at ?? state.lastSyncedAt : undefined;
        set({ syncStatus: next, syncCheck: "checked", lastSyncedAt });
      },
      (e) => { if (mine === epoch && !isLocked(e)) set({ syncCheck: "failed" }); },
    );
  };

  // While locked, only for what the window still has to answer: a browser extension asking to be opened.
  const readLocked = () => {
    void vault.status().then(
      (next) => {
        if (next.unlocked) void refresh();
        else if (JSON.stringify(next) !== JSON.stringify(state.status)) set({ status: next });
      },
      ignore,
    );
  };

  /** The polls run only while the session is started. Locked, only an engine that names such requests is asked. */
  let mode: "open" | "locked" | undefined;
  function watch() {
    const status = state.status;
    const wanted = !running ? undefined
      : status?.unlocked === true ? "open"
      : status?.extension_requests ? "locked"
      : undefined;
    if (wanted === mode) return;
    mode = wanted;
    for (const timer of timers) clearInterval(timer);
    timers = [];
    if (wanted === "locked") timers = [setInterval(readLocked, SESSION_POLL_MS.status)];
    if (wanted === "open") {
      timers = [
        setInterval(readStatus, SESSION_POLL_MS.status),
        setInterval(readApprovals, SESSION_POLL_MS.approvals),
        setInterval(readCaptures, SESSION_POLL_MS.captures),
        setInterval(readSync, SESSION_POLL_MS.sync),
      ];
      readApprovals();
      readCaptures();
      readSync();
    }
  }

  /** The vault's state is the engine's: read it on entry and after every change. */
  const refresh = async (): Promise<void> => {
    const mine = epoch;
    try {
      const next = await vault.status();
      if (mine !== epoch) return;
      set({ status: next });
      if (next.unlocked) {
        const [collections, items] = await Promise.all([vault.collections(), vault.list()]);
        if (mine !== epoch) return;
        set({ collections, items });
      } else {
        drop();
      }
      set({ error: "" });
    } catch (e) {
      if (isLocked(e)) {
        markLocked();
        set({ error: "" });
      } else if (mine === epoch) {
        set({ error: errorText(e) });
      }
    }
  };

  return {
    getState: () => state,
    subscribe: (listener: () => void) => {
      listeners.add(listener);
      return () => { listeners.delete(listener); };
    },
    /** Reads the vault and keeps watching it. Returns the stop. */
    start: () => {
      running = true;
      watch();
      void refresh();
      return () => {
        running = false;
        watch();
      };
    },
    refresh,
    /** The engine drops its keys first. If it refuses, say so and keep showing the truth. */
    lock: async () => {
      set({ lockError: "" });
      try {
        await vault.lock();
      } catch (e) {
        if (!isLocked(e)) set({ lockError: errorText(e) });
      }
      await refresh();
    },
    /** A view was told `locked`: drop at once, then read the state again. */
    locked: () => {
      markLocked();
      void refresh();
    },
    dismissCapture: (id: string) => set({ captures: state.captures.filter((c) => c.id !== id) }),
  };
}

/** `createVaultSession` for a React host. The session starts when `enabled` and stops on unmount. */
export function useVaultSession({ enabled, ...sources }: VaultSessionSources & { enabled: boolean }) {
  const dropRef = useRef(sources.onDrop);
  useEffect(() => {
    dropRef.current = sources.onDrop;
  }, [sources.onDrop]);
  const [session] = useState(() => createVaultSession({ ...sources, onDrop: () => dropRef.current() }));
  const state = useSyncExternalStore(session.subscribe, session.getState);
  useEffect(() => (enabled ? session.start() : undefined), [session, enabled]);
  const { refresh, lock, locked, dismissCapture } = session;
  return { ...state, phase: vaultPhase(state), activeCapture: activeCapture(state), refresh, lock, locked, dismissCapture };
}
