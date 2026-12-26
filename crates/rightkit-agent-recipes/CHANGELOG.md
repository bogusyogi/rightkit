# Changelog

## 0.1.5

- `rightkit-fs` with the tree's one feature list (`fs`, `lock`, `json`, `digest`, `transaction`, `app-dirs`). Not compiled.

## 0.1.4

- Additive, Breaking: none.
- Added: `HandoffEnvelope`, the handoff a delegation carries (goal, the delegate's exact tool list, context record ids, the result fields it may return, a step and time budget), with `validate`, `narrowed_to` (the delegate never has a tool its delegator lacks) and `scope_result`, which returns a `ScopedResult` holding only the named fields, size capped, with the rest counted as withheld and a late result marked `Expired`.
- Written, not compiled.

## 0.1.3

- `resolve_run_plan` refuses a plan with more than `MAX_RUN_PLAN_STEPS` (64) steps, with the error "recipe run plan exceeds 64 steps". Sub-recipe depth was already capped but breadth was not, so a catalog of repeated sub-recipe references could expand without bound. Plans of 64 steps or fewer resolve as before.

## 0.1.2

- Host naming option, default unchanged: `set_deeplink_scheme` / `deeplink_scheme()` (default `rightkit-agent`, `DEFAULT_DEEPLINK_SCHEME`); the deeplink builder writes it and the parser requires it.

## 0.1.1 (unpublished)

- Unit tests and debug-assertion switches removed (Adrian, 2026-11-03: end-to-end tests only; no debug assertions). Release behaviour unchanged.

## 0.1.0 (unreleased)

- First RightKit release, moved from `coderight-recipes` (CodeRight).
