# Changelog

## 0.2.1

- Follows the merge of `rightkit-agent-server-live` and `rightkit-agent-server-launch` into `rightkit-agent-server-session` 0.2.0.
- Follows the merge of `rightkit-agent-server-stores` into `rightkit-agent-server-contract` 0.1.4.
- `rightkit-agent-server-services` is dissolved: its modules now come from `session`, `contract`, `workspace` and `log`.

## 0.2.0

- `idle_eviction::admit_mutation` is a router layer that counts every mutating request in the idle-eviction fence; a sweep with nothing to evict no longer closes the fence, and the daemon sweep no longer waits with it closed: it skips a round when a request is in flight.
- Breaking: the access routes and the client supervisor hold `ctx::AccessCtx` in place of the whole daemon state; `put_to_sleep` takes the daemon state or a `SessionControl`.

## 0.1.5

- Adding a stored permission rule moved to `rightkit-agent-server-services::permission_rules`; `AddPersistentPermissionRule` and `add_persistent_permission_rule` are re-exported from `api_permissions`.

## 0.1.4

- The guest-link store and the strict owner-auth switch moved to `rightkit-agent-server-host`; both are re-exported at their old paths.

## 0.1.3

- Guest links end when their session is deleted, and when its id is given to a new or imported session.

## 0.1.2

- `workspace_trust_for` moved to the stores crate and the idle mutation fence and `idle_resource_metrics` to the supervision crate; all are re-exported here. The benchmark session teardown moved to `rightkit-agent-server-runtime` and is no longer exported here.

## 0.1.1

- `WorkspaceQuery` and `require_license_feature` moved to the contract and state crates; both are re-exported here.

## 0.1.0

- Extracted from `rightkit-agent-server`. Agent server authentication, permission checks and client leases.
