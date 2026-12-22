// The title bar's behaviour: app tabs, settings entry, appearance choice and window controls.
import { useAppStore, APP_OF } from "../store/index.js";
import type { View } from "../store/types.js";
import { APP_SWITCHER_VIEW_BY_ID } from "../lib/shortcuts.js";
import { noteWindowHiddenForIdle, noteWindowVisibleForIdle, shellWindow } from "../lib/ipc.js";
import { reportFailure } from "../lib/reportFailure.js";
import { offersAppView } from "./useMailShortcuts.js";

/** The handlers for platform-ui's createWindowControls. The idle notes go first. */
export function mailWindowControlActions() {
  return {
    minimize: async () => {
      noteWindowHiddenForIdle().catch((e) => reportFailure("titlebar.idle-hidden", e));
      await shellWindow("minimize").catch((e) => reportFailure("titlebar.minimize", e));
    },
    toggleMaximize: async () => {
      noteWindowVisibleForIdle().catch((e) => reportFailure("titlebar.idle-visible", e));
      await shellWindow("toggle-maximize").catch((e) => reportFailure("titlebar.toggle-maximize", e));
    },
    close: async () => {
      await shellWindow("close").catch((e) => reportFailure("titlebar.close", e));
    },
  };
}

export function useAppSwitcher() {
  const view = useAppStore((s) => s.view);
  const setView = useAppStore((s) => s.setView);
  const setOpenThread = useAppStore((s) => s.setOpenThread);
  const accounts = useAppStore((s) => s.accounts);
  const pickTheme = useAppStore((s) => s.pickTheme);
  const pickFont = useAppStore((s) => s.pickFont);
  const themeChoice = useAppStore((s) => s.themeChoice);
  const fontChoice = useAppStore((s) => s.fontChoice);

  function go(next: View) {
    setView(next);
    setOpenThread(null);
  }
  const active = APP_OF[view];
  return {
    /** In the order of the Ctrl/Cmd+1..6 keys, so tabs and keys cannot disagree. */
    apps: Object.values(APP_SWITCHER_VIEW_BY_ID)
      .map((v) => ({ app: APP_OF[v], view: v as View }))
      .filter(({ app }) => offersAppView(app))
      .map(({ app, view: v }) => ({
        app,
        view: v,
        active: active === app,
        disabled: accounts.length === 0 && app !== "mail",
        open: () => go(v),
      })),
    settings: { active: view === "settings", open: () => go("settings") },
    appearance: {
      /** undefined while the theme follows the system. */
      preset: themeChoice === "auto" ? undefined : themeChoice,
      font: fontChoice,
      pickTheme,
      pickFont,
    },
    go,
  };
}
