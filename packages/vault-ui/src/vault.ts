/**
 * The vault as the engine serves it (the core `vault.*` commands): the typed client and its shapes. Every rule, key and
 * cipher lives in the engine. Nothing here keeps a secret.
 */
import type { EngineCall } from "./engine.js";

/** The commands this client sends. */
export type VaultCommand =
  | "vault.capture.take"
  | "vault.change_password"
  | "vault.collection.add"
  | "vault.collections"
  | "vault.create"
  | "vault.delete"
  | "vault.enroll_device"
  | "vault.generate"
  | "vault.get"
  | "vault.list"
  | "vault.lock"
  | "vault.matches"
  | "vault.reveal"
  | "vault.save"
  | "vault.status"
  | "vault.totp"
  | "vault.unenroll_device"
  | "vault.unlock"
  | "vault.unlock_device";

export type ItemKind = "login" | "passkey" | "api_credential" | "ssh_key" | "card" | "note" | "identity" | "password" | "record";
export const ITEM_KINDS: readonly ItemKind[] = ["login", "passkey", "api_credential", "ssh_key", "card", "note", "identity", "password", "record"];

export type DeviceUnlockState = "unsupported" | "available" | "enrolled" | "invalidated" | "unavailable";
export interface DeviceUnlockStatus {
  state: DeviceUnlockState;
  mechanism?: string | null;
  less_protected?: boolean;
}
export interface VaultStatus {
  exists: boolean;
  unlocked: boolean;
  has_secret_key: boolean;
  device_unlock?: DeviceUnlockStatus;
  account?: string;
}
export interface Collection { id: string; name: string; items: number }

/** How an item is filed. Members this version does not know travel back unchanged. */
export interface ItemMeta { template?: string; favorite?: boolean; tags?: string[]; folder?: string; [other: string]: unknown }

/** An item as listed: everything except its secrets. `secret_fields` only names them; `vault.reveal` returns one value. */
export interface ItemSummary {
  id: string;
  collection: string;
  kind: ItemKind;
  title: string;
  username: string | null;
  origins: string[];
  fields: Record<string, string>;
  secret_fields: string[];
  /** The names in `secret_fields` that are not shown as plain rows (files, recovery codes, one-time code seeds). */
  hidden_fields: string[];
  /** Which code commands the item can answer. */
  codes: { totp: boolean; hotp: boolean; recovery: boolean };
  meta: ItemMeta;
  revision: number;
  updated_at: number;
}

export interface ItemDraft {
  id?: string;
  collection: string;
  kind: ItemKind;
  title: string;
  username?: string;
  origins: string[];
  fields: Record<string, string>;
  secrets: Record<string, string>;
  meta?: ItemMeta;
  /** Existing stored secret field names to carry over inside the engine without revealing to JS (RP-C06). */
  keep_secrets?: readonly string[];
  /** Expected revision for optimistic compare-and-swap on edit (RP-C06). */
  expected_revision?: number;
}

export interface TotpCode {
  code: string;
  valid_for_seconds: number;
  period: number;
}

export interface CapturedLogin {
  id: string;
  origin: string;
  username: string;
  password: string;
  title: string;
  item_id?: string | null;
  at: number;
}

/** What an edit changes. `secrets` holds only values the user typed; the rest of the item's secrets are kept (or dropped when named in `removeSecrets`). */
export interface ItemUpdate extends Omit<ItemDraft, "id" | "secrets"> {
  secrets: Record<string, string>;
  removeSecrets: readonly string[];
}

export interface PasswordOptions { length?: number; lower?: boolean; upper?: boolean; digits?: boolean; symbols?: boolean }

/** The typed calls over an injected engine call. */
export function createVaultClient(call: EngineCall<VaultCommand>) {
  const reveal = async (id: string, field: string): Promise<string> => (await call<{ value: string }>("vault.reveal", { id, field })).value;
  const save = (draft: ItemDraft) => call<ItemSummary>("vault.save", { ...draft });

  return {
    status: () => call<VaultStatus>("vault.status"),
    create: (password: string, collection?: string) => call<{ account: string; secret_key: string }>("vault.create", collection ? { password, collection } : { password }),
    unlock: (password: string, secretKey?: string) => call<VaultStatus>("vault.unlock", secretKey ? { password, secret_key: secretKey } : { password }),
    unlockDevice: () => call<VaultStatus>("vault.unlock_device"),
    enrollDevice: () => call<VaultStatus>("vault.enroll_device"),
    unenrollDevice: () => call<VaultStatus>("vault.unenroll_device"),
    lock: () => call<VaultStatus>("vault.lock"),
    changePassword: (newPassword: string) => call<VaultStatus>("vault.change_password", { new_password: newPassword }),
    collections: async () => (await call<{ collections: Collection[] }>("vault.collections")).collections,
    addCollection: (name: string) => call<Collection>("vault.collection.add", { name }),
    list: async () => (await call<{ items: ItemSummary[] }>("vault.list")).items,
    get: (id: string) => call<ItemSummary>("vault.get", { id }),
    matches: async (url: string) => (await call<{ items: ItemSummary[] }>("vault.matches", { url })).items,
    /** One secret field of one item, on a deliberate user action. The caller owns the value: show it briefly, copy it, drop it. */
    reveal,
    /** Live RFC 6238 TOTP code computed inside the engine (RP-C21). The seed never leaves the engine. */
    totp: (id: string) => call<TotpCode>("vault.totp", { id }),
    /** Drain browser-extension captured logins awaiting explicit owner confirmation (never auto-saved). */
    takeCaptures: async () => (await call<{ captures: CapturedLogin[] }>("vault.capture.take")).captures,
    save,
    /**
     * Save an edit without round-tripping untouched secrets through JS (RP-C06).
     * Untouched secret field names travel in `keep_secrets`, and `expected_revision` guards against concurrent edits.
     */
    update: async (current: ItemSummary, edit: ItemUpdate): Promise<ItemSummary> => {
      const secrets: Record<string, string> = {};
      for (const [name, value] of Object.entries(edit.secrets)) if (value !== "") secrets[name] = value;
      const keep_secrets = current.secret_fields.filter((name) => !(name in secrets) && !edit.removeSecrets.includes(name));
      const { removeSecrets: _removed, secrets: _typed, ...rest } = edit;
      return save({ ...rest, id: current.id, secrets, keep_secrets, expected_revision: current.revision });
    },
    remove: (id: string) => call<{ deleted: boolean }>("vault.delete", { id }),
    generate: async (options: PasswordOptions = {}) => (await call<{ value: string }>("vault.generate", { ...options })).value,
  };
}
export type VaultClient = ReturnType<typeof createVaultClient>;

/**
 * Changes the master password once it is typed the same way twice. Answers false, and sends nothing, when the two
 * differ. `drop` clears the typed values however it ends.
 */
export async function changeConfirmedPassword(
  change: (password: string) => Promise<unknown>,
  password: string,
  confirmation: string,
  drop: () => void,
): Promise<boolean> {
  try {
    if (password !== confirmation) return false;
    await change(password);
    return true;
  } finally {
    drop();
  }
}
