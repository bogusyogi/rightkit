-- rightkit-sync-worker 0.2.0: per-account operation log, device roster and checkpoint floor (/v2/sync).
-- Applied to every shard like 0001 and 0002. Additive only: no v1 table or column changes.
-- Everything is keyed by (app, account_id), so an account's rows live on its home shard and never mix with another's.
-- Ciphertext is stored as received; the worker holds no key. Hashes and keys are lower-case hex.

-- The signed roster, opaque, in order. `entry` is the JSON the client sent; the other columns are indexes over it.
CREATE TABLE v2_roster (
  app        TEXT    NOT NULL,
  account_id TEXT    NOT NULL,
  seq        INTEGER NOT NULL,             -- 1 for the first entry, then one more each (gap-free)
  hash       TEXT    NOT NULL,             -- roster-hash of the entry; the next entry's prev_hash
  prev_hash  TEXT    NOT NULL,             -- zeros for seq 1
  action     TEXT    NOT NULL,             -- 'Enroll' | 'Revoke'
  device     TEXT    NOT NULL,             -- device enrolled or revoked
  signer     TEXT    NOT NULL,
  log_seq    INTEGER NOT NULL,             -- the signer's verified log position, as signed
  entry      TEXT    NOT NULL,             -- the RosterEntry JSON, stored whole
  created_at INTEGER NOT NULL,             -- unix ms
  PRIMARY KEY (app, account_id, seq)
);

-- The minimal public data the worker acts on, plus each device's newest checkpoint (the rollback floor).
CREATE TABLE v2_devices (
  app         TEXT    NOT NULL,
  account_id  TEXT    NOT NULL,
  device      TEXT    NOT NULL,
  sign_key    TEXT    NOT NULL,            -- Ed25519 public key, hex
  enrolled_seq INTEGER NOT NULL,           -- roster seq of the enrolment
  revoked_seq INTEGER,                     -- roster seq of the revocation; NULL while active
  revoked_at  INTEGER,                     -- unix ms
  ck_counter  INTEGER NOT NULL DEFAULT 0,  -- counter of the newest accepted checkpoint; 0 = none
  ck_seq      INTEGER NOT NULL DEFAULT 0,  -- its log position: the floor for this device
  ck_body     TEXT,                        -- the SignedCheckpoint JSON, stored whole
  ck_at       INTEGER,                     -- unix ms
  PRIMARY KEY (app, account_id, device)
);

-- The operation log: gap-free (seq = previous + 1), hash-chained (link = H(prev link, seq, envelope hash)).
CREATE TABLE v2_log (
  app        TEXT    NOT NULL,
  account_id TEXT    NOT NULL,
  seq        INTEGER NOT NULL,             -- server_seq, 1.. with no gap
  op_id      TEXT    NOT NULL,             -- envelope hash of the op, hex
  link       TEXT    NOT NULL,             -- chain link at this seq
  prev_link  TEXT    NOT NULL,             -- chain link at seq - 1 (zeros for seq 1)
  device     TEXT    NOT NULL,
  size_bytes INTEGER NOT NULL,             -- ciphertext length
  bytes_cum  INTEGER NOT NULL,             -- running total of size_bytes up to and including this row (storage cap)
  op         TEXT    NOT NULL,             -- the SignedOp JSON without its ciphertext
  ciphertext BLOB,                         -- sealed bytes; NULL for a tombstone
  created_at INTEGER NOT NULL,             -- unix ms
  PRIMARY KEY (app, account_id, seq),
  UNIQUE (app, account_id, op_id)
);
