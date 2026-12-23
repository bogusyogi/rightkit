import type { CheckForUpdate, UpdateDownloadEvent } from './index.js';

/** Shape the native check command returns. Carries no credential. */
export interface NativeUpdateInfo {
  version: string;
  rawJson?: Record<string, unknown>;
  /** Opaque identity of the native check; the install must present it. */
  checkId: string;
}

export interface NativeUpdateCheckOptions {
  invoke: <T>(command: string, args?: Record<string, unknown>) => Promise<T>;
  /** The host's IPC channel (`Channel` of `@tauri-apps/api/core`), delivering download events to `onEvent`. */
  createChannel: (onEvent: (event: UpdateDownloadEvent) => void) => unknown;
  /** Answers `NativeUpdateInfo`, or null when there is no update. */
  checkCommand: string;
  /** Takes `{ checkId, onEvent }`. */
  installCommand: string;
}

/**
 * The host `check` over an update check and install that run natively, so the entitlement token that authorises
 * the manifest and the download never reaches the webview.
 */
export function createNativeUpdateCheck(options: NativeUpdateCheckOptions): CheckForUpdate {
  const { invoke, createChannel, checkCommand, installCommand } = options;
  return async () => {
    const info = await invoke<NativeUpdateInfo | null>(checkCommand);
    if (!info) return null;
    return {
      version: info.version,
      rawJson: info.rawJson,
      downloadAndInstall: async (onEvent) => {
        await invoke(installCommand, {
          checkId: info.checkId,
          onEvent: createChannel(onEvent ?? (() => undefined)),
        });
      },
    };
  };
}
