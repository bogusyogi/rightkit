-- rightkit-sync-worker 0.2.0: pairing mailboxes and recovery sign-in (/v2/pair, /v2/recovery).
-- Applied to every shard like 0001 to 0003. Additive only: no existing table or column changes.
-- Pairing slots live on the shard chosen by the slot id (the new device does not name its account in the URL);
-- everything else lives on the (app, account_id) home shard, except recovery session tokens, which live on the shard
-- chosen by the hash of the token. Rows that name an account carry app and account_id so erase can delete them on every shard.

-- A pairing slot: a short-lived relay mailbox opened by the approving device. It holds opaque messages only.
CREATE TABLE v2_pair_slots (
  slot        TEXT    NOT NULL PRIMARY KEY,   -- 32 lower-case hex, chosen by the approver
  app         TEXT    NOT NULL,
  account_id  TEXT    NOT NULL,               -- the account of the approver's sync token
  secret_hash TEXT    NOT NULL,               -- hex SHA-256 of the 16 invitation secret bytes; never the secret
  created_at  INTEGER NOT NULL,               -- unix ms
  expires_at  INTEGER NOT NULL,               -- unix ms; every read refuses an expired slot, the cron deletes it
  next_n      INTEGER NOT NULL DEFAULT 1,     -- n of the next message (at most 8 messages)
  has_request INTEGER NOT NULL DEFAULT 0      -- 1 once the single `request` message is stored
);
CREATE INDEX v2_pair_slots_account ON v2_pair_slots (app, account_id);
CREATE INDEX v2_pair_slots_expiry ON v2_pair_slots (expires_at);

-- One opaque message of a slot. `body` is the client's sealed or public text, stored as received.
CREATE TABLE v2_pair_messages (
  slot       TEXT    NOT NULL,
  n          INTEGER NOT NULL,                -- 1.. in arrival order
  sender     TEXT    NOT NULL,                -- 'new' | 'approver'
  kind       TEXT    NOT NULL,                -- request | offer | reveal | draft | countersignature | bundle
  body       TEXT    NOT NULL,
  created_at INTEGER NOT NULL,
  PRIMARY KEY (slot, n)
);

-- The recovery state of one account. The worker holds a verifier (an Ed25519 public key), never the recovery code.
CREATE TABLE v2_recovery (
  app        TEXT    NOT NULL,
  account_id TEXT    NOT NULL,
  verifier   TEXT    NOT NULL,                -- Ed25519 public key, hex; replaced by the next one on every enrol
  generation INTEGER NOT NULL,                -- +1 per consumed use of the code
  state      TEXT    NOT NULL DEFAULT 'active', -- 'active' | 'claimed' (an enrol is in flight, or died: fail closed)
  claimed_at INTEGER,
  meta       TEXT    NOT NULL,                -- the vault header JSON (ciphertext and public data), stored whole
  statements TEXT    NOT NULL DEFAULT '[]',   -- JSON array of the recovery statements of each enrol, in order
  webauthn   TEXT    NOT NULL DEFAULT '[]',   -- JSON array of {id, publicKey, alg, rpId, origin, signCount}
  updated_at INTEGER NOT NULL,
  PRIMARY KEY (app, account_id)
);

-- Single-use challenges (kind 'challenge' for the code proof, 'webauthn' for an assertion) and recovery session tokens
-- (kind 'session'; `id` is then the SHA-256 of the token, never the token). All expire.
CREATE TABLE v2_recovery_tokens (
  id         TEXT    NOT NULL PRIMARY KEY,
  kind       TEXT    NOT NULL,
  app        TEXT    NOT NULL,
  account_id TEXT    NOT NULL,
  lookup     TEXT    NOT NULL DEFAULT '',     -- challenge only: the lookup id the challenge was issued for
  generation INTEGER NOT NULL DEFAULT 0,      -- session only: the generation it was issued under
  created_at INTEGER NOT NULL,
  expires_at INTEGER NOT NULL
);
CREATE INDEX v2_recovery_tokens_account ON v2_recovery_tokens (app, account_id);
CREATE INDEX v2_recovery_tokens_expiry ON v2_recovery_tokens (expires_at);

-- Fixed-window counters for the routes that have no sync token (per client address and per account), and the recovery
-- lockout (scope 'rec_lock': window_start 0, count = last failure ms, strikes = failures, until = locked until ms).
-- Account keys are 'app|account_id'; address keys are a truncated hash, never the address.
CREATE TABLE v2_throttle (
  scope        TEXT    NOT NULL,
  key          TEXT    NOT NULL,
  window_start INTEGER NOT NULL,
  count        INTEGER NOT NULL DEFAULT 0,
  strikes      INTEGER NOT NULL DEFAULT 0,
  until        INTEGER NOT NULL DEFAULT 0,
  PRIMARY KEY (scope, key, window_start)
);
CREATE INDEX v2_throttle_key ON v2_throttle (key);
