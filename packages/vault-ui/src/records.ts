/**
 * Item detail calls: one secret, one-time codes, earlier versions, attached files and recovery codes, as the engine serves
 * them. The client names the calls and their shapes only; the engine keeps every secret and makes every rule. Refusal
 * wording and the action runner take the app's words and guard, so no copy lives here.
 */
import { EngineError, isLocked, type EngineCall } from "./engine.js";
import type { ItemSummary, TotpCode } from "./vault.js";

/** The commands this client sends. */
export type RecordCommand =
  | "vault.attachment.add"
  | "vault.attachment.remove"
  | "vault.attachment.save"
  | "vault.attachments"
  | "vault.hotp"
  | "vault.recovery_code.replace"
  | "vault.recovery_code.status"
  | "vault.recovery_code.take"
  | "vault.reveal"
  | "vault.totp"
  | "vault.version.restore"
  | "vault.version.reveal"
  | "vault.versions"
  | "vault.versions.clear";

/** The names no reveal answers: `revealable::is_revealable` in `rightkit-password-vault`, which this must match. */
const NEVER_SHOWN: readonly string[] = ["totp_seed", "totp", "hotp_seed", "passkey_record"];

/**
 * The secret names that get plain Reveal and Copy rows: every stored name the engine does not mark as hidden. Seeds, the
 * passkey record and attachment keys never get one, whatever the caller marks.
 */
export const shownSecrets = (secretFields: readonly string[], hiddenFields: readonly string[]): string[] =>
  secretFields.filter((field) => !hiddenFields.includes(field) && !NEVER_SHOWN.includes(field) && !field.startsWith("attachment."));

export interface VersionInfo {
  revision: string;
  replaced_at: number;
  title: string;
  username: string | null;
  origins: string[];
  fields: Record<string, string>;
  secret_fields: string[];
  /** The names in `secret_fields` that are not shown as plain rows. */
  hidden_fields: string[];
}

export interface AttachmentInfo {
  id: string;
  name: string;
  size: number;
  /** False on a device that has the item but not yet the sealed file. */
  stored: boolean;
}

export interface HotpCode {
  code: string;
  counter: number;
  revision: number;
}

/** How many of an item's recovery codes are left. */
export interface RecoveryCodeStatus {
  total: number;
  left: number;
}

/** The words for the engine refusals an item detail can show. The app supplies them; the code decides which applies. */
export interface RefusalWords {
  conflict: string;
  alreadyExists: string;
  attachmentMissing: string;
}

/** The guard a window runs actions under: it locks the session on a lock and passes other refusals to `fail`. */
export type ViewGuard = <T>(work: () => Promise<T>, fail?: (message: string) => void) => Promise<T | undefined>;

/** The words shown for a refusal. The engine's code decides them; a secret or the request is never shown. */
export function explainRefusal(e: unknown, words: RefusalWords, fallback: (e: unknown) => string): string {
  if (e instanceof EngineError) {
    if (e.code === "conflict") return words.conflict;
    if (e.code === "already_exists") return words.alreadyExists;
    if (e.code === "attachment_missing") return words.attachmentMissing;
  }
  return fallback(e);
}

/**
 * Runs one user action under the guard. `work` returns the success words, or nothing. A refusal is shown as plain words
 * in `setNote`; a lock is passed on so the guard can lock the session.
 */
export function runAction(
  guard: ViewGuard,
  work: () => Promise<string | undefined>,
  setNote: (message: string) => void,
  explain: (e: unknown) => string,
): void {
  setNote("");
  void guard(async () => {
    try {
      const message = await work();
      if (message) setNote(message);
    } catch (e) {
      if (isLocked(e)) throw e;
      setNote(explain(e));
    }
  }, setNote);
}

/** The typed calls over an injected engine call. Nothing is logged here: inputs and results may hold secrets. */
export function createRecordClient(call: EngineCall<RecordCommand>) {
  return {
    /** One secret field, on a deliberate user action. The caller owns the value: show it briefly, copy it, drop it. */
    reveal: async (id: string, field: string): Promise<string> => (await call<{ value: string }>("vault.reveal", { id, field })).value,
    /** Live RFC 6238 code. The seed never leaves the engine. */
    totp: (id: string) => call<TotpCode>("vault.totp", { id }),
    /** The next HOTP code. The engine moves the counter and saves the item, so the revision changes. */
    hotp: (id: string, expectedRevision: number) => call<HotpCode>("vault.hotp", { id, expected_revision: expectedRevision }),
    versions: {
      list: async (id: string): Promise<VersionInfo[]> => (await call<{ versions: VersionInfo[] }>("vault.versions", { id })).versions,
      reveal: async (id: string, revision: string, field: string): Promise<string> =>
        (await call<{ value: string }>("vault.version.reveal", { id, revision, field })).value,
      restore: (id: string, revision: string) => call<ItemSummary>("vault.version.restore", { id, revision }),
      clear: (id: string) => call<ItemSummary>("vault.versions.clear", { id }),
    },
    attachments: {
      list: async (id: string): Promise<AttachmentInfo[]> => (await call<{ attachments: AttachmentInfo[] }>("vault.attachments", { id })).attachments,
      /** Seals the file at `path` (a full path) into the item. The engine refuses unless `expectedRevision` is the item's current revision. */
      add: (id: string, expectedRevision: number, path: string) =>
        call<{ item: ItemSummary; attachment: AttachmentInfo }>("vault.attachment.add", { id, expected_revision: expectedRevision, path }),
      /** Writes an attachment out to `path` (a full path). Without `replace` an existing file is refused with `already_exists`. */
      save: (id: string, attachment: string, path: string, replace: boolean) =>
        call<{ saved: boolean }>("vault.attachment.save", { id, attachment, path, replace }),
      remove: (id: string, expectedRevision: number, attachment: string) =>
        call<ItemSummary>("vault.attachment.remove", { id, expected_revision: expectedRevision, attachment }),
    },
    recoveryCodes: {
      status: (id: string) => call<RecoveryCodeStatus>("vault.recovery_code.status", { id }),
      /** Takes the next unused recovery code. It is consumed by this call. */
      take: async (id: string, expectedRevision: number): Promise<string> =>
        (await call<{ value: string }>("vault.recovery_code.take", { id, expected_revision: expectedRevision })).value,
      /** Replaces the whole list. `codes` is the new list, one code per line. */
      replace: (id: string, expectedRevision: number, codes: string) =>
        call<RecoveryCodeStatus>("vault.recovery_code.replace", { id, expected_revision: expectedRevision, codes }),
    },
  };
}

export type RecordClient = ReturnType<typeof createRecordClient>;

/** A save that found a file already at the chosen place, waiting for the person to choose to replace it. */
export interface PendingReplace {
  attachment: string;
  path: string;
}

type AttachmentSaver = Pick<RecordClient["attachments"], "save">;

/** Saves without replacing. Answers what is waiting to be replaced when a file is already there, else undefined. */
export async function saveAttachment(attachments: AttachmentSaver, id: string, attachment: string, path: string): Promise<PendingReplace | undefined> {
  try {
    await attachments.save(id, attachment, path, false);
  } catch (e) {
    if (e instanceof EngineError && e.code === "already_exists") return { attachment, path };
    throw e;
  }
  return undefined;
}

/** Writes over the file the person confirmed. Only ever given what `saveAttachment` answered. */
export const replaceAttachment = (attachments: AttachmentSaver, id: string, pending: PendingReplace) =>
  attachments.save(id, pending.attachment, pending.path, true);
