-- rightkit-vault-sync-server: tombstones for files deleted while backfill is still possible (additive).
-- Rows prevent a concurrent backfill page read from resurrecting a deleted file, and are cleared
-- once backfill completes for the account or the account is erased.
CREATE TABLE IF NOT EXISTS v2_file_tombstones (
  app        TEXT NOT NULL,
  account_id TEXT NOT NULL,
  id         TEXT NOT NULL,
  PRIMARY KEY (app, account_id, id)
);
