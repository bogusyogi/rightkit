-- What the service keeps about a person (contract C4): a login, a vault address and the id of the
-- Cloudflare account it is in, and for the email route a check value and an optional authenticator seed. Nothing sealed, no key, no Cloudflare token.
CREATE TABLE IF NOT EXISTS accounts (
  account_id      TEXT NOT NULL PRIMARY KEY,
  login_identity  TEXT NOT NULL UNIQUE,
  sync_worker_url TEXT,
  -- The Cloudflare account the vault was set up in, by its id: only its owner can prove the vault.
  cloudflare_account TEXT,
  password_check  TEXT,
  totp_seed       TEXT
);
CREATE INDEX IF NOT EXISTS accounts_worker ON accounts (sync_worker_url);
-- Short-lived rows only: one-use ids (tickets, codes) and failed-attempt counters.
CREATE TABLE IF NOT EXISTS v2_auth_once (
  id         TEXT    NOT NULL PRIMARY KEY,
  expires_at INTEGER NOT NULL
);
CREATE TABLE IF NOT EXISTS v2_proof_throttle (
  key           TEXT    NOT NULL PRIMARY KEY,
  window_start  INTEGER NOT NULL,
  failures      INTEGER NOT NULL,
  level         INTEGER NOT NULL,
  blocked_until INTEGER NOT NULL
);
