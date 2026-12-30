-- The public vault header a member stored, for a new browser that has proved the master password.
-- It holds the root key only as wrapped under the password; the Worker reads nothing in it.
CREATE TABLE IF NOT EXISTS v2_vault_header (
  app        TEXT    NOT NULL,
  account_id TEXT    NOT NULL,
  header     TEXT    NOT NULL,
  updated_at INTEGER NOT NULL,
  PRIMARY KEY (app, account_id)
);
