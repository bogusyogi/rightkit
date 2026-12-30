// Typed messages between the UI thread and the crypto worker. This is the whole surface the UI has onto the vault:
// ids, search hits and, for `prepare_reveal`, one field a person asked to see. Key bytes have no message.
import type { PrfCreateOptions } from "./enroll/protocol.js";
import type { AccountSession, ProviderRedirect, RecoverySheetData, RecoveryUnlock, SignUpAction, SignUpReply } from "./signup.js";
import type { BackupFile, BrowsePage, BrowseQuery, CheckUpItem, ImportFileReport, ImportFolders, ImportPreview, RestoreReport, SyncProblem, ItemForm, ManageAction, ManageResult, PasswordStrength, RecoveryPasskeyOptions, TotpCode, Trash } from "./wasm.js";
import type { ItemDraft, ItemSummary, PasswordOptions, SearchHit, SyncStatus } from "./types.js";

/** Bounds enforced on both sides. Anything larger is refused before it is parsed. */
export const LIMITS = {
  passwordChars: 1024,
  queryChars: 256,
  searchHits: 200,
  indexedItems: 50_000,
  titleChars: 512,
  secretChars: 64 * 1024,
  recoveryChars: 512,
  bundleChars: 16 * 1024 * 1024,
} as const;

export interface WorkerStatus {
  readonly hasVault: boolean;
  readonly unlocked: boolean;
  readonly account?: string;
  /** Where the unlocked vault syncs, once set up. */
  readonly syncAddress?: string;
  /** True when this browser holds an empty, unsynced local vault with no passkey unlock on this device. */
  readonly canResetEmptyVault?: boolean;
  /** True with the vault open once a whole first pull has finished for it in this browser; absent otherwise. */
  readonly firstDownloadDone?: boolean;
}

export interface CommandMap {
  status: { params: Record<string, never>; result: WorkerStatus };
  /** First-time setup. Returns the Emergency Kit once; nothing returned here is stored by the UI. */
  enroll: { params: { password: string }; result: { account: string } };
  unlock: { params: { password: string }; result: WorkerStatus };
  /** Unlock with a remembered-browser passkey PRF output. The output buffer is transferred and zeroed on every path. */
  unlock_prf: { params: { output: Uint8Array }; result: WorkerStatus };
  /**
   * Turning passkey unlock on from the open vault (`enrollPrfUnlocked`). `prf_begin` is refused `password_required`
   * unless the password opened it just now, and after one start for that password. `run` names the start: a step of any
   * other is refused. No password or key crosses.
   */
  prf_begin: { params: Record<string, never>; result: PrfCreateOptions & { readonly run: string } };
  prf_register: { params: { run: string; credentialId: string; output: Uint8Array }; result: { verifyChallenge: string } };
  prf_verify: { params: { run: string; output: Uint8Array }; result: { enabled: true } };
  prf_abort: { params: { run: string }; result: { aborted: true } };
  lock: { params: Record<string, never>; result: WorkerStatus };
  /** Search over decrypted titles, user names and origins inside the worker. Results carry ids and row fields only. */
  query_metadata: { params: { query: string; limit?: number }; result: SearchHit[] };
  get_item: { params: { id: string }; result: ItemSummary };
  collections: { params: Record<string, never>; result: { id: string; name: string; items: number }[] };
  /** `keepSecrets` names stored secrets of an existing item to carry over; the core reads them itself, neither the worker nor the UI does. */
  save_item: { params: { draft: ItemDraft; keepSecrets?: readonly string[] }; result: ItemSummary };
  delete_item: { params: { id: string }; result: { deleted: true } };
  /** One secret field, on a deliberate user action. The caller shows it briefly, copies it, drops it. */
  prepare_reveal: { params: { id: string; field: string }; result: { value: string } };
  totp: { params: { id: string }; result: TotpCode };
  generate: { params: { options: PasswordOptions }; result: { value: string } };
  browse: { params: BrowseQuery; result: BrowsePage };
  /** What is in the trash, most recently trashed first. */
  trash: { params: Record<string, never>; result: Trash };
  /** One action on the trash or a folder. `delete_item` stays the deletion for good. */
  manage: { params: { action: ManageAction }; result: ManageResult };
  /** The form of every item type, for a new item. */
  item_forms: { params: Record<string, never>; result: readonly ItemForm[] };
  /** The form of a stored item: names every value it holds. No value. */
  item_form: { params: { id: string }; result: ItemForm };
  /** `about`: the item's title and user name, which a guesser tries first. */
  password_strength: { params: { password: string; about: readonly string[] }; result: PasswordStrength };
  /** The unsaved recovery sheet of the sign-up under way. Needs the vault open. */
  recovery_sheet: { params: Record<string, never>; result: RecoverySheetData };
  /** Who is signed in at the account site, and has that account a vault? With one, go on with `sign_in_prove`. */
  sign_in_session: { params: Record<string, never>; result: AccountSession };
  /** Level-1 sign-in: finds the vault's address. */
  sign_in: { params: { email: string; password: string; totp: string }; result: { syncAddress: string | null } };
  /** "Continue with Google / Apple": where to send this tab, and the sealed record to keep. `provider` is `google` or `apple`. */
  sign_in_provider_begin: { params: { provider: string; clientId: string; redirectUri: string }; result: ProviderRedirect };
  /** The provider's answer (`location.search + location.hash`), checked once against the sealed record. */
  sign_in_provider_returned: { params: { callback: string; tabKey: string; sealed: string }; result: { syncAddress: string | null } };
  /** Level-1 email/password rebind under the active level-1 session. */
  sign_in_bind_email: { params: { email: string; password: string; totpSeed?: string }; result: { syncAddress: string | null } };
  /** Level 2: proves the master password to the vault's server, joins the vault and syncs it down. */
  sign_in_prove: { params: { password: string }; result: { account: string } };
  /** R9 recovery: build the Cloudflare OAuth consent URL and sealed redirect state. */
  recover_cf_consent: { params: Record<string, never>; result: { url: string; tabKey: string; sealed: string } };
  /** R9 recovery: exchange the Cloudflare OAuth callback for a recovery session/ticket and PRF salt. */
  recover_cf_returned: { params: { query: string; tabKey: string; sealed: string }; result: { ok: true; prfSaltHex: string } };
  /**
   * What a recovery, or `forget_vault`, would take from this browser. `held` is null when there is no vault here.
   * `otherAccount`: it is not the vault of the Cloudflare proof; null before one. `synced`: false means it exists nowhere but here. `unsent`: changes made
   * here may not have been sent. Say it to the person and pass `replace` only on their yes.
   */
  recover_local: { params: Record<string, never>; result: { held: { otherAccount: boolean | null; synced: boolean; unsent: boolean } | null } };
  /** Change master password (C2 Worker rotate when synced, local commit when unsynced). */
  change_password: { params: { currentPassword: string; newPassword: string }; result: { changed: true; passwordChanged: boolean; syncOwed: boolean } };
  /** The new recovery code of a password reset, until `recovery_code_saved`: it survives a reload. */
  recovery_code_pending: { params: Record<string, never>; result: { code: string | null } };
  recovery_code_saved: { params: Record<string, never>; result: { saved: true } };
  /** Generate a Base32 TOTP seed and otpauth URI in Rust for account authenticator enrolment. */
  totp_enroll_prepare: { params: { email: string; issuer: string }; result: { seed: string; uri: string } };
  /** Verify a 6-digit TOTP code against a Base32 seed in Rust. */
  totp_enroll_verify: { params: { seed: string; code: string }; result: { valid: boolean } };
  /** After the Cloudflare proof: give the vault to the person signed in at the account site. */
  recover_bind_session: { params: Record<string, never>; result: { syncAddress: string | null } };
  /** R9 recovery: bind a replacement email/password login under the recovery ticket. */
  recover_bind_email: { params: { email: string; password: string; totpSeed?: string }; result: { syncAddress: string | null } };
  /** R9 + Contracts 1.2 recovery: unlock via recovery code or PRF, rotate Worker proof key, enroll, and return rotated RPR1- code. */
  /**
   * The new master password holds in every case.
   * `stored` false: this browser could not keep the vault; what it held is untouched, there is no new recovery code and
   * the old one still works. Use another browser, or `forget_vault` here and sign in.
   * `codeActive` false: the new code works only after the next sync that reaches the server. Say to keep the old one until
   * `recovery_code_active` says yes.
   */
  recover_complete: { params: RecoveryUnlock & { readonly newPassword: string; readonly replace?: true }; result: { account: string; newRecoveryCode: string; stored: boolean; codeActive: boolean } };
  /** Has the server the vault's header as it is here, so that the newest recovery code works? Asked with the vault open. */
  recovery_code_active: { params: Record<string, never>; result: { active: boolean } };
  /**
   * Remove this browser's vault, on the person's yes; `recover_local` says what is lost. The vault must be locked. Another
   * open tab cannot write it back. The passkey record of the enrolment database is erased by the page, as for a revocation.
   */
  forget_vault: { params: Record<string, never>; result: { forgotten: true } };
  /** With the vault open: create options for a recovery passkey. Refused for a vault that does not sync. */
  recovery_passkey_begin: { params: Record<string, never>; result: RecoveryPasskeyOptions };
  /** The new passkey's 32-byte PRF output. The buffer is zeroed on every path. */
  recovery_passkey_finish: { params: { output: Uint8Array }; result: { enabled: true } };
  recovery_passkey_status: { params: Record<string, never>; result: { enabled: boolean } };
  /** One step of sign-up. `checkpoint` is what the last reply asked to keep; it is read only when no setup is under way. */
  signup: { params: { action: SignUpAction; checkpoint?: string }; result: SignUpReply };
  /** Import another manager's export file. `bytes` is zeroed by the worker once read. */
  import_file: { params: { source: string; bytes: Uint8Array; folder?: string; folders?: ImportFolders }; result: ImportFileReport };
  import_preview: { params: { source: string; bytes: Uint8Array; folder?: string; folders?: ImportFolders }; result: ImportPreview };
  check_up: { params: Record<string, never>; result: readonly CheckUpItem[] };
  export_backup: { params: { password: string }; result: BackupFile };
  /** Only where this browser holds no vault. The restored vault is open and syncs with nothing. */
  restore_backup: { params: { bytes: Uint8Array; password: string }; result: RestoreReport };
  /**
   * One sync pass with the server. Refused while another runs, and after a rollback until the vault is locked and
   * unlocked. Needs the vault unlocked and a browser that is a device of the account. `serverRefused` is true only when
   * the server answered a request of this pass with 401 or 403; no answer, a 429 or a 5xx leave it false. `roster` is
   * the signed roster the pass verified, or null; give it to `Revocation.reconcilePass`.
   */
  "sync.pass": { params: Record<string, never>; result: { status: SyncStatus; serverRefused: boolean; roster: string | null; problem: SyncProblem | null } };
}

export type CommandName = keyof CommandMap;

export interface WorkerRequest<C extends CommandName = CommandName> {
  readonly seq: number;
  readonly command: C;
  readonly params: CommandMap[C]["params"];
}

export type WorkerReply =
  | { readonly seq: number; readonly ok: true; readonly result: unknown }
  | { readonly seq: number; readonly ok: false; readonly code: string; readonly message: string; readonly field?: string };

/** Posted once by the worker when it has loaded, so the UI never sends to a worker that failed to start. */
export interface WorkerReady {
  readonly ready: true;
}
