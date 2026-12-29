# Changelog

## 0.3.1

- Fixed `calendar::calendar_list` to load spacing candidates in one extended-window query and compute nearest distinct unfinished neighbors per `(account, platform)` in O(N log N) instead of querying `spacing_candidates` per entry.
- Fixed `calendar::with_effective` to evaluate preparation deadlines in `i128` so large `prep_minutes` values cannot overflow or wrap.

## 0.3.0
- Security (not compiled): a posted link's host comes from `rightkit_http::parse_url_target` (new `rightkit-http` 0.4.4 dependency), not a text split.
- Breaking for dependents: requires `rightkit-platform-rules` 0.2.0, whose `Catalog` is in `variants::VariantStore` and other public signatures.

- Caption-rule check (`caption::check_caption`): one finished caption against the sourced catalog, caption length and hashtag maximum, `rule_missing` for a platform with no record. Built on `variants::check_catalog`, now public, with `variants::slug` and `variants::platform_ok` public.
- Caption signatures and account sets (`signatures`, payloads in `protocol::signatures`): `signature.put|get|list|delete|apply` and `account_set.put|get|list|delete|targets` over a host-implemented `SignatureStore` (its catalog, compare-and-swap writes and the scope's channel check), `TextGate` for the scope's `gate.check`, and `AccountStore` for the set targets.
- Fixed: `signature.apply` treats a caption as already signed only when the signature is its whole ending, set off by whitespace (or the caption is the signature). A caption ending in "OpenAI" with signature "AI" now gets the signature appended.
- Not changed (reported): hashtags are counted as caption words that start with `#`; a caption below its minimum reports `duration_too_short`; the length check is skipped for a rule whose unit is not characters.

## 0.2.2

- Publish the dependency requirements main already declares: `rightkit-fs` 0.5.0, where the published 0.2.1 requires 0.4.8. The 0.2.1 manifest on crates.io stays as published; this version carries the new requirements.

## 0.2.1

- Fixed: the draft store's not-found message reads "no manual draft {id} for this scope" again (PostRight's shipped wording; the lift had shortened it).

## 0.2.0

- Breaking for dependents: dependency requirements `rightkit-social-analytics` 0.2 -> 0.3, `rightkit-social-publish` 0.1 -> 0.2. 0.1.3 was published before these requirements were raised; a semver-breaking dependency is a breaking change, so they ship as 0.2.0 instead of changing 0.1.3 in place (#1572). No source change in this crate since 0.1.3.

## 0.1.3 (unpublished)

Taken on the recommended option of the shape review (`docs/audits/2026-11-11-shape-matrix/reports/cut-post-redraw.md`), pending the owner's confirmation.

- Requires `rightkit-social-analytics` 0.2.0 (its video-editing retention commands moved to `rightkit-autoedit`); only `links::public_https` is used, and no type of it is in this crate's API. No behaviour change.

## 0.1.2 (unpublished)

- Unit tests and debug-assertion switches removed (Adrian, 2026-11-03: end-to-end tests only; no debug assertions). Release behaviour unchanged.

## 0.1.1 (unreleased)

- Added `hook_test`: `hook_test.create`, `bind`, `read`, `get`, `list` over a host-implemented `HookTestStore`. Additive.
- Added `variants`: the typed-brief and variant commands over a host-implemented `VariantStore` (the platform-rule catalog is a host parameter); variant and hook-test payload shapes in `protocol`. New dependencies `rightkit-platform-rules`, `rightkit-fs`.
- Added `calendar`: the brief and calendar commands over a host-implemented `CalendarStore`; calendar payload shapes in `protocol`. Additive.
- Added `protocol` (draft payload shapes) and `draft_store`: the manual draft commands over a host-implemented `DraftStore`. Additive. New dependencies: `rightkit-social-publish` (channel `Scope`, instants, shared checks), serde, serde_json.

## 0.1.0 (unreleased)

- First RightKit release, moved from PostRight (postright-engine drafts.rs approval and link-host rules).
