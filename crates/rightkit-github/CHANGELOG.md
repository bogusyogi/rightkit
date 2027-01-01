# Changelog

## 0.4.2

- The `observer` feature is gone, with `delivery_observer` and `engineering`. They read CodeRight's orchestration types and belong to CodeRight; the source is at RightKit commit `320c20fe78`. No known consumer turned the feature on, and Cargo keeps one that does on 0.4.1. Everything else is unchanged, and `rightkit-agent-orchestration` and `rightkit-review` are no longer dependencies.

## 0.4.1

- Needs `rightkit-agent-orchestration` 0.4.

## 0.4.0

- Breaking for dependents: needs `rightkit-agent-orchestration` 0.3, and types of that crate are in the public API.

## 0.3.0
- Fix: the check-runs request asked for GitHub's default page of 30, so a failing check after the 30th was not counted. It asks for 100. Not compiled.

- Requires `rightkit-agent-orchestration` 0.2.0.

## 0.2.1

- Publish the dependency requirements main already declares: `rightkit-fs` 0.5.0, where the published 0.2.0 requires 0.4.9. The 0.2.0 manifest on crates.io stays as published; this version carries the new requirements.

## 0.2.0

- Breaking for dependents: dependency requirements `rightkit-review` 0.4 -> 0.5. 0.1.1 was published before these requirements were raised; a semver-breaking dependency is a breaking change, so they ship as 0.2.0 instead of changing 0.1.1 in place (#1572). No source change in this crate since 0.1.1.

## Unreleased

- Unit tests and debug-assertion switches removed (Adrian, 2026-11-03: end-to-end tests only; no debug assertions). Release behaviour unchanged.

## 0.1.1 (unreleased)

- Added the `observer` feature: `delivery_observer` (one bounded read-only GitHub pull-request observation normalised into a delivery assessment) and `engineering` (bounded imported-evidence reads, work-plan, review-loop and delivery assessments, diagnostic exit codes), moved from Legion's `commands/github_observer.rs` and `commands/engineering.rs`. Additive; off by default.

## 0.1.0 (unreleased)

- First RightKit release, moved from the CodeRight daemon (`github_app`, `github_signin`).
