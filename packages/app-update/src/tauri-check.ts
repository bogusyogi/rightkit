import type { CheckForUpdate, RuntimeUpdate } from './index.js';

/** The part of `@tauri-apps/plugin-updater`'s `Update` that a runtime update needs. */
export type TauriUpdaterUpdate = Pick<RuntimeUpdate, 'version' | 'downloadAndInstall' | 'rawJson'>;

/**
 * The host `check` of `createAutoUpdateClient` over the Tauri updater plugin. The app passes the plugin's own `check`, so
 * this package needs no Tauri dependency.
 */
export function tauriUpdateCheck(check: () => Promise<TauriUpdaterUpdate | null>): CheckForUpdate {
  return async () => {
    const update = await check();
    return update
      ? { version: update.version, downloadAndInstall: update.downloadAndInstall.bind(update), rawJson: update.rawJson }
      : null;
  };
}
