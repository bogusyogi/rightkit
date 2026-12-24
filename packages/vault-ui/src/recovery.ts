/**
 * Recovery and backup, as the engine serves them (`vault.recovery.*`, `vault.backup.*`, window-only). The client names the
 * calls and their shapes only. The access recovery code and the Secret Key cross it as the answer to one call each, to be
 * shown for a moment (the kit, on Reveal) or until the person has written them down (the code), and then dropped.
 */
import type { EngineCall } from "./engine.js";
import type { SyncSeverity } from "./sync.js";

/** The file extension of a sealed backup, without the dot (the engine's `EXTENSION` in the sync driver's `backup.rs`). */
export const BACKUP_EXTENSION = "rkbackup";

/** The commands of the recovery client. */
export type RecoveryCommand = "vault.backup.export" | "vault.backup.restore" | "vault.recovery.kit" | "vault.recovery.rotate" | "vault.recovery.setup" | "vault.recovery.status";

/** The commands of the backup client. */
export type BackupCommand = "vault.backup.configure" | "vault.backup.drill" | "vault.backup.run" | "vault.backup.status";

/** `recovery_stale` means the sync server's recovery state is behind this device: rotate to bring it up. */
export type RecoveryCode = "ok" | "recovery_not_set" | "recovery_stale";

export interface RecoveryStatus {
  account: string;
  state: "not_set" | "active" | "stale";
  /** A `RecoveryCode`; typed loosely because a newer engine may add codes. */
  code: string;
  offer: "setup" | "rotate" | null;
  /** Why the state is stale: `generation` (this device is ahead), `header` (the password changed), `unconfirmed` (an answer was lost). */
  reasons: string[];
  generation: number;
  registered_generation: number | null;
  /** Unix seconds. */
  registered_at: number | null;
  /** Whether a sync server is set, and whether a sync token is stored: both are needed to set a code. */
  configured: boolean;
  token_present: boolean;
}

export interface EmergencyKit {
  account: string;
  generation: number;
  has_secret_key: boolean;
  /** Present only when it was asked for. */
  secret_key?: string;
}

export interface IssuedCode {
  /** The access recovery code. It is shown once; the engine keeps nothing that can show it again. */
  code: string;
  generation: number;
  account: string;
  /** False when this device could not write its own note of it; the code works and status will ask for a rotate. */
  state_saved: boolean;
}

export interface BackupWritten {
  path: string;
  bytes: number;
  account: string;
  created_at: number;
}

/**
 * A restore turns sync off and gives this device a new identity. `old_sync_state` is set when this device had sync state
 * before the restore: it was moved aside on this device, not deleted. Its path is not shown.
 */
export interface BackupRestored {
  restored: boolean;
  account: string;
  generation: number;
  unlocked: boolean;
  old_sync_state: string | null;
}

/** `vault.backup.status`: the automatic backup settings and its record. Unix seconds; ages in seconds. */
export interface BackupStatus {
  configured: boolean;
  folder: string | null;
  every_hours: number | null;
  keep: number | null;
  last_at: number | null;
  last_age_secs: number | null;
  last_error: string | null;
  last_drill_at: number | null;
  due: boolean;
}

/** What a backup was found to hold. `attachments_missing` counts attached files that are absent or altered. */
export interface BackupCounts {
  items: number;
  attachments: number;
  attachments_missing: number;
}

/** `vault.backup.run`: the counts, and the name of the file written in the backup folder. */
export interface BackupRun extends BackupCounts {
  file: string;
}

/** The typed recovery calls over an injected engine call. */
export function createRecoveryClient(call: EngineCall<RecoveryCommand>) {
  return {
    status: () => call<RecoveryStatus>("vault.recovery.status"),
    kit: (reveal: boolean) => call<EmergencyKit>("vault.recovery.kit", { reveal }),
    setup: () => call<IssuedCode>("vault.recovery.setup"),
    rotate: () => call<IssuedCode>("vault.recovery.rotate"),
    exportBackup: (path: string, overwrite = false) => call<BackupWritten>("vault.backup.export", { path, overwrite }),
    /** Into an empty vault slot only. A wrong password or Secret Key writes nothing. Sync is off afterwards. */
    restoreBackup: (path: string, password: string, secretKey: string) =>
      call<BackupRestored>("vault.backup.restore", { path, password, secret_key_kit: secretKey }),
  };
}

/** The typed backup calls over an injected engine call. */
export function createBackupClient(call: EngineCall<BackupCommand>) {
  return {
    status: () => call<BackupStatus>("vault.backup.status"),
    /**
     * An empty `folder` turns automatic backups off. `every_hours` and `keep` are left to the engine's usual values when
     * null. The engine checks the ranges and refuses a folder that is not a full path.
     */
    configure: (folder: string, everyHours: number | null, keep: number | null) =>
      call<BackupStatus>("vault.backup.configure", { folder, every_hours: everyHours, keep }),
    run: () => call<BackupRun>("vault.backup.run"),
    /** A full restore in memory with the password and Secret Key. Writes nothing; records the check on success. */
    drill: (path: string, password: string, secretKey: string) =>
      call<BackupCounts>("vault.backup.drill", { path, password, secret_key_kit: secretKey }),
  };
}

export type RecoveryClient = ReturnType<typeof createRecoveryClient>;
export type BackupClient = ReturnType<typeof createBackupClient>;

/** Whether a recovery code can be set or rotated now: a sync server is set and its token is stored. */
export const recoveryReady = (status: RecoveryStatus | undefined): boolean => status?.configured === true && status.token_present;

/**
 * The call a status leads to: the engine's own offer. With nothing on offer (an active code) a set code is rotated; only
 * an account with none is set up.
 */
export const recoveryAction = (status: RecoveryStatus): "setup" | "rotate" => status.offer ?? (status.state === "not_set" ? "setup" : "rotate");

/** Severity of a recovery status: a stale code is `bad`, an active one `ok`, none set `idle`. */
export const recoverySeverity = (status: RecoveryStatus): SyncSeverity =>
  status.state === "stale" ? "bad" : status.state === "active" ? "ok" : "idle";

/** The reasons to show: only a stale code has any that ask for something. */
export const staleReasons = (status: RecoveryStatus): readonly string[] => (status.state === "stale" ? status.reasons : []);

/** A whole number typed in a form field. Empty means the engine's usual value. Anything else is refused here. */
export function wholeOrEmpty(text: string): number | null | "bad" {
  const t = text.trim();
  if (t === "") return null;
  if (!/^\d+$/.test(t)) return "bad";
  return Number(t);
}

/** The automatic backup settings as a form holds them. */
export interface BackupForm {
  folder: string;
  everyHours: string;
  keep: string;
}

export const backupForm = (status: BackupStatus): BackupForm => ({
  folder: status.folder ?? "",
  everyHours: status.every_hours === null ? "" : String(status.every_hours),
  keep: status.keep === null ? "" : String(status.keep),
});

/** What `configure` takes from a form, or which number in it is not a whole number. */
export function parseBackupForm(form: BackupForm): { folder: string; everyHours: number | null; keep: number | null } | { error: "every_hours" | "keep" } {
  const everyHours = wholeOrEmpty(form.everyHours);
  if (everyHours === "bad") return { error: "every_hours" };
  const keep = wholeOrEmpty(form.keep);
  if (keep === "bad") return { error: "keep" };
  return { folder: form.folder.trim(), everyHours, keep };
}

/** Sends a password and Secret Key once, and drops both however the call ends. */
export async function spendSecrets<T>(
  password: string,
  secretKey: string,
  call: (password: string, secretKey: string) => Promise<T>,
  drop: () => void,
): Promise<T> {
  try {
    return await call(password, secretKey.trim());
  } finally {
    drop();
  }
}
