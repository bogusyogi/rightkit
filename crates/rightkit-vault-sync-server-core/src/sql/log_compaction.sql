-- Log compaction (S12). A compacted row keeps its signed metadata and chain link and loses only its
-- ciphertext; the storage cap counts what is left.
-- Devices whose client has said it accepts a compacted row.
CREATE TABLE IF NOT EXISTS v2_log_readers (
  app        TEXT NOT NULL,
  account_id TEXT NOT NULL,
  device     TEXT NOT NULL,
  PRIMARY KEY (app, account_id, device)
);
CREATE INDEX IF NOT EXISTS v2_log_compacted ON v2_log (app, account_id, size_bytes)
  WHERE ciphertext IS NULL AND size_bytes > 0;
