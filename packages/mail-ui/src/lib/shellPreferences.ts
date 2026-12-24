// Preferences over the shell's `rightkit_settings_*` commands. Call once, before the mail store is used.
import { createShellBackends } from "@rightkit/settings-ui/shell-adapter";
import { invoke } from "./ipc/invoke.js";
import { initPreferences } from "./preferences.js";

/** Read the preference document once; every `getPref` answers after this resolves. */
export function bootShellPreferences(): Promise<void> {
  const shell = createShellBackends({
    invoke,
    // The panel backend never subscribes (see createPanelBackend); the transport still has to name `listen`.
    async listen(event, handler) {
      const { listen } = await import("@tauri-apps/api/event");
      return listen(event, (e) => handler(e.payload as never));
    },
  });
  return initPreferences(shell.settings);
}
