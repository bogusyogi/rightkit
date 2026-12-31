# Changelog

## 0.2.1

- Follows the merge of `rightkit-agent-server-live` and `rightkit-agent-server-launch` into `rightkit-agent-server-session` 0.2.0.
- Follows the merge of `rightkit-agent-server-provider` into `rightkit-agent-server-config` 0.2.0.
- Follows the merge of `rightkit-agent-server-stores` into `rightkit-agent-server-contract` 0.1.4.
- `rightkit-agent-server-services` is dissolved: its modules now come from `session`, `contract`, `workspace` and `log`.

## 0.2.0

- Breaking: session, driver and cloud-workspace routes take `ctx::SessionRoutesCtx` in place of the daemon state.

## 0.1.3

- No longer depends on `rightkit-agent-server-access`, `-extensions` or `-collaboration`: stored rules come from `-services`, accounts from `-launch`, handoff recovery and deleted-session clean-up from `-live`.

## 0.1.2

- No longer depends on `rightkit-agent-server-automation` or `-projects`; items it took through them, and through `-access`, come from the crates that own them.
- Requires `rightkit-agent-server-extensions` 0.2.0.

## 0.1.1

- Deleting a session ends its guest links.

## 0.1.0

- Extracted from `rightkit-agent-server`. Session lifecycle, messages, approvals and driver routes.
- Rewind, redo and the rewind points take a `SessionControl` in place of the whole daemon state; their routes are `api_sessions::rewind_routes`.
