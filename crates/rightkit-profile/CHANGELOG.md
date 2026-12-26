# Changelog

## 0.1.4

- The number before this one is on crates.io with other code: everything since that publication is in this version.
- A synced profile row that the profile file would refuse is no longer accepted, so it cannot make the profile unreadable. Not compiled.
- Status and card calls no longer race an owner's answer when they save stale marks. Not compiled.
- A profile confirmation that the profile refuses no longer uses up the owner's approval. Not compiled.

## 0.1.3

- Changed before publication, so not breaking against 0.1.2: `ServiceConfig` takes `owner: OwnerSurfaces` (hub, notch and phone labels) in place of `answer_labels` and `reject_labels`, and decides who may answer and who may reject.
- Additive, from a host: `synced`. Written, not compiled.
- Data loss fixed: `Service::sync_rows` is refused while the profile may not be used. It answered an empty list, which sync took for the deletion of every entry on every computer.
- `cli`: the `profile card` and `profile propose` options as request params, from the app; written, not compiled.
- Additive, from Prana. The `service` module: the `profile.*` methods, sync rows and card text over an app's profile folder. The app implements `Host` (folder, switches, owner approval, specialist grants) and passes its wording, client labels and interview questions (`ServiceConfig`).

## 0.1.2

- Prana (bogusyogi/rightkit#2055): `Profile::card_for_grant(granted_areas, switches)` builds the card from the default card areas plus the areas a grant names. `interview` gains the typed and voice interview filing (`AskedQuestion`, `Channel`, `Filed`, `VOICE_SOURCE_REF`): a typed answer is set by the owner, a voice answer is proposed for confirmation. `sync_row` carries the new rows.

## 0.1.1

- A rejected proposal is remembered (Pulse issue #658). `ProfileState` gains `rejected: BTreeMap<String, Rejected>` (`#[serde(default)]`, keyed by proposal id), and `Rejected { id, area, key, value, rejected_at, confirmation }` records what the owner turned down and when (the owner's confirmation time, Unix milliseconds). `ProfileState::reject` now moves the proposal there instead of dropping it, and `propose` answers `ProposeOutcome::Duplicate` for a suggestion that matches a rejected one, storing nothing and turning no entry stale; the new `ProfileState::is_rejected(area, key, value)` tells a rejected suggestion from a waiting one. `set_by_owner` or `confirm` of that value lifts the memory. At most `MAX_REJECTED` (1000) are kept, the oldest dropped first. `ProposeOutcome` gains no variant, so existing matches compile.
- The memory travels. `neutral::export` writes one `rejection` line per rejected proposal after the proposals, and `import` reads it back (the record must carry the owner's confirmation). `sync_row::rows` adds rows of kind `rejection` (key: the proposal id; body `{"kind", "key", "rejection"}`, built by `sync_row::rejection_body`); `flow::apply_remote` lands one and drops the proposal waiting for the same value; `flow::remove_by_target` also removes rejection rows; new `flow::rejected_json`. A host on 0.1.0 skips a `rejection` sync row, and its `store::load` refuses a `profile.jsonl` that holds a `rejection` line, so every computer sharing a profile file or sync needs this version.
- Written, not compiled.

## 0.1.0 (unreleased)

- Dependency `rightkit-fs` now enables `fs` as well as `digest` (the `store` module writes private files). `publish = false` removed. Not compiled.
- First version (RK-8, the profile; blueprint 2026-11-24). Pure logic and plain values: no network, no model calls, no clock reads, no files.
  - `area`: ten areas with stable slugs; health and money carry a sensitivity floor; `Area::CARD` names the identity card's areas.
  - `entry`: `Entry` with value, source (owner, repository, mail or memory), `true_from`, state (confirmed, proposed, stale), sensitivity, optional `review_by`, history of replaced values and the owner's confirmation record; checks for keys, values, references and `YYYY-MM-DD` dates.
  - `profile`: `ProfileState` with entries and proposals. `propose` stores a suggestion and never changes a value (a disagreeing suggestion turns a confirmed entry stale); `set_by_owner`, `confirm` and `reject` take an `OwnerConfirmation`; `mark_stale` turns entries past their review date stale; a changed value keeps the old one as history.
  - `interview`: `questions` returns stale entries first, then unanswered template questions, at most a limit.
  - `card`: confirmed entries of the chosen areas that the health and money `Switches` allow, with the area's floor applied.
  - `neutral`: `export` and `import`, one JSON line per entry or proposal (`rightkit.profile.neutral.v1`); import is additive, idempotent, cannot confirm and never overwrites.
- Depends on `rightkit-fs` (`digest` feature), `rightkit-time`, `serde`, `serde_json`. No new external dependency.
- Left open, because the Nucleus contract leaves them open: the on-disk file form, a retired state, the sensitivity scale beyond health and money, the task kind to area table and the sync backend. See the README.
- Written, not compiled. No unit tests, per the 2026-11-03 rule.
