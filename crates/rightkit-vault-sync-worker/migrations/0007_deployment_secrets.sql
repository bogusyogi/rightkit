-- rightkit-sync-worker: self-generated single-owner signing secret (additive).
-- Applied automatically on first start alongside 0001..0006.
-- In single-owner zero-secret deployments where SYNC_JWT_SECRET is not provided as an env secret,
-- the worker generates a 256-bit random signing secret on first start and persists it once here.
-- Primary key singleton = 1 with ON CONFLICT (singleton) DO NOTHING ensures simultaneous first
-- requests converge on a single secret.
CREATE TABLE IF NOT EXISTS v2_deployment_secrets (
  singleton  INTEGER NOT NULL PRIMARY KEY CHECK (singleton = 1),
  jwt_secret TEXT    NOT NULL,
  created_at INTEGER NOT NULL
);
