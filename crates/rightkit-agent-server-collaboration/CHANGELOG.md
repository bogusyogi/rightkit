# Changelog

## 0.2.1

- Follows the merge of `rightkit-agent-server-live` and `rightkit-agent-server-launch` into `rightkit-agent-server-session` 0.2.0.
- Follows the merge of `rightkit-agent-server-provider` into `rightkit-agent-server-config` 0.2.0.
- Follows the merge of `rightkit-agent-server-stores` into `rightkit-agent-server-contract` 0.1.4.
- `rightkit-agent-server-services` is dissolved: its modules now come from `session`, `contract`, `workspace` and `log`.

## 0.2.0

- Breaking: the collaboration routes, the slash-command renderers and the daily analyzer hold `ctx::CollaborationCtx` in place of the whole daemon state; `daemon_browser_workspace_routes` returns a router for any state.

## 0.1.2

- Handoff recovery and its callbacks moved to `rightkit-agent-server-live::handoff`; `recover_orphaned_handoff` stays here as a call into it.
- The browser workspace registers its own clean-up for deleted sessions.

## 0.1.1

- The context fold routes take a `SessionReader` in place of the whole daemon state.
- No longer depends on `rightkit-agent-server-access`.
- The side question route takes a `SessionReader`, and `api_side_question::answer` takes it too.

## 0.1.0

- Extracted from `rightkit-agent-server`. Session handoff, teams, peer coordination and workspace collaboration routes.
