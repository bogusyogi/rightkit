/**
 * The renderer side of a native concealed clipboard. The host marks the copy concealed and clears it only while the
 * clipboard still holds it, so clipboard reads never reach the webview. The result is the `ConcealedClipboard` port of
 * `@rightkit/vault-ui`'s `createSecretClipboard`, declared by shape so this package stays dependency-free.
 */
import { tauriTransport, type ShellTransport } from './index.js';

export interface ConcealedClipboardCommands {
  /** Takes `{ value }`. */
  copy: string;
  /** Answers whether the clipboard still held the copy and was cleared. */
  clear: string;
}

export const CONCEALED_CLIPBOARD_COMMANDS: ConcealedClipboardCommands = {
  copy: 'clipboard_copy_secret',
  clear: 'clipboard_clear_secret',
};

export function createConcealedClipboard(
  { invoke }: Pick<ShellTransport, 'invoke'>,
  commands: ConcealedClipboardCommands = CONCEALED_CLIPBOARD_COMMANDS,
) {
  return {
    copy: async (value: string): Promise<void> => {
      await invoke<boolean>(commands.copy, { value });
    },
    clear: (): Promise<boolean> => invoke<boolean>(commands.clear),
  };
}

/** `createConcealedClipboard` over the Tauri webview; `undefined` outside one, where the page clipboard is all there is. */
export function tauriConcealedClipboard(commands?: ConcealedClipboardCommands) {
  if (!('__TAURI_INTERNALS__' in globalThis)) return undefined;
  return createConcealedClipboard(tauriTransport(), commands);
}
