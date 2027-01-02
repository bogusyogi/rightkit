# Changelog

## 0.2.2

- Requires the task journal and attention releases that no longer link a product's device link (`rightkit-agent-task-journal` 0.3.0, `rightkit-agent-engine-attention` 0.3.0). Not compiled.

## 0.2.1

- Follows the merge of `rightkit-agent-server-live` and `rightkit-agent-server-launch` into `rightkit-agent-server-session` 0.2.0.
- Follows the merge of `rightkit-agent-server-stores` into `rightkit-agent-server-contract` 0.1.4.
- `rightkit-agent-server-services` is dissolved: its modules now come from `session`, `contract`, `workspace` and `log`.

## 0.2.0

- Breaking: routes, the scheduler and the workflow dispatcher take `ctx::AutomationCtx` in place of the daemon state.

## 0.1.3

- Webhooks: a body that was accepted once is not accepted again under another delivery id. A generic sender that repeats a body signs the whole delivery with the `signature-v2` and `timestamp` headers. The replay window is counted per trigger, so one sender cannot fill it for all.
- A recipe runs and is scheduled only when it is trusted and its last validation did not block it, and that is asked again each time a schedule fires.

## 0.1.2

- `schedules_store_path` and `schedule_store` moved to the stores crate and are re-exported here.

## 0.1.1

- No longer depends on `rightkit-agent-server-access`.

## 0.1.0

- Extracted from `rightkit-agent-server`. Workflow scheduling, triggers, recipes, toolsets and notifications.
