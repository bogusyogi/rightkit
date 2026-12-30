# Changelog

## 0.1.10

- Tests only: past breakages stay caught. The code is the same.

## 0.1.9

- Fixed (usage_live): a reading asked before `forget` is no longer stored after it, and a Claude Desktop account switched while a poll was running is polled again instead of showing the old account's usage until the timer. Not run on Windows or macOS.

## 0.1.8

- Fixed: a rename made while the last one was stamped by another computer's slightly fast clock is the newest again; it lost the next merge.
- Tests for the shared account names: merging, bad copies and automatic letters.

## 0.1.7
- Additive, moved from a host, not compiled: `book::apply_owner_command`.
- Additive, moved from a host, not compiled: `usage_live::{RingCard, source_name}`, what the card of a ring holds by the name it is shown under, and the name of the place a reading came from.
- Additive, moved from an app, not compiled: `publisher_process::PublisherSeen::running`.
- Additive, moved from a host, not compiled: `profile_watch::ProfileWatch::found`, the named scan behind the watcher's switch.
- Additive, moved from a host, not compiled: `usage_live::{LineState, SessionState}`, `Usage::line_state`, `LimitWindow::{known_fraction, known_pace}`, `AgentSession::state`, `switcher::Slot::can_switch`, `switcher::Phase::busy` and `published_usage::card_account`.
- Additive, moved from an app, not compiled: module `published_read`, a usage report read back for a person (`headline`, `windows_line`, `account_rows`, `snapshot_age`).
- Additive, moved from a host, not compiled: `usage_live::{LimitName, LimitWindow::limit_name, LimitWindow::is_counted, Provider::from_id}`; `published_usage::{SignInHelp, sign_in_help, AccountSource, account_source, account_line, push_claude_members}`.
- Additive, moved from a host, not compiled: `usage_live::Usage::daily_pace`.
- Additive, moved from a host, written, not compiled: `published_usage::account_email`, `ProviderRow`, `ErrorWords` and `push_provider_row`, the publisher side of the account rows. Adds `rightkit-app-settings`.
- Fixed: an account on a domain such as `right.co.uk` is no longer named "Co"; the automatic name is the label before `co`, `com`, `org`, `net`, `ac`, `gov` or `edu` when the domain has three or more labels. Written, not compiled.
- Added, moved from a host: `usage_live::Usage::brief`, the first three plain readings with whole percentages. Not compiled.

- Additive, from a host: `profile_watch`. Written, not compiled.
- Moved from a host, not compiled: `usage_live::{record_reading, last_saved_reading}` (limit windows to the account book and back), `sync_card::SyncCard` (the chat sync behind a card), the reading of Codex's `auth.json` and the English limit-label lengths. `UsageHost` loses `codex_tokens`, `Wording` loses `label_length`, and `CodexTokens` is no longer exported.
- Added, moved from a host: `desktop_app` (Claude Desktop data folder, running check, signed-in account, account folders, cached usage). `usage_live::UsageHost` loses `desktop_account`, `desktop_reading`, `read_bounded` and `object_member` and gains `desktop_bytes_read`. Not compiled.
- `Block::until`, `Extras::unused_resets`, `Usage::reading_age` and `Usage::age_matters`: what a usage card shows of a reading. Moved from a host. Not compiled.
- Additive: `cli`, the account command; written, not compiled.
- Additive, moved from a host. `switcher_card::Switcher`: the list refresh and press sequence behind a Claude Desktop account card; the host implements `SwitcherHost`. Not compiled or run.
- Additive, moved from a host: `runs` (accounts listed within a wait, automatic sync with repointing, apply across the account folders) and `published_usage::report` with `shared_accounts`. Not compiled.
- Added: `usage_live`, the live Claude and Codex usage poll loop (backoff, saved readings, command-line profiles, other accounts' last readings, the usage endpoints, the Claude sign-in file and `claude /usage`). The host passes its words (`Wording`), switches, log, account book, Desktop cache and Codex tokens (`UsageHost`) and its file names and intervals (`UsageConfig`). Moved from Pulse's `windows/src/usage.rs`. Adds `rightkit-env`, `rightkit-http` and, on Windows, `windows`. Not compiled here.
- Added: `publisher_process`, finding the current user's publisher by program path or name; the host passes the names and layout. Not compiled here.
- Added: `published_usage`, the projection of a published usage snapshot into one record per provider and account. The host passes the file name, the publisher's name and whether it is running. Not compiled here.
- Added: `account_match`, whether two readings can belong to one account: `plans_differ` (by plan family) and `weekly_differs` (by weekly reset, ten minutes of tolerance). Reads no credential.

## 0.1.6

- Added: `usage_windows`, the pure parsing of provider usage responses into limit windows: `claude_windows` (the `/usage` endpoint's `limits`, `five_hour`, `seven_day` and `spend`), `parse_cli_usage` (the `claude /usage` text; the printed local time is read by a closure the host passes, so no platform call lives here), `codex_windows`, `codex_credits`, `codex_resets`, `parse_iso8601`, and `jwt_expiry` / `jwt_claims`. A window's name is a `WindowLabel` (session, all models, a model's weekly, spend, a Codex window by length, or other text) instead of display text; the host maps it to its own language. Parsing uses `rightkit_launcher::json::Value`, so object order and number reading are those Pulse always had. Moved from Pulse's `windows/src/usage.rs` (bogusyogi/pulse#643). Adds `rightkit-launcher` and `rightkit-crypto` as dependencies.

## 0.1.5

- Added: `desktop_usage_cache`, the usage responses Claude Desktop caches on Windows (`Cache\Cache_Data`, Chromium's block-file backend): `usage_responses(cache_dir, organizations)` returns each live `GET /api/organizations/<org>/usage` response for those organizations with the date from its own `Date:` header and the body as JSON (zstd decoded, bounded), and `is_account_id`. Read-only through shared handles; no token, cookie or credential is read. Moved from Pulse's `windows/src/desktop.rs` with its hand-written zstd decoder replaced by the `zstd` crate (bogusyogi/pulse#643).

## 0.1.4

- Fixed: `sync::claude_running_for(root)` counted a Claude Desktop that names no data folder as using every `root`. Such a Desktop runs on the platform default folder (account slots are always started with `--user-data-dir`), so it now counts only when `root` is that default; with no platform default it still counts. With Desktop open on the host, `claude restore` into any other folder refused with `claude_running` (Pulse's `claude_accounts_cli_journey` on the Mac, bogusyogi/pulse#643).

## 0.1.3

- Logic moved from Pulse into this crate (bogusyogi/pulse#643): see the module docs for what each new module holds.

## 0.1.2

- Fixed: the "is Claude Desktop running" check honours an explicit data folder. `sync::claude_running_for(root)` read the process table with a refresh that leaves out each process's executable and command line, so no process showed a `--type=` helper marker or a `--user-data-dir`, and every Desktop main process of any profile counted as using `root`. With Desktop running on the host, a check of a different folder (a test root, another profile) reported "running" and refused the sync, restore or switch. The refresh now reads the command line and the executable, as the Desktop instance listing already does, so a main process counts only when its own or its helpers' `--user-data-dir` is `root`; one that names no folder yet (still launching) still counts, and an unreadable process table still counts as running. No public signature changes. Not compiled or run here; rustfmt checked.

## 0.1.1 (unpublished)

- Unit tests and debug-assertion switches removed (Adrian, 2026-11-03: end-to-end tests only; no debug assertions). Release behaviour unchanged.

## 0.1.0 (unreleased)

- First RightKit release, moved from Pulse (`pulse-core`: claude_cli, claude_names, claude_sync, claude_desktop, and the Desktop data-folder discovery from chat/deliver_claude). Host state and settings come from `rightkit-app-host`.
