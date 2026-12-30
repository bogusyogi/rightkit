-- Browser sign-in (contracts C2 and C3). The proof key is public but is never served: with it, a copy of
-- the salt would be enough to test password guesses offline.
CREATE TABLE IF NOT EXISTS v2_worker_auth (
  app        TEXT    NOT NULL,
  account_id TEXT    NOT NULL,
  public_key TEXT    NOT NULL,
  salt       TEXT    NOT NULL,
  kdf        TEXT    NOT NULL,
  updated_at INTEGER NOT NULL,
  PRIMARY KEY (app, account_id)
);
-- Challenge nonces (removed when used) and ticket ids already seen.
CREATE TABLE IF NOT EXISTS v2_auth_once (
  id         TEXT    NOT NULL PRIMARY KEY,
  expires_at INTEGER NOT NULL
);
CREATE INDEX IF NOT EXISTS v2_auth_once_expiry ON v2_auth_once (expires_at);
-- Failed-proof throttle, per account and per address digest.
CREATE TABLE IF NOT EXISTS v2_proof_throttle (
  key           TEXT    NOT NULL PRIMARY KEY,
  window_start  INTEGER NOT NULL,
  failures      INTEGER NOT NULL,
  level         INTEGER NOT NULL,
  blocked_until INTEGER NOT NULL
);
