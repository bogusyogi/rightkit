# Changelog

## 0.3.1

- Follows the merge of `rightkit-agent-server-live` and `rightkit-agent-server-launch` into `rightkit-agent-server-session` 0.2.0.
- Follows the merge of `rightkit-agent-server-provider` into `rightkit-agent-server-config` 0.2.0.
- Follows the merge of `rightkit-agent-server-stores` into `rightkit-agent-server-contract` 0.1.4.
- `ctx::SkillOptCtx` moves here from `rightkit-agent-server-stores`.
- `rightkit-agent-server-services` is dissolved: its modules now come from `session`, `contract`, `workspace` and `log`.

## 0.3.0

- Breaking: routes take `ctx::HealthCtx`, `ctx::RuntimeCtx` or `ctx::BenchmarksCtx` in place of the daemon state; `spawn_resource_sampler` takes a `RuntimeCtx`.

## 0.2.0

- `skills_routes` holds a `SkillsCtx`; the benchmark run route is its own router, `skill_benchmark_routes`.
- The SkillOpt routes are their own router, `skillopt_routes`, over `SkillOptCtx`.
- Breaking: the skills and SkillOpt routes changed router state and type.

## 0.1.1

- No longer depends on `rightkit-agent-server-extensions`, `-automation`, `-projects` or `-access`.

## 0.1.0

- Extracted from `rightkit-agent-server`. Daemon health, diagnostics, skills and optional evaluation routes.
