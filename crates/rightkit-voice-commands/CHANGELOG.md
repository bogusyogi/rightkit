# Changelog

## 0.1.4

- The number before this one is on crates.io with other code: everything since that publication is in this version.

- New `destinations` module (L-01, V-03; additive, so a patch in 0.x: its dependents pin `0.1`): `DestinationRegistry` maps a spoken name to a URL, app or path with exact, alias and fuzzy match and a recognition vocabulary; `plan_chain` and `run_chain` run up to four steps chained with and/then, adding "play X", "open X in Y" and "go to X" to the compound grammar, and a name nothing matches is asked for once through `DestinationHost::ask` and saved. URLs are http/https only; no shell strings. Additive: `compound` is unchanged.

## 0.1.2

- New `compound` module (VO-2, `docs/contracts/voice.md` in the Pulse repository): `plan_compound` turns "open Claude and go to the first chat" into steps (a recognised command, an app launch, or an ordinal target from `parse_target`), only when every part is understood and the whole is not one catalog command; `run_plan` runs them against a `CompoundHost`. Ordinal targets are resolved by a host-supplied `TargetResolver`, read back, and only then selected; a target that is not found, ambiguous or unverified stops the plan at that step. No UI knowledge in the crate. Additive.

## 0.1.1 (unpublished)

- Unit tests and debug-assertion switches removed (Adrian, 2026-11-03: end-to-end tests only; no debug assertions). Release behaviour unchanged.

## 0.1.0 (unreleased)

- First RightKit release, moved from HeardRight.
