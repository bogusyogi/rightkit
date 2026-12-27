/** Wire protocol name of the account operation log, reported by GET /v2/sync/health. */
export const PROTOCOL_V2 = 'rightkit-sync-v2/1';

/** Largest ciphertext one operation may carry. Equals `MAX_CIPHERTEXT` in rightkit-vault-sync (ops.rs). */
export const MAX_OP_CIPHERTEXT_BYTES = 512 * 1024;
/** Ciphertext bytes one push may carry in total (design G.5: 100 operations or 2 MiB per batch). */
export const MAX_PUSH_CIPHERTEXT_BYTES = 2 * 1_048_576;
/** Most parents an operation may name (ops.rs `MAX_PARENTS`). */
export const MAX_OP_PARENTS = 16;
/** Page size ceiling for GET /v2/sync/log. */
export const MAX_LOG_PAGE = 200;

/** One roster entry as JSON. Real entries are well under 2 KiB. */
export const MAX_ROSTER_ENTRY_BYTES = 8 * 1024;
/** Roster entries one account may hold (enrolments and revocations together). */
export const MAX_ROSTER_ENTRIES = 1024;
/** Active (not revoked) devices one account may hold. Equals `MAX_DEVICES` in rightkit-vault-sync (roster.rs). */
export const MAX_ACTIVE_DEVICES = 32;
/** A signed checkpoint as JSON. */
export const MAX_CHECKPOINT_BYTES = 4 * 1024;

/** Sealed attachments (files.ts). `MAX_ATTACHMENT_BYTES` of rightkit-password-vault plus a 16-byte tag for each 64 KiB. */
export const MAX_FILE_BYTES = 50 * 1_048_576 + 800 * 16;
export const MAX_FILES = 1000;

/** Pairing mailbox (client contract: transport.ts). */
export const PAIR_TTL_MS = 10 * 60_000;
export const PAIR_MAX_MESSAGES = 8;
/** Message body, in characters (LIMITS.relayBodyChars of the client). */
export const PAIR_MAX_BODY_CHARS = 512 * 1024;
/** Request body bytes: the body above plus JSON framing (the body may need escapes). */
export const PAIR_MAX_REQUEST_BYTES = 1_100_000;
/** After the new device has fetched the `bundle` message the slot only lingers this long, for a retry. */
export const PAIR_LINGER_MS = 60_000;
export const PAIR_IP_PER_MIN = 120;
export const PAIR_OPEN_PER_IP = 20;
export const PAIR_OPEN_PER_ACCOUNT = 10;
export const PAIR_REQUEST_PER_IP = 10;
export const PAIR_REQUEST_PER_ACCOUNT = 10;

/** Recovery. */
/** Device sign-in (device.ts). A device renews about every 9 minutes. */
export const DEVICE_CHALLENGE_TTL_MS = 2 * 60_000;
export const DEVICE_SESSION_TTL_S = 10 * 60;
export const DEVICE_IP_PER_MIN = 60;
export const DEVICE_ACCOUNT_PER_MIN = 60;
/** Single-owner deployment first-device claim attempts per client IP per minute. */
export const CLAIM_IP_PER_MIN = 10;

export const RECOVERY_CHALLENGE_TTL_MS = 2 * 60_000;
export const RECOVERY_SESSION_TTL_MS = 15 * 60_000;
export const RECOVERY_IP_PER_MIN = 30;
export const RECOVERY_ACCOUNT_PER_MIN = 20;
/** Failed proofs before the lockout starts; it then doubles from 1 minute up to a day. A quiet day resets it. */
/** How far one registration may raise the generation. A device counts password changes it never sent. */
export const RECOVERY_MAX_STEP = 10_000;
export const RECOVERY_LOCK_AFTER = 5;
export const RECOVERY_LOCK_BASE_MS = 60_000;
export const RECOVERY_LOCK_MAX_MS = 24 * 3600_000;
export const RECOVERY_SMALL_BODY_BYTES = 16 * 1024;
export const RECOVERY_META_BYTES = 64 * 1024;
export const RECOVERY_REGISTER_BYTES = 128 * 1024;
export const RECOVERY_STATEMENT_BYTES = 4 * 1024;
export const RECOVERY_ENROLL_BYTES = 32 * 1024;
export const RECOVERY_MAX_STATEMENTS = 256;
export const RECOVERY_MAX_WEBAUTHN = 8;
/** The bundle must fit the client's 2 MiB response cap. */
export const RECOVERY_BUNDLE_MAX_CHARS = 1_900_000;

export const ZERO_HASH_HEX ='0'.repeat(64);

/** Domain labels. They must match rightkit-vault-sync (ops.rs, roster.rs, checkpoint.rs, client.rs, identity.rs). */
export const DOMAIN = {
  op: 'rightkit-vault-sync/op/1',
  opId: 'rightkit-vault-sync/op-id/1',
  chain: 'rightkit-vault-sync/chain/1',
  roster: 'rightkit-vault-sync/roster/1',
  rosterHash: 'rightkit-vault-sync/roster-hash/1',
  checkpoint: 'rightkit-vault-sync/checkpoint/1',
  deviceId: 'rightkit-vault-sync/device-id/1',
  deviceSession: 'rightkit-vault-sync/device-session/1',
} as const;
