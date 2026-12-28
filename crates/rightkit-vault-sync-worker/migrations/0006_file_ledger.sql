-- rightkit-vault-sync-server: durable ledger of sealed files (additive).
-- Files stored before this migration are added lazily on the account's first file request.
CREATE TABLE IF NOT EXISTS v2_files (
  app        TEXT    NOT NULL,
  account_id TEXT    NOT NULL,
  id         TEXT    NOT NULL,
  size       INTEGER NOT NULL,
  sha256     TEXT,
  state      INTEGER NOT NULL,             -- 0 reserved, 1 committed
  at         INTEGER NOT NULL,             -- unix ms: reserved, then uploaded
  expires_at INTEGER,
  PRIMARY KEY (app, account_id, id)
);
CREATE INDEX IF NOT EXISTS v2_files_reserved ON v2_files (at) WHERE state = 0;
CREATE INDEX IF NOT EXISTS v2_files_expiring ON v2_files (expires_at) WHERE expires_at IS NOT NULL;

CREATE TABLE IF NOT EXISTS v2_file_usage (
  app        TEXT    NOT NULL,
  account_id TEXT    NOT NULL,
  files      INTEGER NOT NULL,
  bytes      INTEGER NOT NULL,
  backfilled INTEGER NOT NULL,
  PRIMARY KEY (app, account_id)
);

CREATE TRIGGER IF NOT EXISTS v2_files_added AFTER INSERT ON v2_files
BEGIN
  INSERT OR IGNORE INTO v2_file_usage (app, account_id, files, bytes, backfilled)
  VALUES (NEW.app, NEW.account_id, 0, 0, 0);
  UPDATE v2_file_usage SET files = files + 1, bytes = bytes + NEW.size
  WHERE app = NEW.app AND account_id = NEW.account_id;
END;

CREATE TRIGGER IF NOT EXISTS v2_files_resized AFTER UPDATE OF size ON v2_files
BEGIN
  UPDATE v2_file_usage SET bytes = bytes + NEW.size - OLD.size
  WHERE app = NEW.app AND account_id = NEW.account_id;
END;

CREATE TRIGGER IF NOT EXISTS v2_files_removed AFTER DELETE ON v2_files
BEGIN
  UPDATE v2_file_usage SET files = files - 1, bytes = bytes - OLD.size
  WHERE app = OLD.app AND account_id = OLD.account_id;
END;
