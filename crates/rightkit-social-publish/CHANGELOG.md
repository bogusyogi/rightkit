# Changelog

## 0.3.0 (unpublished)
- Fixed: the `Debug` output of `PublishDriveInput` prints its bearer token as `<redacted>`. Not compiled.
- Fixed: an account id of `.` or `..` is refused, so it is never stored as a pacing key or used as a URL path segment. Not compiled.
- Civil time zones come from `rightkit_time::zones`; `rightkit-time` 0.1.6 or newer. Not compiled. (RightKit audit F)
- Security (not compiled): base URLs, media URLs and the LinkedIn upload-token rule read hosts with `rightkit_http::parse_url_target` (requires `rightkit-http` 0.4.4); Instagram's host check no longer passes `localhost.`.

- Security: `platforms::linkedin::upload_token_policy` refuses a URL with a user name, password or backslash. It could answer that the token may go to a URL whose real host is not LinkedIn's. Not compiled.
- Security: a write whose token was refused is sent again after a refresh only if the role, the approval, the account pause, the text gate and the claim check still allow it (Bluesky included); `lookup::lookup_unknown` calls `require_role` before it can refresh; the Mastodon first-comment repeat honours the account pause. Not compiled.
- Breaking: `refresh::refresh` is crate-private.
- Added: `queue` (`publish.enqueue`, `publish.get`, `publish.list`, `publish.cancel` over the host ports `PublishQueueStore`, `CalendarReader` and `PublishGate`), `drive` (`prepare_drive`, `publish.run`) and `check::check_post`, moved from PostRight. Changed from the PostRight code: `enqueue` runs the host's text gate and claim check and writes nothing without a pass from both; a non-blank `first_comment` on the calendar entry refuses the enqueue (`comment_unsupported`) on every platform (PostRight dropped it silently), because a lost comment answer would leave a `published` job `outcome_unknown`. Not compiled.
- Breaking: `machine::step_once`, `machine::reconcile_once` and `drive::run` take `&dyn PublishGate` and ask the text gate and the claim check again immediately before every write; `step_once` and `reconcile_once` now call `require_role` first; `platforms::youtube::send` and `platforms::tiktok::send`, which wrote with neither, are crate-private. Not compiled.
- Security: error text goes through `rightkit_logs::redact_json_pairs_with_marker` instead of an own copy, which missed a token after a quote that opened nothing. Not compiled.
- Added (#1497): `lookup::lookup_unknown` (`publish.lookup_unknown`) reads the recent posts of an `outcome_unknown` X, Mastodon, Threads, Facebook or LinkedIn job and answers `found`, `not_found`, `ambiguous` or `lookup_failed`. It never creates and never changes the job; `publish.resolve_unknown` records the outcome. Listing endpoints are the documented ones, unverified against live accounts.
- TikTok video URLs must be https with a public host; plain http is accepted only for a loopback dev endpoint. Not compiled.

## 0.2.1

- Publish the dependency requirements main already declares: `rightkit-fs` 0.5.0, where the published 0.2.0 requires 0.4.8. The 0.2.0 manifest on crates.io stays as published; this version carries the new requirements.

## 0.2.0

- Breaking for dependents: dependency requirements `rightkit-logs` 0.3 -> 0.4. 0.1.3 was published before these requirements were raised; a semver-breaking dependency is a breaking change, so they ship as 0.2.0 instead of changing 0.1.3 in place (#1572). No source change in this crate since 0.1.3.

## 0.1.3 (unpublished)

- Fixed (#1496, part): `readiness_of` reads `token_expires_at`. A token at or past its expiry blocks readiness with the existing `reauth_required` code (the blocker vocabulary is unchanged). An account already `reauth_required` reports it once.
- Fixed (#1496): a step that ends `token_expired` (a 401 no refresh could repair) now calls the new `MachineStore::set_reauth_required(scope, platform)` in the transaction that stores the job outcome; reconcile reads that meet a 401 call it too. Decision: a DEFAULT no-op method, not a required one, so existing implementers still compile (no downstream implementer of `MachineStore` was found in postright or mailright); a host with an account table overrides it.
- Added (#1496): OAuth refresh in `refresh` for X (`/2/oauth2/token`), TikTok (`/v2/oauth/token/`), Pinterest (`/v5/oauth/token`, Basic client auth) and YouTube (token host from the `youtube_token` endpoint), driven by the new `Drive::oauth` (`OAuthRefresh`); the step is repeated once after a successful refresh (a 401 means nothing was applied); a rotated refresh token is returned by `Drive::take_rotated_refresh`. `Drive` gained the public fields `oauth` and `rotated_refresh` (hosts that build `Drive` literally add `oauth: None, rotated_refresh: Default::default()`). Not refreshed, with the reason recorded in `refresh.rs`: Threads and Instagram (refresh needs an unexpired token), Facebook (Page tokens do not expire), Mastodon (no refresh token), LinkedIn (programmatic refresh is for approved partners only). The mock-platform failure scenarios named in the issue are not added: no mocks, end-to-end coverage only.
- Added (#1497): the delayed `comment` phase. `PublishPayload::first_comment` (optional) and `PublishRemote::comment_id`; after `done` the job moves to phase `comment` (state stays `published`, delay `settings.first_comment_delay_secs`, default 60 s) and a step sends the follow-up: X (`reply.in_reply_to_tweet_id`), Facebook and Instagram (`POST /<id>/comments`), Mastodon (`in_reply_to_id` with `Idempotency-Key <job key>:comment`), LinkedIn (`/rest/socialActions/<urn>/comments`). A lost answer is `outcome_unknown` at the phase; `publish.reconcile` repeats Mastodon's idempotent request, reads the comments on Facebook, Instagram and LinkedIn and adopts the one match, and leaves X for `publish.resolve_unknown`, which now also closes a comment-phase job (`posted` with the comment id, or `not_posted`). `comment::check` validates a payload at enqueue. A comment that cannot be posted ends the phase with outcome `comment_failed` and never changes the published post. Unsupported (refused, recorded in `comment.rs`): Pinterest, TikTok, YouTube, Threads, Bluesky. Endpoints are the documented ones (fetched 2026-11-03), unverified against live accounts.

## 0.1.2 (unpublished)

- Unit tests and debug-assertion switches removed (Adrian, 2026-11-03: end-to-end tests only; no debug assertions). Release behaviour unchanged.

## 0.1.1 (unreleased)

- Added `protocol` (channel `Scope` and the publish job and command payloads), `calendar_time`, `util` and `quota`: per-account pacing and the `next` selector over a host-implemented `PublishQuotaStore`. Additive.
- Added `machine` (`MachineStore`: the phase machine, `step_once` and `reconcile_once`), `deletion` (`DeletionStore`; media removal via rightkit-fs), `accounts` (`AccountStore`), `util::WriteTxn`, `jobs::PublishJobStore` (the host's job table: load, save, transaction, role gate) and `resolve` (`publish.resolve_unknown`).

## 0.1.0 (unreleased)

- First RightKit release, moved from PostRight (postright-engine publish adapters, http, media, platform, api_versions; postright-protocol publish payload).
