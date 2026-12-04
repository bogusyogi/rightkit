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

export const ZERO_HASH_HEX = '0'.repeat(64);

/** Domain labels. They must match rightkit-vault-sync (ops.rs, roster.rs, checkpoint.rs, client.rs, identity.rs). */
export const DOMAIN = {
  op: 'rightkit-vault-sync/op/1',
  opId: 'rightkit-vault-sync/op-id/1',
  chain: 'rightkit-vault-sync/chain/1',
  roster: 'rightkit-vault-sync/roster/1',
  rosterHash: 'rightkit-vault-sync/roster-hash/1',
  checkpoint: 'rightkit-vault-sync/checkpoint/1',
  deviceId: 'rightkit-vault-sync/device-id/1',
} as const;
