# Changelog

## 0.3.1

- The doctor report warns, rather than blocks, when another configured route works. `ProviderReadiness` gains `OtherRoute`.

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
