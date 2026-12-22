import { useEffect, useRef } from "react";
import { emit, listen } from "@tauri-apps/api/event";
import { createTrailingDebounce, type Debounced } from "../lib/debounce.js";
import {
  isAutostart,
  listOutbox,
  type OutboxRow,
  setUnreadBadge,
  syncAll,
} from "../lib/ipc.js";
import type { View } from "../store/types.js";
import { mailHost } from "../lib/host.js";

type AppEventBindingArgs = {
  activeAccount: string | null;
  signature: string;
  openCompose: () => void;
  setView: (view: View) => void;
  handleMailto: (url: string) => void;
  countsTotal: number;
  setAutostartOn: (enabled: boolean) => void;
  setOnline: (online: boolean) => void;
  appUnlocked: boolean;
  refresh: () => Promise<void>;
  setReloadKey: (updater: (key: number) => number) => void;
  setErr: (err: string | null) => void;
  view: View;
  setOutbox: (rows: OutboxRow[]) => void;
};

export function useAppEventBindings({
  activeAccount,
  signature,
  openCompose,
  setView,
  handleMailto,
  countsTotal,
  setAutostartOn,
  setOnline,
  appUnlocked,
  refresh,
  setReloadKey,
  setErr,
  view,
  setOutbox,
}: AppEventBindingArgs) {
  useEffect(() => {
    const uns: Array<() => void> = [];
    // The shell reveals the window; these only act on what the user picked. Tray items arrive
    // as `rightkit-shell://tray` ({kind: "menu", id}), macOS menu items as
    // `rightkit-shell://menu` ({id}); the host registers the ids and names them in configureMailHost.
    const { events, menuIds } = mailHost();
    listen<{ kind: string; id?: string }>("rightkit-shell://tray", (e) => {
      if (e.payload?.kind === "menu" && e.payload.id === menuIds.trayCompose) openCompose();
    })
      .then((u) => uns.push(u))
      .catch(() => {});
    listen<{ id: string }>("rightkit-shell://menu", (e) => {
      if (e.payload?.id === menuIds.menuCompose) openCompose();
      else if (e.payload?.id === menuIds.menuSettings) setView("settings");
    })
      .then((u) => uns.push(u))
      .catch(() => {});
    return () => uns.forEach((u) => u());
    // eslint-disable-next-line react-hooks/exhaustive-deps -- openCompose/setView are recreated every render; tracking them would tear down and resubscribe these Tauri listeners on every render instead of only on account/signature change.
  }, [activeAccount, signature]);

  // The shell holds mailto links until `<event>-ready`: said once the listener is up and there is
  // an unlocked account to write from.
  useEffect(() => {
    let live = true;
    let unlisten: (() => void) | undefined;
    const { mailto } = mailHost().events;
    listen<string>(mailto, (e) => {
      if (typeof e.payload === "string") handleMailto(e.payload);
    })
      .then((u) => {
        if (!live) return u();
        unlisten = u;
        if (activeAccount && appUnlocked) return emit(`${mailto}-ready`);
      })
      .catch(() => {});
    return () => {
      live = false;
      unlisten?.();
    };
    // eslint-disable-next-line react-hooks/exhaustive-deps -- handleMailto reads the store when called; the listener changes only with the account or the lock.
  }, [activeAccount, appUnlocked]);

  // At most one badge IPC per 500 ms, always carrying the latest count.
  const badgeCountRef = useRef(countsTotal);
  const badgeSendRef = useRef<Debounced | null>(null);
  if (badgeSendRef.current === null) {
    badgeSendRef.current = createTrailingDebounce(() => {
      setUnreadBadge(badgeCountRef.current).catch(() => {});
    }, 500);
  }
  useEffect(() => {
    badgeCountRef.current = countsTotal;
    badgeSendRef.current?.();
  }, [countsTotal]);
  useEffect(() => () => badgeSendRef.current?.cancel(), []);

  useEffect(() => {
    isAutostart()
      .then(setAutostartOn)
      .catch(() => {});
  }, [setAutostartOn]);

  useEffect(() => {
    const on = () => {
      setOnline(true);
      if (!appUnlocked) return;
      syncAll()
        .then(() => {
          refresh();
          setReloadKey((k) => k + 1);
        })
        .catch((e) => setErr(String(e)));
    };
    const off = () => setOnline(false);
    window.addEventListener("online", on);
    window.addEventListener("offline", off);
    return () => {
      window.removeEventListener("online", on);
      window.removeEventListener("offline", off);
    };
  }, [appUnlocked, refresh, setErr, setOnline, setReloadKey]);

  useEffect(() => {
    if (view === "settings" && appUnlocked)
      listOutbox()
        .then(setOutbox)
        .catch(() => {});
  }, [view, appUnlocked, setOutbox]);

}
