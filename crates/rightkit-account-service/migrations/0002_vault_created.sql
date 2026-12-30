-- When a vault was first recorded, in unix seconds. Vaults from before this table have no row.
CREATE TABLE IF NOT EXISTS vault_created (
  account_id TEXT    NOT NULL PRIMARY KEY,
  created_at INTEGER NOT NULL
);
