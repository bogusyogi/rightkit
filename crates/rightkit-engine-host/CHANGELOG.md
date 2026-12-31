# Changelog

## 0.2.4

- `rightkit-job-queue` is taken with `default-features = false`. Its `default` feature is empty, but its name alone made Cargo build the queue twice beside callers that turn defaults off.
- Test: `EventBroadcaster::stream` over a real local socket: a reader cut off inside a frame resumes after the last whole one; a cursor older than the log, or from before an engine restart, gets `dropped` (bogusyogi/prana#686, #734).

## 0.2.3
- **Security (not compiled):** `call` sends every engine payload on stdin, never on the command line, where other local users can read it.
- **Security (not compiled):** `Door::serve` takes the request's `params` and hands the engine only what the caller may set: a param `Door::owner_params` reserves for the owner's windows is removed for anyone else. `Request::{dispatch, device}` receive them; act on these, not on the params as received.
- Additive, moved from a host, not compiled: `door::{Request, Door::serve}`, the order of one request's steps; `Door::identified`; `Door::without_owner_params`. `Door` (new in this version) gains `stream_method` and `owner_params`.
- Additive, moved from an app, not compiled: `params::init`, the answer to `engine.init`.
- Additive, moved from a host, not compiled: `door` (`Door`, `DoorWords`, `UNVERIFIED`), the order of the checks in front of a resident engine's requests. Requires `rightkit-daemon` 0.9.12.
- Additive, moved from a host, not compiled: `host::{Service, start_by_ownership}`, which services a process starts by whether it owns the single-instance claim.
- Additive, moved from a host, not compiled: `sync_methods::through_profile_deletion`.
- Additive, from a host, written, not compiled: `access::ChatStart::ready` (the chat start refusal as text), `gate::Gate::family` (a resident-only method, and by `gate::Served` which engines serve the rest of one method family: a change only the owning engine, unpreviewed), `gate::no_device_link`, `gate::no_task_journal`, and `owner_run` (`OwnerRunLink`, `serve`): an owner run naming a device goes over the link, one naming none runs here (bogusyogi/prana#774).
- Additive, from a host, not compiled: `gate::TimeoutClass` and `gate::video_timeout_class`, how long a supervising caller waits for each shared video method, so a shell keeps only its allow-list. `models.install` and `colour.scopes`, long in `VIDEO_LONG_METHODS`, are classed long (a host that listed neither cut them off at its default).
- Additive, moved from CutRight, not compiled: `is_dry_run`, and in `gate` the shared video engine's `VIDEO_LONG_METHODS`, `video_cancel_keys` and `method_capabilities`.
- Additive, written, not compiled: `access` (`Apps`, `Methods`, `Family`, `may_call`, `owner_ui_required`, `ChatStart`), who may call what on a resident engine and the chat start gate (bogusyogi/prana#774).
- Additive, written, not compiled: `sync_methods` (the `sync.*` method sets and `profile_call_deletes`).
- Additive, from a host: `env::Env::for_app_or_exit`, the running engine's environment for an app id and data folder. Adds `rightkit-fs` (`app-dirs`). Written, not compiled.
- Additive, written, not compiled: `gate` (`Gate`, `Gated`, `no_preview`, `unknown_method`, `known`, `Command`, `find`, `is_long`, `quick_names`), the refusals in front of a method table.
- Additive, from a host: `host`. Written, not compiled.
- Additive, written, not compiled: `gate` (`Gate`, `Gated`, `no_preview`, `unknown_method`, `known`, `Command`, `find`, `is_long`, `quick_names`), the refusals in front of a method table.
- Additive: `methods` (`MethodSpec`, `Exposure`, `human`, `internal`, `model`, `methods_are_sound`, `method_table`), a host's published method table. Not compiled here.

- Additive: `params` (`Failure`, `Reply`, `req`, `opt`, `coded`, `out`, `plain`), param reading and reply shaping for a method table. Not compiled here.
- Fixed: a `--caller` given with no value is refused as a usage error instead of being ignored with its environment fallback. Not compiled.
- An engine that prints a complete JSON reply and leaves stdout open to a child no longer fails after two seconds. Not compiled.

## 0.2.2

- Additive. `events::EventBroadcaster::stream(cx, emit, stop, after, topics)` is the body of an `events.subscribe` method on a `rightkit-daemon` host: the event log as `event` frames with a resume cursor, and a `dropped` frame when events may be lost. The engine names and registers the method. `close` now ends streams too (bogusyogi/rightkit#2008).
- Requires `rightkit-job-queue` with features `serve` and `doctor` instead of `contract` and `doctor`. This crate uses no job store, so it no longer links the database (`rightkit-db`, bundled SQLite) into its consumers. A consumer that used `rightkit-job-queue` store or `contract` items without naming those features itself must now name them.

## 0.2.1

- Adds the public module `events` (Pulse's engine event types, moved here; source in the same change). Version bump. Not compiled.

## 0.2.0 (unpublished)

- `env::AppRoot` is re-exported from `rightkit_roots` (new dependency on `rightkit-roots`); it is the same type `rightkit_daemon::AppRoot` named.

Taken on the recommended option of the shape review (`docs/audits/2026-11-11-shape-matrix/reports/cut-post-redraw.md`), pending the owner's confirmation.

- Breaking: `project` and `project_cmd` (feature `project-cmd`) moved, code unchanged, to `rightkit-video-project` 0.1.3 as `engine` and `cmd` (feature `engine-commands`): they are the video project's engine layer, and engines that are not video editors no longer carry `rightkit-video-project`, `rightkit-timeline`, `rightkit-transcript`, `rightkit-app-settings`, `rightkit-fs` or `rightkit-cache` behind a feature. The `project-cmd` and `test-mode` features are gone.
- Breaking: `doctor` deleted. Its report repeated `rightkit_doctor::report` and its `capabilities` repeated `rightkit_doctor::report::capability_list`; `rightkit-doctor` is the one doctor report. Its `resource_dir` was a second resolution rule beside `env::Env::resource_dir`; the one rule is the new `env::resource_dir(os, exe)`, which `Env::resource_dir` and `rightkit-doctor` call.
- New, additive: `call`, the caller side of the engine CLI this crate serves: run an installed engine by absolute path with `--input` on the command line or through stdin past `call::MAX_INPUT_ARG_BYTES`, a null stdin otherwise, bounded output capture and a deadline, parse the JSON result or the `{"error":{code,message,details?}}` envelope into `EngineError`, and the contract-version and capability handshake against the engine's `doctor` (`call::handshake`). Moved from `rightkit-pipeline`'s `ProcessRunner` and `GenRightClient::check_capabilities`, so every engine-to-engine caller uses one implementation.
- Compared with HeardRight's engine supervision and CodeRight's daemon before the shape was fixed (see the report): the framework is the engine side of the command-engine contract (CutRight, GenRight, ScrapeRight, PostRight, MailRight). HeardRight's engine speaks typed frames over `rightkit-job-queue`'s envelope with an explicit method allowlist and has no command registry; it does not need this crate. The crate is not on the mandatory set and stays off it.

## 0.1.2 (unpublished)

- `project::shorts_path` is public, like `transcript_path`, `envelope_path` and `timemap_path`.
- Unit tests and debug-assertion switches removed (Adrian, 2026-11-03: end-to-end tests only; no debug assertions). Release behaviour unchanged.
- Removed the last `#[cfg(test)]` unit test in `data_folder.rs`.
- `data_folder`: removed `require_isolated`, `default_refusal` and `DataFolderRefusal` (Adrian, 2026-11-03: "dev mode, is mine ... real data. snapshot and restore."). The engine uses the app's real data folder; QA protects it by snapshot and restore. `qa_marked` stays for `doctor`.

## 0.1.1 (unreleased)

- New, additive: `env::Env`, the engine's process environment (operating system, executable, app data root, home) with `resource_dir()`; and `apps`, installed-app discovery for an `apps` command (`AppEntry`, `discover_installed`, `discover_with` with an injectable `Host`, `apps_report`), moved from CutRight's `cutright-engine`. Adds dependencies on `rightkit-daemon` and the `doctor` feature of `rightkit-job-queue`.
- New, additive (feature `project-cmd`, off by default): `project`, the support layer for engine command modules built on `rightkit-video-project`: `read_json`/`write_json`, transcript and analysis-folder helpers, `ClipRange`/`clip_ranges`, flat settings files (`open_settings`, `settings_object`, `settings_path`), `project_font`, `media_tools`, `title_font` and `renders_list`. `RIGHTKIT_FONT` is honoured with the new `test-mode` feature.
- New, additive (feature `project-cmd`): `project_cmd`, engine handlers for project housekeeping moved from CutRight's `cutright-engine`: `projects::m_projects_create` (`projects.create`), `slot::m_slot_fill` (`slot.fill`) and `storage::{m_storage_status, m_storage_clear}` (`storage.status`, `storage.clear`; the default project folder is `<Movies|Videos>/<product folder>`, the host names the folder). `project::parse_fps` joins the support layer. Adds `rightkit-cache`.

## 0.1.0 (unreleased)

- First RightKit release, built from the engine framework pieces of GenRight (`genright-engine`, `genright-protocol`).
- `doctor`: the engine doctor report (identity, contract version, capabilities, platform, install location, data-folder readiness, host readiness merged in), from `genright-engine` `main_doctor.rs`.
