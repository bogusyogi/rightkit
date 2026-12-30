// The popup's requests about the vault itself. Each is one message to the background, which relays it to the app. Which
// requests are relayed and which need a click token are the core's decision; what may be done is the app's engine's. A
// secret is never put on the clipboard here: `copy` asks the app, which clears it later.
import { core, loadCore } from "./loader.js";
import type { PopupBrowser } from "./popup.js";

export const POPUP_VAULT_MESSAGE = "popup:vault";

export interface PopupItem {
  id: string;
  kind: string;
  title: string;
  username: string;
  origins: string[];
  secret_fields: string[];
  hidden_fields: string[];
  // Which one-time codes and recovery codes the item can give, as the app says.
  codes: { totp: boolean; hotp: boolean; recovery: boolean };
  revision: number;
}

export interface ItemChanges {
  title?: string;
  username?: string;
  origins?: string[];
  set_secrets?: Record<string, string>;
}

export interface NewItem {
  title: string;
  username: string;
  origins?: string[];
  password?: string;
}

export function createPopupVault(api: Pick<PopupBrowser, "runtime">) {
  async function ask<T>(method: string, params: object = {}): Promise<T> {
    const reply = await api.runtime.sendMessage({ type: POPUP_VAULT_MESSAGE, method, params });
    await loadCore();
    return core.popup_reply(reply) as T;
  }
  return {
    unlock: async (): Promise<void> => void (await ask("popup.unlock")),
    // Asks the app's window for the master password, which is never typed into the browser. Ask again for the answer.
    // `code` is this browser's pairing code, which the window shows beside its request.
    unlockInApp: () => ask<{ state: "waiting" | "open" | "refused"; code: string }>("popup.unlock_in_app"),
    // The same code, to show while a fill waits for the window's approval.
    code: async (): Promise<string> => (await ask<{ code: string }>("popup.status")).code,
    lock: async (): Promise<void> => void (await ask("popup.lock")),
    // Whether the extension stays unlocked when the computer locks or sleeps and after the browser restarts.
    keepUnlocked: async (): Promise<boolean> => (await ask<{ extension: boolean }>("popup.keep_unlocked")).extension,
    setKeepUnlocked: async (on: boolean): Promise<boolean> =>
      (await ask<{ extension: boolean }>("popup.keep_unlocked.set", { on })).extension,
    search: async (text: string): Promise<PopupItem[]> => (await ask<{ items: PopupItem[] }>("popup.search", { text })).items,
    item: (id: string) => ask<PopupItem>("popup.item", { id }),
    // The app's answer: the items last used.
    recent: () => ask<unknown>("popup.recent"),
    create: (item: NewItem) => ask<unknown>("popup.create", item),
    reveal: async (id: string, field: string): Promise<string> => (await ask<{ value: string }>("popup.reveal", { id, field })).value,
    copy: async (id: string, field: string): Promise<void> => void (await ask("popup.copy", { id, field })),
    // A password just made has no item: the app is handed the value to put on the clipboard and clear.
    copyGenerated: async (value: string): Promise<void> => void (await ask("popup.copy", { id: "generated", value })),
    totp: (id: string) => ask<{ code: string; valid_for_seconds: number; period: number }>("popup.totp", { id }),
    save: (id: string, revision: number, changes: ItemChanges) =>
      ask<PopupItem>("popup.save", { id, expected_revision: revision, ...changes }),
    generate: async (): Promise<string> => (await ask<{ value: string }>("popup.generate")).value,
  };
}

export type PopupVaultClient = ReturnType<typeof createPopupVault>;
