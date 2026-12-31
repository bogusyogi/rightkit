// Everything a mail window does besides drawing itself: the send and label lifecycles, background
// loads and events, keyboard shortcuts, app lock, undo, and the banners above the content.
import { useEffect, useMemo, useRef, useState } from "react";
import { blockNativeContextMenu } from "@rightkit/platform-ui";
import { useAppStore } from "../store/index.js";
import type { View } from "../store/types.js";
import { listen } from "@tauri-apps/api/event";
import { appLockStatus, browserQaEnabled, setAutoLock, unlockApp, type AppLockStatus } from "../lib/ipc.js";
import { computeListSource, unreadFor } from "../lib/mail.js";
import { getPref, setPref } from "../lib/preferences.js";
import { reportFailure } from "../lib/reportFailure.js";
import { useSend } from "../hooks/useSend.js";
import { useLabelActions } from "../hooks/useLabelActions.js";
import { useRemoteImages } from "../hooks/useRemoteImages.js";
import { useNewMailPoll } from "../hooks/useNewMailPoll.js";
import { useSearchRouting } from "../hooks/useSearchRouting.js";
import { useAppDataEffects } from "../hooks/useAppDataEffects.js";
import { useAppEventBindings } from "../hooks/useAppEventBindings.js";
import { useAppSwitcherShortcuts, useMailShortcuts } from "./useMailShortcuts.js";
import { openMailto, undoLastAction } from "./mailActions.js";

const QA_ROUTES: Record<string, View> = {
  inbox: "inbox",
  settings: "settings",
  calendar: "calendar",
  tasks: "tasks",
  drive: "drive",
  contacts: "contacts",
  people: "contacts",
  meet: "meet",
};

/** Open the view named by the URL hash. For a development build under browser QA only. */
export function useHashViewRoute(enabled: boolean): void {
  const setView = useAppStore((s) => s.setView);
  const [hash, setHash] = useState(() => (typeof window === "undefined" ? "" : window.location.hash));
  useEffect(() => {
    const update = () => setHash(window.location.hash);
    update();
    window.addEventListener("hashchange", update);
    return () => window.removeEventListener("hashchange", update);
  }, []);
  useEffect(() => {
    if (!(enabled && browserQaEnabled())) return;
    const route = hash.slice(1);
    if (Object.hasOwn(QA_ROUTES, route)) setView(QA_ROUTES[route]);
  }, [enabled, hash, setView]);
}

/** The app lock: whether content may show, and the unlock action of a lock screen. */
export function useAppLock() {
  const status = useAppStore((s) => s.appLock);
  const setAppLock = useAppStore((s) => s.setAppLock);
  const setErr = useAppStore((s) => s.setErr);
  const refresh = useAppStore((s) => s.refresh);
  const setReloadKey = useAppStore((s) => s.setReloadKey);
  const [unlocking, setUnlocking] = useState(false);
  const unlocked = !status || status.state === "disabled" || status.state === "unlocked";

  // Hand the saved auto-lock time to the shell, and follow the locks it closes by itself. The focus
  // read covers an event missed while the window was suspended.
  useEffect(() => {
    setAutoLock(getPref("autoLockMinutes")).catch((e) => reportFailure("app.auto-lock", e));
    const locked = listen<AppLockStatus>("rightkit-mail://auto-locked", (e) => setAppLock(e.payload));
    locked.catch((e) => reportFailure("app.auto-lock-listen", e));
    const reread = () => {
      appLockStatus()
        .then(setAppLock)
        .catch((e) => reportFailure("app.lock-status", e));
    };
    window.addEventListener("focus", reread);
    return () => {
      window.removeEventListener("focus", reread);
      locked.then((un) => un()).catch((e) => reportFailure("app.auto-lock-unlisten", e));
    };
  }, [setAppLock]);

  async function unlock() {
    if (unlocking) return;
    setUnlocking(true);
    try {
      const next = await unlockApp();
      setAppLock(next);
      if (next.state === "unlocked" || next.state === "disabled") {
        await refresh();
        setReloadKey((k) => k + 1);
      }
    } catch (e) {
      setErr(String(e));
    } finally {
      setUnlocking(false);
    }
  }
  const unavailable = status?.state === "unavailable";
  return {
    status,
    unlocked,
    /** True when the lock screen must cover the window. */
    locked: !unlocked,
    unlocking,
    unavailable,
    /** False while an unlock runs or this device cannot unlock; the lock screen's button follows it. */
    canUnlock: !unlocking && !unavailable,
    reason: status?.state === "unavailable" ? status.reason : undefined,
    unlock,
  };
}

/** The offline, error and failed-sync banners above the content. */
export function useMailBanners() {
  const online = useAppStore((s) => s.online);
  const err = useAppStore((s) => s.err);
  const setErr = useAppStore((s) => s.setErr);
  const accounts = useAppStore((s) => s.accounts);
  const view = useAppStore((s) => s.view);
  return {
    offline: !online,
    error: err,
    /** The error the banner shows: none on the settings view, which shows its own error. */
    errorBanner: view === "settings" ? null : err,
    dismissError: () => setErr(null),
    /** Accounts whose last sync failed; 0 outside the inbox. */
    syncFailures: view === "inbox" ? accounts.filter((a) => a.last_error).length : 0,
  };
}

export interface MailAppOptions {
  /** Pass the host's development-build flag to allow the QA hash route. */
  hashRoutes?: boolean;
}

/** Call once, at the top of the mail window. */
export function useMailApp({ hashRoutes = false }: MailAppOptions = {}) {
  const view = useAppStore((s) => s.view);
  const setView = useAppStore((s) => s.setView);
  const threads = useAppStore((s) => s.threads);
  const results = useAppStore((s) => s.results);
  const query = useAppStore((s) => s.query);
  const unreadOnly = useAppStore((s) => s.unreadOnly);
  const sortMode = useAppStore((s) => s.sortMode);
  const activeAccount = useAppStore((s) => s.activeAccount);
  const openThread = useAppStore((s) => s.openThread);
  const readingPane = useAppStore((s) => s.readingPane);
  const compose = useAppStore((s) => s.compose);
  const counts = useAppStore((s) => s.counts);
  const refresh = useAppStore((s) => s.refresh);
  const setErr = useAppStore((s) => s.setErr);
  const signature = useAppStore((s) => s.signature);
  const density = useAppStore((s) => s.density);
  const openCompose = useAppStore((s) => s.openCompose);
  const setAutostartOn = useAppStore((s) => s.setAutostartOn);
  const setOnline = useAppStore((s) => s.setOnline);
  const setOutbox = useAppStore((s) => s.setOutbox);
  const setReloadKey = useAppStore((s) => s.setReloadKey);
  const appLock = useAppLock();

  const searchRef = useRef<HTMLInputElement>(null);
  const listScrollRef = useRef<HTMLDivElement>(null); // the content scroll parent
  const splitListScrollRef = useRef<HTMLDivElement>(null);
  const activeListScrollRef = readingPane && openThread ? splitListScrollRef : listScrollRef;

  useHashViewRoute(hashRoutes);

  // Hydrate account metadata, unread counts and the active account before the app switcher
  // depends on them.
  useEffect(() => {
    refresh().catch((e) => reportFailure("app.bootstrap-refresh", e));
  }, [refresh]);

  // The send and draft lifecycle outlives the compose window, so it lives here.
  const send = useSend();
  const labelActions = useLabelActions();
  useRemoteImages();
  useNewMailPoll();
  useSearchRouting();
  useAppDataEffects();

  // `threads` is already scoped by the backend (account and folder). Memoized so its identity is
  // stable across unrelated re-renders.
  const listSource = useMemo(
    () => computeListSource(threads, results, query, unreadOnly, sortMode),
    [threads, results, query, unreadOnly, sortMode],
  );

  useMailShortcuts({ searchRef, listSource, closeCompose: send.closeCompose, doUndo: undoLastAction });
  useAppSwitcherShortcuts();

  useEffect(() => {
    setPref("density", density);
  }, [density]);

  // The row heights in the host's tokens.css follow this attribute.
  useEffect(() => {
    document.documentElement.dataset.density = density;
  }, [density]);

  // No default webview context menu; surfaces open their own.
  useEffect(() => blockNativeContextMenu(), []);

  useAppEventBindings({
    activeAccount,
    signature,
    openCompose,
    setView,
    handleMailto: openMailto,
    countsTotal: counts?.primary ?? counts?.total ?? 0,
    setAutostartOn,
    setOnline,
    appUnlocked: appLock.unlocked,
    refresh,
    setReloadKey,
    setErr,
    view,
    setOutbox,
  });

  const composeOpen = !!compose;
  /** Where the reader goes: beside the list, in its place, or nowhere. */
  const reader = view === "inbox" && openThread ? (readingPane ? ("split" as const) : ("full" as const)) : null;
  /** Which surfaces show for this view and lock state. */
  const surfaces = {
    sidebar: view !== "meet",
    searchBar: view === "inbox",
    heldWorkBar: view === "inbox" && appLock.unlocked,
    /** The inbox list, unless the reader sits beside it. */
    inboxList: view === "inbox" && reader !== "split",
    draftsDock: appLock.unlocked && !composeOpen,
    approvalCard: appLock.unlocked,
  };

  return {
    view,
    density,
    composeOpen,
    hasOpenThread: Boolean(openThread),
    reader,
    surfaces,
    refs: { searchRef, listScrollRef, splitListScrollRef, activeListScrollRef },
    send,
    labelActions,
    appLock,
    undo: undoLastAction,
    unreadFor: (accountId: string) => unreadFor(counts, accountId),
  };
}
