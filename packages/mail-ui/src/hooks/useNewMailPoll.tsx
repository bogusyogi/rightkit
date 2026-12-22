// New mail and ended snoozes, as the mail engine reports them ("mail-new"). The shell posts
// the desktop notification (with its sound); this only refreshes what the window shows, and
// chimes when desktop notifications are off. Extracted from App.
import { useEffect } from "react";
import { listen } from "@tauri-apps/api/event";
import { useAppStore } from "../store/index.js";
import { unreadCounts } from "../lib/ipc.js";
import { playChime } from "../lib/sound.js";

export function useNewMailPoll() {
  useEffect(() => {
    let live = true;
    const unlisten = listen<{ account_id: string; count: number }>("mail-new", (event) => {
      if (!live) return;
      // Read at event time, so opening a thread or compose never restarts the listener.
      const s = useAppStore.getState();
      const { account_id, count } = event.payload;
      if (count > 0 && s.soundOn && !s.notifyOn && s.notifyAccounts[account_id] !== false) {
        playChime();
      }
      unreadCounts()
        .then((c) => {
          if (live) s.setCounts(c);
        })
        .catch(() => {});
      // A woken snooze changes no mail, so no sync-complete reloads the list for it.
      if (count === 0 && !s.openThread && !s.compose) s.setReloadKey((k) => k + 1);
    }).catch(() => null);
    return () => {
      live = false;
      unlisten.then((u) => u && u()).catch(() => {});
    };
  }, []);
}
