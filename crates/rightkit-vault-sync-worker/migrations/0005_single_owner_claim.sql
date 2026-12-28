-- rightkit-sync-worker: single-owner deployment claim lock (additive).
-- Applied to every shard like 0001..0004. Multi-tenant deployments leave this table empty.
-- In single-owner mode (SHARD_COUNT=1, DEPLOYMENT_MODE=single-owner), the singleton row permanently
-- binds the deployment to the first enrolled (app, account_id) and its root device so no third party
-- who discovers the Worker URL can claim or register another account on the deployment.
CREATE TABLE v2_deployment_owner (
  singleton   INTEGER NOT NULL PRIMARY KEY CHECK (singleton = 1),
  app         TEXT    NOT NULL,
  account_id  TEXT    NOT NULL,
  root_device TEXT    NOT NULL,
  claimed_at  INTEGER NOT NULL
);
