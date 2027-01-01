# Changelog

## 0.6.3

- `render-qa` no longer depends on `rightkit-video-project`: it starts ffmpeg and ffprobe through `rightkit-ffmpeg` itself, with the same approved-build check.
- Changed: `package_render` no longer opens the project file. A render with a render record beside it packages as before. One without is held to the timeline given to the new `package_render_with_timeline`; `package_render` refuses it.
- The `engine-commands` feature is gone, with `render_qa::cmd`, `clip_gate` and `batch`. They serve CutRight's engine and project file and belong to CutRight; the source is at RightKit commit `320c20fe78`. Cargo keeps a consumer that asks for the feature on 0.6.2.
- Additive: `render_qa::link_leading_out`, the check those commands made before reading a captions file, is public for the host that now owns them.

## 0.6.2 (unreleased)

- Additive: `ladder::Ladder` serializes (with the schema tag, checked on the way back) and gains `set_level` and `set_policy`. Not compiled. (RightKit audit, autonomy ladder)
- Fix (feature `render-qa`): `qa.list` no longer counts any `not_applicable` check as an issue, so a render without captions is not held short of passed. Not compiled.
- Additive (feature `engine-commands`): `render_qa::clip_gate::gate_clip`, the quality gate of `clip.export` over a `QaHost`, moved from CutRight. Not compiled.
- Additive (feature `engine-commands`): `render_qa::batch` (`batch_qa`, `cached_batch_qa`, `gate_timeline`), the QA evidence of a `rightkit_video_project::batch` output, moved from CutRight. Requires `rightkit-video-project` 0.1.6. Not compiled.
- Additive (feature `engine-commands`, new dependency `rightkit-transcribe`): `render_qa::cmd::ServiceRetranscriber`, the speech-service `Retranscriber` and the engine evidence it records, moved from CutRight; the application passes its run settings and words. Not compiled.
- Fix (feature `render-qa`): receipt verification refuses a passing report that lacks any check the gate always runs, so a hand-written pass with few or no checks no longer packages. Receipts stay unkeyed: a complete forged report still verifies. Not compiled.
- Security (feature `render-qa`): `package_render` measures the render again and refuses a failure or a report that does not match it, so a complete forged report no longer packages. Packaging now decodes the whole render and judges it without the allowed windows a `qa_gate` caller passed; a render record that describes other bytes is refused. What is not re-checked is listed under "Known limits" in the README. Not compiled.
- Security (feature `render-qa`): `package_render` holds a render with no `<render>.render.json` to the project's main timeline length, so a truncated render no longer packages once its record is removed. A project that cannot be read, or has an empty timeline, refuses such a render. Not compiled.
- Security (feature `render-qa`): every report names `speech.retranscription` (not applicable unless requested) and receipt verification refuses a pass without it. `CHECK_VERSION` is 5, so earlier QA results must be run again. `qa.run`'s `retranscription` result and `qa.list`'s `issues` count are unchanged for runs that did not ask for it. Not compiled.
- Additive (feature `render-qa`): `render_qa::critic::run_stdio(program)`, the critic as a process, so a host can ship it in its own binary. `rightkit-render-critic` calls it. Not compiled.
- Additive (feature `engine-commands`): `render_qa::cmd`, the engine methods `qa.run`, `qa.list` and `package.build`, moved from CutRight; the application passes `QaHost` (its `QaTools`, speech engine, default preset and no-render words). `render_qa::files` (feature `render-qa`) finds the newest render and caption sidecar and lists stored reports. Not compiled.
- Security (feature `render-qa`): `package_render` refuses a symbolic link or junction anywhere between the project folder and the package folder or zip it replaces, so a linked `exports` can no longer replace and delete a folder outside the project.
- Security (feature `engine-commands`): `qa.run` and `package.build` refuse captions, sidecar or caller-named, reached through a link inside the project that leads outside it. A caller's `captions` path outside the project still reads as before.
- Extracting a thumbnail no longer calls `rightkit_fs::sweep_stale_temps` on the output folder: that call removes nothing, so behaviour is unchanged. Not compiled.


## 0.6.1

- Publish the dependency requirements main already declares: `rightkit-fs` 0.5.0, where the published 0.6.0 requires 0.4.9. The 0.6.0 manifest on crates.io stays as published; this version carries the new requirements.

## 0.6.0

- New, additive (feature `render-qa`): `QaTools::with_critic_binary_name(name)` looks for the critic binary under `name` (executable suffix added) next to the current executable; `QaTools::with_critic_path(path)` uses an explicit path. Default unchanged: `rightkit-render-critic` next to the executable. The "critic not run" message names the binary that was looked for. CutRight ships `cutright-critic`: `QaTools::new(ffmpeg, ffprobe)?.with_critic_binary_name("cutright-critic")`.
- New, additive (feature `render-qa`): `Retranscriber::unavailable_reason()` supplies the words after `SKIP:` for `RetranscribeError::Unavailable`. Default method, default `speech model not installed` (unchanged). CutRight returns `HeardRight is not running`.
- New, additive (feature `render-qa`): `QaTools::with_package_staging_prefix(prefix)` sets the prefix of the hidden staging directory `package_render` builds in. Default `.rightkit-package-` (unchanged); CutRight uses `.cutright-package-`.
- `QaTools` gained private fields; build it with `QaTools::new` (a struct literal outside the crate never compiled against future fields and now does not compile), hence the minor version.

## 0.5.0

- Breaking for dependents: dependency requirement `rightkit-daemon` 0.5 -> 0.8 (feature `phone`), plus `rightkit-daemon-remote` 0.1 (new, feature `phone`). 0.4.3 was published before this change; a semver-breaking dependency is a breaking change, so it ships as 0.5.0 instead of changing 0.4.3 in place (#1572).
- `phone` builds on `rightkit-daemon-remote` 0.1.0 (feature `remote`) for the daemon host, request and response types, and on `rightkit-daemon` 0.8.0 (no features) for `FailLimiter`: rightkit-daemon 0.7.0 moved its `remote`, `link` and `relay` features to that crate (2026-11-11 shape review). Paths in this crate only; the surface is unchanged.

## 0.4.3 (unreleased)

- Removed `tests/render_qa_critic_states.rs`: it fed synthetic `CriticInput` to the critic binary and judged nothing from a real render (Adrian, 2026-11-03: "My decision was no unit tests. Only e2e."). The `rightkit-render-critic` binary is unchanged.
- rightkit#1489, new additive feature `phone` (off by default): module `phone`, the phone review and pause surface PostRight asked for, built on `rightkit-daemon`'s pattern public routes. `PhoneSurface::register` serves `GET /review/api/jobs`, `POST /review/api/jobs/{id}/approve | reject | resolve | pause` and `POST /review/api/account/pause`. `TokenRegistry` issues per-device bearer tokens bound to one account (HMAC-SHA256 stored, the secret shown once, constant-time verify, revocable, optional expiry, host-supplied persistence); a revoked, expired, unknown or malformed token is the same `401`. Approve takes `expected_revision` and `policy_revision`, reject and resolve take `expected_revision`; stale revisions, a wrong job state and an autonomous pairing answer `409` (`revision_conflict`, `policy_revision_conflict`, `state_conflict`, `autonomy_gated`); approve, reject and resolve run only at `Reviewed` or `ReviewLight`, pause at any level. Failed authentication is counted per remote address by the daemon's `FailLimiter` (`429`). The host implements `ReviewHost`; nothing is logged and no token or host text reaches a response. PostRight keeps `review.token_issue`, `review.token_revoke` and `calendar.resolve_failure`, which call `TokenRegistry::issue`, `revoke` and the host.

- Unit tests and debug-assertion switches removed (Adrian, 2026-11-03: end-to-end tests only; no debug assertions). Release behaviour unchanged.

## 0.4.2 (unreleased)

- New, additive (feature `render-qa`, off by default): the `render_qa` module and the `rightkit-render-critic` binary, moved from CutRight's `cutright-qa`. `run_qa` probes a final render with ffmpeg into a typed `QaReport` bound to the render's BLAKE3; `qa_gate` records the report and a content-addressed receipt; `package_render` builds per-platform packages (YouTube, Shorts, Reels, TikTok) and refuses a render whose QA is missing, failed or unverifiable; `CriticRunner` runs the deterministic critic out of process. The speech re-transcription check takes a host `Retranscriber` instead of a bundled speech engine. On-disk kinds (`cutright.qa.receipt`, `cutright.social-package`, `cutright.qa.geometry`) are kept so existing receipts verify. `RIGHTKIT_CRITIC_BIN` (feature `test-mode`) replaces `CUTRIGHT_CRITIC_BIN`.

## 0.4.1 (unreleased)

- Add feature `code`: module `code_review` (moved from Legion's `legion-review`): candidate
  envelopes, adjudication of independent provider judgments, deterministic normalization, review
  rounds, untrusted-evidence envelopes and receipts.
- Add feature `minimize`: module `minimize` (moved from Legion's `legion-minimize`): minimal-diff
  review and decision receipts. `minimize::resolve_minimize_paths` takes the roots to search for
  the policy asset instead of locating an installed release.
- Both features enable `serde_json/preserve_order`. Default features and the existing API are
  unchanged.

## 0.4.0 (2026-10-17)

- Add `qa` product report model: Pass/Fail/NotApplicable, Error/Warning, severity-aware blocking
  & generic persisted `qa::VerdictRecord` preserving CutRight report fields. Validated JSON checks
  schema, unique ids, nonzero `check_version` & aggregate status. Missing `check_version` reads as 1.
- Add `qa::policy_hash` (SHA-256 of the canonical JSON of a consumer policy) so product QA reports
  can be bound to the policy and check version that produced them (#179). Callers reuse a stored
  report only when both match.
- Add per-check allowed windows with `qa::unexpected_intervals`: whole-span containment inside one
  window of the same check id, explicit slack, required reasons, no merging of adjacent windows &
  overflow-safe signed timestamp arithmetic (#356).
- Add `delivery` checks: full-stream decode evidence (`DecodeIntegrity`), required streams,
  inclusive two-sided duration tolerance, codec/pixel-format allowlists, frame-rate tolerance,
  stream start/duration drift and caption timing, text safe zone, reading speed & tail coverage
  (#357). `delivery::DELIVERY_CHECK_VERSION` = 1.
- Add unit boundary/error tests & `tests/product_qa.rs` for public API adoption, persisted report
  compatibility & existing review behavior.
- Additive APIs only. Existing public structs, enum variants, standard rules, rule-set versions,
  check versions, content verdict record schema & behavior stay intact. No new dependencies.
  Version bump, registry ledger & publication remain release-owned.

## 0.4.0

Version not bumped here (the lockfile is not touched); release owner: this is a breaking minor for 0.x consumers. NOT COMPILED OR RUN: CI is the compiler.

- **Verdicts bound to the policy hash and the check versions (Orthic-Labs/rightkit#179, CutRight bogusyogi/CutRight#112).** A stored pass used to be reusable whenever the preset name matched, so tightening a policy under an unchanged name reused a stale pass. New `PolicyBinding { policy_hash, check_versions }`; `RuleSet::policy_binding()` / `policy_hash()` (SHA-256 over the canonical JSON of the whole rule set: id, version, every rule, `required`, thresholds, lists and extension params; map keys sorted); `check_version(&RuleKind)` with `BUILTIN_CHECK_VERSION` (1, bump when a built-in check changes how it measures) and `EXTENSION_CHECK_VERSION` (0: consumer-owned code, covered by the policy hash).
  - `VerdictRecord` gains `binding: Option<PolicyBinding>` (the repair loop fills it) and `verify_current(&RuleSet)`, which returns `ReviewError::StaleVerdict` when the binding is missing or the rule set id or version, policy hash or any check version differs. Reuse a stored pass only after it returns `Ok`.
  - Record version 1.1.0 (was 1.0.0). This build reads 1.0.0 and 1.1.0; a 1.0.0 record parses with no binding and is never current. A reader of 1.0.0 only refuses 1.1.0 records.
  - Breaking for exhaustive users: `VerdictRecord` has a new public field and `ReviewError` a new variant `StaleVerdict`; neither is `#[non_exhaustive]`.
  - Not done here: CutRight's silence and loudness checks. This crate has the black-frame (`det.black_frame`) and frozen-frame (`det.frozen_frame`) checks; silence and loudness need audio measurement types and CutRight's thresholds, which are not in this repository.
  - Tests: `tests/policy_binding.rs`; the FIPS vectors for the local SHA-256 are in `src/binding.rs`. No new dependency.

## 0.3.0

- Autonomy ladder (`ladder` module), ported from CutRight's `cutright-rules::ladder` (RightKit #236). Every (content type, platform) pairing starts at `Reviewed`.
  - Promotion: at `Reviewed`, `approvals_to_review_light` clean approved finals promote to `ReviewLight`; at `ReviewLight`, `approvals_to_autonomous` more promote to `Autonomous`. The streak restarts at each promotion.
  - Demotion: a rejected final drops to `Reviewed` at any level. A failed critic check resets the streak and, on an `Autonomous` final, drops one level to `ReviewLight`.
  - `LadderPolicy` holds the thresholds (defaults 5 and 10; omitted JSON fields keep defaults; zero and unknown fields are refused).
  - `Ladder::to_json` / `from_json` write and read a state tagged `schema` = `rightkit-review.ladder`, `version` = `1.0.0`. A snapshot with another schema or a newer version is refused. A snapshot with neither field (CutRight's original format) is read as 1.0.0.
- Additive: no existing API, rule id, or verdict record format changed. No new dependencies.

## 0.2.0

- Text rule family on `ArtifactKind::Text`. Each rule is pure and takes its thresholds and lists as data. Each returns pass, fail, or inconclusive with a stable rule id and offsets or counts in the reason:
  - `det.text.banned_phrase` (`RuleKind::BannedPhrase`): case-insensitive, whole-word match against a supplied list.
  - `det.text.dash_density` (`RuleKind::DashDensity`): U+2014 and U+2013 per 100 words above a supplied maximum.
  - `det.text.semicolon_density` (`RuleKind::SemicolonDensity`): U+003B per 100 words above a supplied maximum.
  - `det.text.sentence_length_variance` (`RuleKind::SentenceLengthVariance`): population variance of words per sentence below a supplied floor.
  - `det.text.tricolon_frequency` (`RuleKind::TricolonFrequency`): tricolon sentences per 100 sentences above a supplied maximum. The detection pattern is defined in `text.rs`.
  - `det.text.stock_opener` (`RuleKind::StockOpener`): a sentence opening with a supplied one-to-three-word opener.
  - `det.text.claim_proof` (`RuleKind::ClaimProof`): each claim annotation {value, unit, subject, date} must match a supplied approved proof on value, unit and subject, with the date inside its inclusive window. Decimals compare as exact strings after canonicalisation.
  - Every text rule is inconclusive below its supplied `min_words`, when no text body is supplied, or when its denominator is zero.
- Text input: `ArtifactDescription::text` (`TextBody { body, claims }`) and `ClaimAnnotation`.
- Open rule kinds: `RuleKind::Extension { kind, params }` runs a consumer rule registered in a `RuleRegistry` (`ExtensionRule`). An unregistered kind is inconclusive, so it blocks when required. Kind names starting with `det.` are reserved.
- `run_repair_loop_with` takes a `RuleRegistry`. `RuleSet::evaluate_with` does the same for a single evaluation.
- Existing `det.*` media rule ids, their JSON shapes, and their behaviour are unchanged. Verdict record schema and version are unchanged.

Breaking Rust API changes in 0.2.0:
- `RuleKind` is `#[non_exhaustive]`. Matches outside this crate need a wildcard arm.
- `ArtifactDescription` has a new public field `text`. Struct literals outside this crate must set `text` (use `None` for media).
- Verdict record readers are unaffected.

## 0.1.0

- First published release. Shared review capability for the content pipeline: typed deterministic checks over a media or brief description (`RuleSet::standard`), declared holds and windows, disposition rules, a hard-capped repair loop (`run_repair_loop`, cap never above 5), an advisory `Judge` interface that cannot override deterministic failures, and versioned `VerdictRecord`s.
