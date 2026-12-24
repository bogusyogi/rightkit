import { createThemeStore, type AppShellBridge } from "@rightkit/react-shell";
import { videoAppHost } from "../../host.js";

/** Persisted light/dark/system choice, under the host's storage key. Undefined until `installThemeStore`. */
export let themeStore: ReturnType<typeof createThemeStore>;

/**
 * Creates `themeStore` under the host's `storageKey`. Call it once, before the first render and before
 * anything reads `themeStore`. `data-theme` is left unset for "system" so the OS decides in CSS.
 */
export function installThemeStore(storageKey: string) {
  themeStore = createThemeStore({ storageKey, alwaysPaintDataTheme: false });
  return themeStore;
}

/** Native side of @rightkit/react-shell: caption buttons on Windows; macOS draws
 *  its traffic lights through the overlay title bar. The caption actions reach the
 *  installed host's window (Tauri: the host's `rk_shell_window` command through @rightkit/tauri-shell). */
export const shellBridge: AppShellBridge = {
  window: {
    minimize: () => videoAppHost().window.minimize(),
    toggleMaximize: () => videoAppHost().window.toggleMaximize(),
    close: () => videoAppHost().window.close(),
  },
};

/** Quits the app at once through the shell host (Tauri: `rk_shell_quit`): no drain handlers run. */
export const quitNow = () => videoAppHost().quit({ force: true });
