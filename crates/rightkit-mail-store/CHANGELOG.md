# Changelog

## 0.2.3

- The doc comment of `set_download_base_url` no longer shows `option_env!` in its example: it now says the host passes a URL it baked in at its own build or read at run time. Documentation only; no code or API change.

## 0.2.2

- Publish the dependency requirements main already declares: `rightkit-fs` 0.5.0, where the published 0.2.1 requires 0.4.9. The 0.2.1 manifest on crates.io stays as published; this version carries the new requirements.

## 0.2.1

- Breaking for dependents: a dependency requirement was raised to a semver-breaking version.

## 0.2.0

- Breaking for dependents: dependency requirements `rightkit-app-settings` 0.3 -> 0.4, `rightkit-embed` 0.6 -> 0.7, `rightkit-job-queue` 0.5 -> 0.6, `rightkit-models` 0.5 -> 0.7, `rightkit-onnx` 0.2 -> 0.3. 0.1.0 was published before these requirements were raised; a semver-breaking dependency is a breaking change, so they ship as 0.2.0 instead of changing 0.1.0 in place (#1572). No source change in this crate since 0.1.0.

## Unreleased

- Public for hosts that call them from outside the store (rustdoc added, names unchanged): `db::pragma_optimize`, `db::store_lock::release`, `db::fts_index::migrate_v15` (module `db::fts_index` is now public), `db::free_space::free_bytes`, `db::query_map_collect`, `db::now_ms`, `db::fts_text::html_to_text`, `attach_cache::cache_set` and `attach_cache::enforce_shared_budget`.
- New `db::open_keyed(db_path, key)`: one keyed, verified writer connection with the store's open contract and no lock, migration or schema step (for short-lived maintenance connections such as a WAL checkpoint).
- New `db::semantic::model_install::set_download_base_url` and `download_base_url`: the host may supply the embedding-model download base URL from its own build variable; `DOWNLOAD_BASE_URL` (`RIGHTKIT_EMBED_MODEL_URL`) stays the default.
- `db::rebuild_step`, `db::RebuildStep` and `db::REBUILD_BATCH` are public: the resumable full-text rebuild that `migrate_v15` registers for a populated mailbox had no caller reachable from outside the crate, so it could never finish (its only callers were unit tests, since removed). The host app's background job drives it.
- `data_dir`: docs no longer name a test-mode refusal; the per-process fallback folder after a host refusal is `<app>-no-data-dir-<pid>` (was `<app>-under-test-<pid>`).
- Pre-migration backup hooks are closures (rightkit-db `BackupName`/`VerifyBackup`, rightkit#770): the key, timestamp name and message-count check are captured per migration, replacing the thread-local that carried them.
- Unit tests and debug-assertion switches removed (Adrian, 2026-11-03: end-to-end tests only; no debug assertions). Release behaviour unchanged.

## 0.1.0 (unreleased)

- First RightKit release, moved from MailRight (src-tauri db/*, db_schema, db_sync_apply, attach_cache, safety).
