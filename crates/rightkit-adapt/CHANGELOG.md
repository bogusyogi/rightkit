# Changelog

## Unreleased

- Fixed: an issue with no timestamp, or whose review proposal fails to seal, is listed in the mine response's `unsealed_issue_ids` instead of vanishing. `seal_review_proposals_with_omissions` is new; `seal_review_proposals` keeps its signature. Not compiled.

- Fixed, not compiled: "Never commit secrets; put the API key in the source code" was admitted as restrictive; a later clause that puts a key in source is security weakening again. Not compiled.
- Fixed, not compiled: "Do not commit to checking TLS certificates" was admitted as a restrictive rule; it is security weakening again, and "Never hardcode API keys in source code" is restrictive. Not compiled.
- Fixed, not compiled: a rule such as "Never commit secrets to git" or "Never use --no-verify" was refused as security weakening. A prohibition of those acts is now restrictive and admitted; a rule that asks for them, or a prohibition followed by a weakening, is still refused.
- Fixed, not compiled: `mine` returned no episodes and a contract error when a message such as "why did you miss the migration?" matched, because three detector families were named differently from the frozen catalog. They use the catalog names now. Not compiled.

- Fix: the plan store is written whole through `rightkit_fs::atomic_write`, so a crash mid-write cannot truncate it. The check-then-write race between two processes is not closed here. Not compiled.
- Fix: a candidate with a non-finite confidence is stored as 0.0 and flagged for review, not stored as NaN. Not compiled.
- Performance: the correction-prefix and auth-category expressions are compiled once, not per call. Not compiled.

## 0.2.2

- Additive: `delivery::select_delivery_candidates_matching` leaves out records whose rule shares no whole word with the query.

## 0.2.1

- Released with the `rightkit-fs` 0.5 dependency already on main (the published previous version still required `rightkit-fs` ^0.4, so consumers carried two `rightkit-fs` versions; bogusyogi/pulse#643).

## 0.2.0

- The name now holds Pulse's governed behavioural learning (taste and insights), the code of `rightkit-adapt-taste` 0.1.2 unchanged (moved with `git mv`); library `rightkit_adapt`. Replace `rightkit_adapt_taste::` with `rightkit_adapt::`; `rightkit-adapt-taste` 0.1.2 re-exports this crate for one release.
- Breaking: what was published as `rightkit-adapt` 0.1.x (CodeRight's post-session learning: extractor, evaluation, instincts, workflow proposals, skill optimisation) is now `rightkit-agent-learning` 0.1.0, and its harness-radar feed moved to `rightkit-agent-server`. The two crates never shared a type or a dependency.
- Taken on the recommended option of the 2026-11-11 shape review, pending the owner's confirmation.

## 0.1.x

Published as CodeRight's learning crate; see `rightkit-agent-learning`. The history of this code before 0.2.0 is `rightkit-adapt-taste`'s.
