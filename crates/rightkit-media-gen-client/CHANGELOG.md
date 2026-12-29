# Changelog

## 0.1.4
- Fix: `Orchestrator::recover_results` applies the open-request predicate (`!imported || holds`) for targeted `only = Some(rid)` recovery too, so an already-committed and acknowledged request is not replayed or handed to `commit` again.

## 0.1.3
- Addition: `JournalData::find_asset`, an import by asset id or content hash. Not compiled.
- Fix: an import its consumer has not committed is held (`JournalData::held`): `flush_acks` no longer acknowledges it, so the engine keeps the result until `ack_imports`. Not compiled.
- `Orchestrator::recover_results` (module `recovery`): drives pending requests, imports finished ones and held ones, and acknowledges only what the caller's commit accepted. A request the engine refused is asked again only with `retry_failed`; a request whose commit failed or never ran is committed by the next recovery, and each request is reported once. Not compiled.
- Additions: `Orchestrator::{refetch, cancel_job}`, `GenerationClient::catalog`, `ModelCatalog::rows`, `Error::wire_code`, `JournalData::{imported, holds, find_import}`, `RequestEntry::{spec, row}`, `generated_source::{generated_source_from_records, record_path, save_record, manifest_sha256}`.

- Fix: a request refused for `spend_cap` or `no_credentials` can be submitted again under the same id once the limit is raised or the key is stored; before, the journaled refusal stood for good. `recover` still leaves it alone, so nothing is bought unasked. Not compiled. (audit 037-3)

## 0.1.2

- Fix: a catalog row whose `min_duration_s` is above its `max_duration_s` states no range, as `models.durations` rows already did. It refused every duration. A length beyond 32 bits is ignored instead of cut.

## 0.1.1

- Publish the dependency requirements main already declares: `rightkit-fs` 0.5.0, where the published 0.1.0 requires 0.4.9. The 0.1.0 manifest on crates.io stays as published; this version carries the new requirements.

## 0.1.0 (unpublished)

Taken on the recommended option of the shape review (`docs/audits/2026-11-11-shape-matrix/reports/cut-post-redraw.md`), pending the owner's confirmation.

- First release under this name: the generation engine client that `rightkit-pipeline` 0.1.x held (moved with `git mv` from `cutright-genright`): `GenerationClient` (was `GenRightClient`), `Orchestrator`, `Journal`, `ModelCatalog`, `generated_source`.
- The process call is `rightkit_engine_host::call` (`EngineProcess`, re-exported as `ProcessRunner`; `Runner`, `RawOutput`, `EngineInfo`, `parse_reply`, `handshake`); this crate keeps its typed `Error` and converts `CallError` into it. One behaviour change from that call: a relative engine path is refused (`Error::Spawn`), and the error envelope is recognised as an object whose only key is `error`.
- Host event names are `media_gen.*` (were `genright.*`); error messages say "generation engine" instead of naming the product.
- `channel_recipe` (feature `channel-recipe`) is not here: it is a render-preset check and moved to `rightkit-video-project` 0.1.3.
