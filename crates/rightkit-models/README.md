# rightkit-models

Shared local-model manifest and installer for Right Suite apps. It owns one on-disk model store (the suite layout), model revisions and quantizations as manifests, resumable verified downloads (ETag and Range, SHA-256), hardened archive extraction (tar.gz and zip), atomic activation, shared runtime directories with reference counting, and hardware-fit preflight (disk, RAM, GPU). It is product-neutral: apps supply the manifest.

**Use it** when an app must download, verify, adopt, activate, or garbage-collect local model or runtime files, and needs the same install semantics as other Right Suite apps.

**Do not use it** to run models, to choose which model an app should use, or to fetch arbitrary files. Inference lives in the app or in crates such as `rightkit-tts-qwen`, `rightkit-onnx`, and `rightkit-ocr`.

## One store

Since 0.7.0 there is one on-disk store, the suite layout that HeardRight's live installs already use. `Store` (the manifest-driven installer MailRight and GenRight call) is a thin API over it; `suite::*` (HeardRight, ScrapeRight, CutRight) is unchanged. Decision: the 2026-11-11 shape review (`docs/audits/2026-11-11-shape-matrix/reports/family-foundation-runtime.md`, rightkit-models section) found two independent stores; the review README recommends the suite layout as the one store, pending the owner's confirmation. No path an existing HeardRight install uses changed.

How the two stores mapped before 0.7.0, and what `Store` does now:

| Concern | Suite layout (`suite::*`, unchanged) | Revisioned `Store` (0.6 and older, removed) | `Store` since 0.7.0 |
|---|---|---|---|
| Root | `<suite root>/models` (`suite::paths::models_root`) or an explicit root | any root the app passed | same: the root the app passes, laid out as a suite models root |
| Model files | `<root>/<id>/<files>` | `<root>/<id>/revisions/<key>/<files>` | `<root>/<id>/<files>` |
| Metadata | `<root>/<id>/manifest.json`: `id`, `version`, `files[]` (`path`, `sha256`, `size`) | `<root>/<id>/state.json`: active key, history, per-revision file records | the suite `manifest.json`, `version` = revision key (`1@q4`); a `FileSpec::shared` file is listed with `"shared": "<kind>"` (omitted otherwise, so suite manifests are byte-identical) |
| Revisions kept | one | active + `keep_revisions` for rollback | one; another revision replaces the entry |
| Lock | `<root>/<id>.lock` (`lock::lock_timeout`) | same file | same file |
| Download scratch | `<root>/.incoming/<id>.tar.gz(.part)`, `.part` beside each file | `<root>/<id>/.staging/<key>/` | `<root>/.incoming/<id>.staging/<key>/` (`.dl/paused.json` marks a pause) |
| Atomic replace | archive unpacked to `<root>/.<id>.installing-*`, old entry to `<root>/.<id>.previous-aside`, `recover_orphaned_install` | `.aside/<key>`, `recover` | staging (manifest included) renamed onto `<root>/<id>`, old entry to `<root>/.<id>.previous-aside`; recovery is the suite's `recover_orphaned_install` |
| Adoption | `seed_from_dir` (`<id>.staging-<pid>`) | `<root>/<id>/.adopt/<key>/` | `<root>/.incoming/<id>.adopt/<key>/` |
| Verify | `suite::manifest::verify_dir` against the trusted catalog spec (`Presence`/`Size`/`Full`) | `Store::verify` against `state.json` records | `Store::verify` against the manifest's records; the suite reader verifies a `Store` entry too |
| References | `<root>/refs/<app>.json` | same registry | same registry |
| Runtime leases | `<suite root>/runtime/model-use/<family>.lock` | honoured by `Store::gc` | honoured by `Store::gc` |
| Residency journal | `<suite root>/runtime/residency/<family>.jsonl` | `suite::lease::record_residency_at_root`, `read_residency_at_root` | `Store::record_residency`; lease with `Store::try_acquire_residency` |
| Remove / GC | `release_models`, `prune_unref_entries_with`, `prune_retired` | `uninstall`, `uninstall_revision`, `uninstall_unreferenced`, `gc` (= suite prune) | same calls; `uninstall` also removes the id's staging and aside |
| Listing | `status_at` / `set_status_at` / `base_status_at` over catalog specs | `Store::state` per id | `Store::state` per id, read from the manifest |
| Migration | `migrate_legacy_checked` (pre-suite app folders, journal in `.migration/`) | none | an entry in the 0.6 layout is migrated on first lock (below) |

**`Store` methods whose meaning changed in 0.7.0** (signatures are unchanged):

- `rollback(id, None)` is always `NoRollback`; `rollback(id, Some(key))` succeeds only for the installed key, unchanged. There is no earlier revision to return to.
- `InstallOptions::keep_revisions` is ignored. Installing another revision replaces the entry; the outcome's `previous` names the replaced key and `Event::Pruned` reports it.
- `state(id)` reads the entry's `manifest.json`: `active` is the installed key, `revisions` has that one record, `history` is empty; `installed_at_unix` is the manifest's modification time.
- `revision_dir(id, key)` is `<root>/<id>` for every valid key; `verify(id, key, _)` is true only for the installed key.
- `uninstall_revision(id, key)` removes the whole entry when `key` is installed, else `NotFound`.
- Legacy aliases: an alias outside the store root links to `<root>/<id>`. An alias mapped inside the store root (GenRight's `<root>/<id>/r<N>`) is not written, because the entry is already that flat directory (`AliasStatus::Disabled` with a message).
- A `FileSpec` (not shared) whose path starts with `manifest.json` is refused (`InvalidSpec`): that name is the entry record.
- An install replaces the whole entry directory; any real file or folder the app kept in `<root>/<id>` that the previous manifest does not list is carried into the new entry.

**Old-layout entries (MailRight, GenRight; not live).** They are found without a re-download. `state`, `verify` and `resolve` read `state.json` + `revisions/<key>/` while the entry is still in that layout; the first call that takes the model's lock (`resolve`, `recover`, `install`, `adopt*`, `rollback`, `discard_staging`, `sync_legacy_alias`) migrates it: the active revision directory (checked against its recorded sizes) is renamed into `<root>/.incoming/<id>.migrate`, its record written there as `manifest.json`, any real non-store folder in `<root>/<id>` moved along, and the result renamed onto `<root>/<id>`. Each step is a rename or an idempotent write and resumes after a crash. Earlier revisions (rollback history) and paused old-layout installs are dropped. An entry whose active revision fails its size check is left alone (it did not load before either) and is replaced by the next install.

## Features

| Feature | Default | Pulls in | Effect |
|---|---|---|---|
| `rightapps` | off | `ed25519-dalek`, `base64`, `url`, `chrono` | Enables `RuntimeArtifactClient`, which resolves and installs RightApps promoted private artifacts with signed-manifest verification. Without it, only the app-supplied manifest path compiles. |
| `dev-worker-override` | off | nothing | **Development only. Never enable it in a release build.** Makes `ModelHttpOptions::allow_loopback_host(host, port)` take effect, so one named loopback host and port can be reached for a local debug worker. Without the feature the call is accepted and does nothing, and loopback stays refused. |

The default feature set is empty.

## Platform support

Platform-specific code is gated with `cfg(windows)`, `cfg(target_os = "macos")`, and `cfg(unix)`, mainly in `alias.rs`, `disk.rs`, `hardware.rs`, and the `suite/` modules. The store layout, locking, and path validation are the same code on each platform. Symlink and hard-link behavior follows the host file system. `Hardware::probe_with` accepts an app-supplied override for hosts where the probe is unreliable.

### Android (planned; nothing compiled or run on a device)

Android has no `HOME`, no per-user suite folder and no shared store between apps. The app calls `init_android_files_dir(Context.getFilesDir())` once at startup (or builds a store with `ModelStore::at_android_files_dir(files_dir, app_id)`); models then live in `<filesDir>/models`. `Hardware::from_android(&AndroidFacts { total_ram_bytes, supported_abis, low_ram_device, sdk_int, cpu_cores })` builds the hardware profile from facts the app reads through the Android API (profile `android-<N>gb`, CPU only, usable pool half of RAM as for any host without a GPU). `Platform::matches` understands `android` and `aarch64-linux-android`. See the 0.4.1 changelog entry for what is unverified.

Published version: see `INDEX.md` at the repository root. Release notes: see [CHANGELOG.md](CHANGELOG.md) and `INDEX.md`.

## Example

Illustrative. The model store and install calls below are shown with the types from `src/store.rs` and `src/install.rs`. For compiled usage, see the registry recipe `ci/consumers/rightkit-models` (install through `Store`, suite layout, old-layout migration) and the e2e probe `e2e-app/crates/engine/src/probes/models.rs` (download, resume, upgrade, corruption).

```rust,ignore
use rightkit_models::{InstallOptions, Store};

let store = Store::new("/application-data/models", "my-app");
// Build a manifest for the app's model (see the crate's spec module), then
// install it through the store's install API. Progress and activation events
// are delivered to a callback supplied by the app.
```

### Building a `ModelSpec`

`ModelSpec` is `#[non_exhaustive]` from 0.3.0, so build it with the constructor rather than a struct literal:

```rust,ignore
use rightkit_models::{ModelSpec, RevisionSpec};

let spec = ModelSpec::new("whisper-tiny", vec![RevisionSpec { /* revision, files, ... */ ..Default::default() }])
    .with_label("Whisper tiny");
```

### Grant rate limits

`suite::grant::try_acquire_grant_pinned` and `try_acquire_grant_with_client` return `GrantError`. `GrantError::RateLimited { retry_after, message }` is an HTTP 429 from the model worker, with the parsed `Retry-After` (delay-seconds or an IMF-fixdate, converted to a delay from now). `GrantError::retry_after()` returns it. `GrantError::Failed` covers everything else. The grant POST is never replayed, so the caller decides when to retry. The `String`-returning functions (`acquire_grant_pinned`, `acquire_grant_with_client`) keep their signatures and messages.

### Download HTTP options

Downloads stream HTTP bytes directly into destination-local `rightkit-fs::AtomicWriter` staging while computing SHA-256. Separate `.part` checkpoints preserve cancellation & Range resume. Before publication, `commit_checked` syncs file contents & rehashes staged bytes; transfer, digest, sync, verification & rename failures preserve existing destination contents. Model payloads are rebuildable, so publication uses `durable: false` with default `Rename`: success atomically exposes verified, synced file contents, without parent-directory sync or rename persistence across power loss. This policy avoids reporting an ordinary failure after replacing previous content.

Checkpoint, resume metadata & metadata-staging names must differ from destination, including when destination is absent. Endpoint symlinks, including dangling links, are refused before checkpoint writes; parent symlinks remain supported. Parent resolution & existing file identities detect path aliases. Windows uses native ordinal case comparison in matching parent directories & RightKit filesystem plain-name rules to refuse trailing-dot/space aliases; Unicode names remain supported. macOS probes native case & Unicode equivalence inside an exclusively created private directory, then removes it before downloading. Case-sensitive volumes retain distinct names; Unix trailing-dot, trailing-space & Unicode names remain supported.

`http::ModelHttpOptions` configures the transport for downloads (`http_client_with_options`, `ModelHttp::new`, `Store::with_http_options`, `ensure_with_grant_via`). Every default is the previous behaviour.

| Option | Default | Meaning |
|---|---|---|
| `trust` | `TrustRoots::Platform` | Which roots verify servers. `Platform` is the operating system's trust store. `Bundled` is the Mozilla root set compiled into `rightkit-http`, ignoring the machine's store. `rightkit-http` offers no other source, so an app cannot supply its own roots. Verification cannot be turned off. |
| `user_agent`, `app` | `rightkit-models/<version>` | Full value, or `<app>/<version> rightkit-models/<version>`. The value is validated as a header value (printable ASCII, not empty, no edge whitespace): `ModelHttp::try_new` and `ModelHttpOptions::validate` report a bad one; `ModelHttp::new` falls back to the default instead of failing. |
| `connect_timeout` | 30 s | Connection phase limit. |
| `header_timeout` | 60 s | Longest wait for the response headers. |
| `read_timeout` | 120 s | Longest wait for the next body bytes (idle limit). |
| `body_timeout` | none | Total time for one body, from the headers. |
| `total_timeout` | none | One budget for a whole download call: every attempt, the pauses between them and the body. Bytes arriving does not extend it. When it runs out the download fails with "download exceeded the total time budget of ..." and nothing is retried; the `.part` file is kept for a later resume. |
| `retries` | 2 | Automatic retries after the first attempt, so three attempts by default (`DEFAULT_RETRIES`). `0` makes one attempt. Retried: transport failures, stalled bodies, 408, 429 and 5xx; the pause grows from 250 ms to 1 s and never passes `total_timeout`. |
| `max_redirects`, `proxy`, `address_policy` | 10, environment, public-web | As before. |

A single-budget download, like the 3600 s one HeardRight used, is `ModelHttpOptions { total_timeout: Some(Duration::from_secs(3600)), retries: 0, ..Default::default() }`.

#### Debug worker override (feature `dev-worker-override`, development only)

`ModelHttpOptions::allow_loopback_host("127.0.0.1", 8787)` lets a development build reach one named loopback host on one port, for example a local worker, which the public-web address policy otherwise refuses. It is narrow by construction and compiled out of effect in a release build:

- It is honoured only when `rightkit-models` is built with the non-default feature `dev-worker-override` (`http::DEV_WORKER_OVERRIDE_ENABLED`). Without the feature the call is accepted and ignored, so configuration cannot enable it in a release build.
- A request whose URL names exactly that host and port is sent by a separate client with no proxy and no redirects, and that client may reach loopback for that host only. Every other URL, including the same host on another port, goes through the normal client, where loopback stays refused. `ModelHttp::client_for(url)` makes that choice; downloads and `ensure_with_grant_via` use it, and `ModelHttp::client()` is always the normal client.
- Redirects never ride on it. The normal client carries no allowance, so a redirect to that host and port from any other server is refused like any loopback redirect, and a redirect answered by the allowed host is not followed (the 3xx fails the download).
- `host` is a name or IP literal (`localhost`, `127.0.0.1`, `[::1]`); the allowance applies to loopback addresses only, so a name that resolves elsewhere gains nothing.

## Additional capabilities

Added in 0.2.0:

- `Store::adopt` / `adopt_with`: verify an existing install against the pins
  and record it without downloading (hard link on the same volume, else copy;
  atomic swap; fails closed, never records a partial adoption).
- `Store::resolve` / `resolve_or_legacy`, and the opt-in legacy flat alias
  (`Store::with_legacy_alias_root`: `<alias root>/<id>` links to the entry
  directory, maintained on install, adopt, uninstall and GC; see "One store").
- Disk preflight credits staged, same-key installed (hard-linked) and shared
  files whose pins match (`Event::PreflightCredit`).
- Shared runtimes: `FileSpec::shared = Some(kind)` places a file under the
  app-configured `Store::with_shared_root(kind, dir)`; traversal-checked,
  pinned, never overwritten (`ErrorCode::Conflict`), kept on uninstall.
- `InstallOptions::pause` keeps staging and resumes (HTTP Range with a strong
  ETag, else a clean restart); `cancel` discards staging. `Store::paused`,
  `Store::discard_staging`.
- `Requirements::{cuda_vram_gb, mps_memory_gb, remote_only}`,
  `FitKind::{RentalOnly, Api}`, `Hardware::probe_with(Option<HardwareOverride>)`
  (app-supplied path or JSON, lenient shape), `ProfileAlias`.

Added in 0.2.1:

- `Store::adopt_then_install`: partial adoption in one locked install: adopt
  every present, pin-matching file (hard link, else copy), download only the
  missing or mismatching ones, one atomic swap. Pins are required; nothing is
  recorded until every file verifies; preflight counts only bytes still needed.
- `Store::with_legacy_alias_map` / `with_legacy_alias_paths`: per-id alias
  locations, including inside the store root (`<root>/<id>/rN`, never a
  store-owned name) or a flat runtime dir allowed with
  `Store::with_legacy_alias_allowed_root`. Real paths are never replaced.
- `Store::with_url_rewrite(base)`: test/dev seam that sends downloads to a
  loopback mock (`http://` on `127.0.0.0/8`, `localhost` or `[::1]` only;
  never read from the environment). `Store::download_url` shows the result.

Added in 0.2.2:

- Shared-runtime reference counting: `Store::register_shared(app, kind, version)` records that an app uses `<tools root>/<kind>/<version>` in `tools/refs` (the tools root is `tools` beside the store root, or `Store::with_tools_root`); `Store::unregister_shared(app)` drops them, and `Store::unregister_app` now does so too (its return value is still model ids).
- `Store::gc_shared(kinds)` removes, under the registry lock, unreferenced `tools/<kind>/<version>` directories for the listed kinds only (unlisted tools such as yt-dlp are never touched; an empty list removes nothing) and returns the `(kind, version)` pairs; symlinks are never followed, `tools/refs` is untouched, and a corrupt ref aborts with nothing removed.
- `suite::paths::shared_runtime_dir(kind, version)` / `shared_runtime_dir_at(tools_root, kind, version)` validate both as single safe path segments (`InvalidSpec` otherwise).

See `tests/install.rs`, `tests/adoption.rs`, `tests/partial_alias_rewrite.rs`,
`tests/e2e_resume.rs`, and `tests/shared_runtime_gc.rs` for end-to-end usage. The tests use the
`rightkit-http` testing `MockServer` (Range, dropped connections, servers without resume) as a dev-dependency.
`tests/http_options.rs` covers the HTTP options above (trust roots, user agent validation, timeouts,
retries, the total budget) against in-process listeners; its `dev-worker-override` tests run when the
feature is enabled, and one test checks that the allowance is ignored when it is not.

## Runtime libraries are not model files

`FileSpec::shared` is for files that belong to a model and are reference-counted with it. A native runtime library an app loads itself (ONNX Runtime, DirectML, PDFium, whisper.cpp, ggml) is not a model file: pin it as a row of the native-library catalog (`crates/rightkit-ffmpeg/catalog/native-libraries.json`), stage it at build time with `right-release stage-sidecar` (entry kind `native-library`, see `docs/STAGE-SIDECAR.md`), and bind or load it at run time through the catalog-verified entry point (`rightkit_onnx::bind_installed_runtime`, `rightkit_asr::WhisperCpp::load_verified`).

## Runner probes, tiered fit and download options (unreleased)

- `probe::ProbeRunner` (an async `run(program, args)` returning stdout and exit status) lets a confined caller run every probe child through its own adapter. `Hardware::probe_with_runner(&runner)` runs `nvidia-smi` plus `wmic` (Windows) or `system_profiler` (macOS) through it; RAM comes from `hardware::total_memory_bytes()`, which reads the OS in-process (macOS: `sysctlbyname`). The runner must bound each probe itself; the crate has no runtime to time it out.
- `probe::detect_inference_runtimes(&runner)` runs `--version` for `ollama`, `llama-server` and `vllm` and returns detected/version/install hint for each.
- Pure parsers on captured output: `parse_nvidia_smi_csv`, `parse_wmic_video`, `parse_system_profiler_displays`, `parse_memory` (GB).
- `TieredRequirements { min_memory_gb, recommended_memory_gb, min_vram_gb, recommended_vram_gb }` and `Hardware::tiered_fit(&req)` return `TieredFit { verdict: FitVerdict::{Good, Caution, Unknown, TooLarge}, confidence: FitConfidence::{High, Medium, Low}, reason, detected_memory_gb, detected_vram_gb }`. RAM and VRAM are compared against the recommended and minimum figures; `Requirements` and `estimate_fit` are unchanged.
- `download::download_resumable_with_options(client, request, max_bytes, DownloadOptions, progress)` adds two opt-ins to the default download. `discard_partial_on_cancel` deletes the `.part` and its resume record on cancel. `resume_without_strong_etag` resumes when the server sends only a weak ETag, `Last-Modified` or nothing; it applies only when the request pins a sha256 and the response continues at the saved offset with the saved total, and a same-size splice then fails the pin (`ErrorCode::HashMismatch`). Without the pin it is ignored.
- Byte-range resume still requires a strong ETag by default. A weak ETag restarts from zero (documented on `download_resumable`).

## Shared Whisper model

One Whisper large-v3-turbo model serves HeardRight and ScrapeRight. Both apps
must resolve the same entry, `whisper-turbo`, through `suite::whisper`:

```rust,ignore
use rightkit_models::suite::{ensure_whisper_model, resolve_whisper_model, WhisperKind};

// Engine start: read-only, size-verified, no network.
let model_file = resolve_whisper_model(WhisperKind::Ggml)?;
// Install or repair: entitlement-gated (the app's signed Pro entitlement is the bearer,
// no worker grant), locked, SHA-256 verified, atomic.
let model_file = ensure_whisper_model(WhisperKind::Ggml, "heardright", Some(&entitlement_bearer), &|| false, |_| {})?;
```

- **Format.** whisper.cpp 1.9.3 loads the ggml `.bin` file
  (`whisper_turbo_q5_k.bin`, q5_k quantization). It does not read GGUF. Any
  check that looks for a `.gguf` extension will never find this model.
- **Location.** `<suite>/models/whisper-turbo/whisper_turbo_q5_k.bin`. The store
  id must be one path segment and each archive replaces its whole entry dir, so
  the other Whisper artifacts are separate entries and do not appear in this
  directory. `resolve_whisper_model(WhisperKind::CoreMl)` returns `NotFound`:
  the macOS and iOS `whisper-multi` bundles are pinned by archive digest only.
- **Pins.** The archive (`whisper-win.tar.gz`, SHA-256 `7ae8e622...`, one top-level
  `whisper-win/` dir holding the `.bin`) is the
  download trust anchor, and the `.bin` file is pinned by SHA-256 and size
  (`fcacbe37...`, 574,041,195 bytes), so an installed copy is proven on its own.
  Install and repair fail closed on any mismatch.
- **Access.** The archive is Pro-gated (`requires_auth`). The grant route for
  this model has not been exercised, so `GrantConfig::model` for it is unverified.
- **Availability.** The archive is stored at
  `rightsites-updates/heardright/whisper/windows/multi.tar.gz` (3 Dec 2026). The
  worker serves `/whisper-win.tar.gz` once rightsites deploys the Pro route
  (bogusyogi/rightsites#96); until then it answers 404 and
  `resolve_whisper_model` returns `NotFound`.

## EmbeddingGemma 2 Q4 (route not yet served: adopt a local copy)

The catalog entry `catalog::embedding_gemma_q4_spec()` (store id `embeddinggemma2-q4`,
revision `b64acc4`) describes the six files of one flat
directory: `model_q4.onnx`, `model_q4.onnx_data`, `tokenizer.json`, `tokenizer_config.json`,
`config.json`, `special_tokens_map.json`. Total 187,632,172 bytes. Every file is pinned by size
and SHA-256 (`catalog.rs`, `EMBEDDINGGEMMA2_Q4_FILES`). `rightkit-embed` reads `model_q4.onnx`, `tokenizer.json` and `config.json` (`rightkit-embed/src/embedder.rs:189`, `:209`, `:709`) and checks `model_q4.onnx_data` (`:740`); it does not read `tokenizer_config.json` or `special_tokens_map.json`.

- **Route not yet served.** The model worker has no route for this bundle. Its only served
  routes are two Parakeet archives (`rightsites/workers/heardright-models/src/index.ts`,
  `MODEL_SPECS`). The intended grant route, `EMBEDDINGGEMMA2_Q4_INTENDED_ROUTE`, is a name only.
  A grant also needs one whole-object SHA-256, and this bundle is pinned per file, so an archive
  pin would have to be added first.
- **Adopt, do not download.** Every `RemoteFile` has `url: None`, so `can_download()` is false
  and `ensure` makes no network request; it returns "no download endpoint exists" for an entry
  that is not on disk. To make the entry ready, place the six files byte-identical in
  `<models-root>/embeddinggemma2-q4/`. The verify-before-adopt step then checks each file's size
  and SHA-256 against the pins, writes the manifest, and registers the ref. A seed-dir copy
  would not work for this spec, because `download_files` (the only caller of the seed branch) runs
  only when some file has a URL. This adoption path is unexercised: the test covers the spec only.
- **Placement.** Not in `base_catalog()` (not every install needs it), not in `add_ons()`
  (adopt-only: no route is served, so there is nothing to offer for download), and so not in
  `all_models()`. Reach it with `embedding_gemma_q4_spec()`.
- **Licence.** To be confirmed. The existing specs in this catalog carry no licence field, and
  none was sourced for this bundle.

## EmbeddingGemma 2 E43 archive (pins wired)

E43 (int8 token table, batched ingest graphs; read by `rightkit-embed` 0.6.1) ships as one worker-served `.tar.gz` at `EMBEDDINGGEMMA2_E43_DML_URL` (one top-level wrapper directory `embeddinggemma2-e43-dml/`), verified against a whole-archive SHA-256 and size before extraction. The 21 per-file pins are final (`EMBEDDINGGEMMA2_E43_DML_FILES`, archive owner 2026-10-22, bogusyogi/rightkit#224; 494,393,592 bytes installed, `EMBEDDINGGEMMA2_E43_DML_INSTALLED_SIZE`): the ten query graphs `model_{16,32,48,64,96,128,192,256,384,512}.onnx`, the six ingest graphs `ingest-b{4,8}_{32,128,512}.onnx`, `model.onnx_data`, `embed_tokens.i8.npy`, `embed_scales.f16.npy`, `tokenizer.json` and the schema-2 bundle manifest `embed-manifest.json`, which is exactly the layout `rightkit-embed` reads. The archive itself is pinned in `EMBEDDINGGEMMA2_E43_DML_PINS` (SHA-256 `b181f45c…`, 370,860,871 bytes, sealed 2026-10-22), so `embedding_gemma2_e43_dml_spec()` returns `Ok`; the download verifies the whole archive against that pin before extraction and the per-file pins after. The spec is public-read (no bearer) and not in `base_catalog()`, `add_ons()` or `all_models()`. The worker `MODEL_SPECS` entry and the upload at the route are the worker owner's part.

**Why `embed-manifest.json`.** The suite store writes its own entry record to `<entry>/manifest.json` in every entry directory (the shared layout, unchanged). A bundle manifest of that name would be replaced by the store's record after an install, leaving the entry `Partial` and `rightkit-embed` without a schema-2 manifest. The bundle manifest is therefore sealed as `embed-manifest.json` (same bytes as before, same SHA-256 `6b6c02a1...c509`, 1,041 bytes), and `rightkit-embed` 0.6.1 reads `embed-manifest.json` first and falls back to `manifest.json` (older bundles, adopt-only directories).

## Parakeet Ultra (`parakeet_ultra_spec`, additive)

moondream/parakeet-ultra weights on the Parakeet TDT v3 graphs (CC-BY-4.0, based on NVIDIA parakeet-tdt-0.6b-v3; bogusyogi/rightkit#897). `parakeet_ultra_spec()` returns `Err(MissingParakeetUltraPins)` on a platform whose pins are `None` (Linux only; Windows and macOS are both live), so nothing downloads unpinned bytes.

| | Windows | macOS |
|---|---|---|
| Store id | `parakeet_tdt_ultra_static1500_fp16int4_20261022` | `parakeet-tdt-ultra` |
| Route | `/parakeet/windows/ultra.tar.gz` | `/parakeet/macos/ultra.tar.gz` |
| Pins | `PARAKEET_ULTRA_WINDOWS_PINS` (sealed 2026-10-22) | `PARAKEET_ULTRA_MACOS_PINS` (sealed 2026-10-22; archive `23610964...d4ee`, 391,192,167 bytes, installed 432,894,292 bytes) |
| Files | `config.json`, `encoder-model.onnx`, `decoder_joint-model.onnx`, `mel_nemo.onnx`, `mel_nemo.onnx.data`, `vocab.txt`, `NOTICE.txt` | `pipeline.json`, `vocab.txt`, `NOTICE.txt` and the four `.mlmodelc` stage bundles (IR, `metadata.json`, `coremldata.bin`, weights, analytics): 23 files |

The archive SHA-256 and size are pinned (the download is capped at the size and checked exactly); `legacy_dirs` is empty; `retired_store_ids` names the Parakeet TDT v3 ids (`PARAKEET_ULTRA_RETIRED_STORE_IDS`: both platforms' entries plus `parakeet_tdt_v3_dynamic_b64_fp16storage_20260720`). Ultra is not in `base_catalog()` or `all_models()` (promotion is the release owner's call). `ModelStore::parakeet_ultra_spec()` and `resolve_parakeet_ultra()` sit beside the v3 accessors. Each archive's own `manifest.json` is deliberately unpinned and unlisted on both platforms: the suite store writes its own `<entry>/manifest.json` record to the same path, so a pinned archive manifest would collide with it. The builder refuses a file set that is not exactly `PARAKEET_ULTRA_REQUIRED_PATHS` and an installed size that is not the sum of the file sizes. The grant worker model name for Ultra is the caller's `GrantConfig::model`; this crate does not choose it.

## Speech models are HeardRight's (rightkit#1316)

Only `SPEECH_OWNER_APP` (`heardright`) may hold a speech model; every other app gets speech through HeardRight. `is_speech_model_id` covers every Parakeet id (TDT, Ultra, the retired TDT variants in `PARAKEET_TDT_RETIRED_STORE_IDS`) and `whisper-turbo`.

- Registration (`register_ref`, `refs::register`, `Store::register_app`, every ensure) refuses a speech id from any other app; an ensure refuses before any download.
- Every GC and prune counts a speech id only in HeardRight's ref: a foreign speech ref already on disk never pins an entry.
- `parakeet_spec()` (TDT v3) is in no catalog list: `base_catalog()` is OCR on Windows and empty elsewhere.
- `retire_speech_models(models_root, "heardright", active)` / `ModelStore::retire_speech_models(active)`: HeardRight calls it after activating `active` (Ultra). With `active` Ready, it strips every retired TDT id from every readable ref in every registry and removes each entry. Foreign refs, a foreign Parakeet runtime lease and a corrupt ref file never block it. An install in progress or a held entry lock keeps that entry; an OS refusal (a file still mapped on Windows) leaves the live entry intact in `failed`. Any other caller, a non-speech `active` or an `active` that is not Ready is an error. Idempotent.

## Seeding a bundled model (no download)

`ModelStore::seed_from_dir(spec, src_dir)` installs a model that ships inside the app's resources. It copies only the files the trusted catalog spec names into `<id>.staging-<pid>` beside the entry, stamps the trusted manifest there, verifies every file at full depth against the catalog pins, and publishes with one rename. A copy that fails verification is never published; a previous entry is moved aside and restored on failure. Each run under the entry lock removes `<id>.staging-*` and `<id>.replaced-*` leftovers from dead installs. The return value is `SeedOutcome::NoSource` (no source directory; nothing touched), `AlreadyComplete` (the store already verifies at full depth) or `Seeded`.

`ModelStore::effective_status(spec, siblings, mode)` reports where an app should load a model from without registering anything: this store's entry when present, else the first verified sibling entry on the machine-wide store.

## Releasing models and retired-entry pruning

- `suite::refs::release(refs_dir, app, ids)`, `ModelStore::release(ids)` and `Store::release_app_model(app, ids)` drop one app's refs to the listed ids only and return the listed ids no app references any more (sorted). Idempotent; an invalid id or a corrupt ref file is an error and changes nothing. Release itself deletes nothing.
- `ModelStore::release` then prunes, from the freed ids, the ones a spec retires (`retired_store_ids` of every catalog spec plus Ultra's), skipping any entry with an install in progress or a held entry lock, and everything while a runtime-family lease is active. `ModelStore::release_with_report(ids)` returns what was removed, kept and failed. Ids nothing retires stay for `gc`.
- Retired-id pruning after an ensure (`ensure_ready`, `ModelStore::ensure`, ...) counts every app's refs, including this app's own: referenced ids are never pruned. Call `release` explicitly after the replacement is Ready. The old entry need not be byte-identical to the new one. It runs on every ensure that leaves the spec Ready (already Ready, adopted, or downloaded), is best-effort (a failed removal, for example a file loaded on Windows, never fails the ensure). Entries are renamed to hidden retirement directories before removal; later prunes sweep leftovers. `ModelStore::prune_retired(spec)` returns its report or retries it.

## EmbeddingGemma 2 accelerator bundles (Core ML on macOS, E40 on Windows)

The suite embedding model is EmbeddingGemma 2. Two platform bundles are described, both per-file and pinned by size and SHA-256. The macOS Core ML bundle is an add-on: it is in `add_ons()` and `all_models()` on macOS (never `base_catalog()`), found by `spec_by_id(EMBEDDINGGEMMA2_COREML_ID)` and ensured on demand with `ModelStore::ensure_by_id` (public-read, no bearer). The Windows E40 export is reached only by its own function (not in `base_catalog()`, `add_ons()` or `all_models()`). The pin tables exist on every platform; `embedding_gemma2_platform_specs()` returns the one for this platform.

| | macOS | Windows |
|---|---|---|
| Spec | `embedding_gemma2_coreml_spec()` | `embedding_gemma2_e40_dml_spec()` |
| Store id | `embeddinggemma2-coreml` | `embeddinggemma2-e40-dml` |
| Files | `EmbeddingGemma2Text.mlpackage/{Manifest.json, Data/com.apple.CoreML/model.mlmodel, Data/com.apple.CoreML/weights/weight.bin}`, `embeddings.bf16`, `tokenizer.json`, `config.json` (584,748,275 bytes) | `model_32/64/128/256/512.onnx`, `model.onnx_data`, `embed_tokens.f16.npy`, `tokenizer.json` (592,894,933 bytes) |
| URLs | `https://huggingface.co/FluidInference/embeddinggemma-2-coreml/resolve/3f978ddf92cac9aa07eb2dcf6eb36cf450f3dba4/<path>` (live) | `<MODEL_DOWNLOAD_BASE>/embeddinggemma2-e40-dml/e40-daa72c5/<file>` (**route pending**) |

- **E40 route pending.** The worker (`rightsites/workers/heardright-models`) has no route and the files are not uploaded, so `ensure` fails on download until both exist. `can_download()` is true because the URLs are set. Placing the eight files byte-identical in the entry dir adopts them. The layout follows the Parakeet precedent (model name, then revision, then file). Whether the route needs a bearer is undecided; the entry assumes none.
- **Core ML.** Only the text encoder is listed; the repository's audio and vision packages and `position_embeddings.f16` are not. An `.mlpackage` is a directory, so every file inside it is listed. `rightkit-embed` cannot run it yet (README of that crate).
- `manifest.json` of the E40 build is not listed: it records the build time and is not byte-stable.
- Licence: Core ML card says Apache-2.0; E40 derives from `onnx-community/embeddinggemma-2-ONNX`, licence not confirmed here.

## Wrapping this crate

An app that wraps the suite crate (a shared-store wrapper or a host SDK) re-exports the
handle types at the crate root, so the wrapper and its callers need only one import path:

```rust
use rightkit_models::{EntitlementError, ModelStore};
use rightkit_models::suite::catalog::ModelSpec; // the suite's catalog spec, not the root `ModelSpec`
```

- `ModelStore::shared(app_id)` binds the machine-wide shared store (the root is `rightkit_roots::Suite::resolve`, the per-user default; no environment variable overrides it in any build); `ModelStore::at_models_root(root, app_id)`
  binds an explicit directory (tests, sandboxes). `with_http_client` swaps the transport.
- `EntitlementError` is what `try_ensure_entitled` returns. Match on it to tell "not entitled"
  (`NotEntitled`), "back off" (`RateLimited`), "retry" (`Transport`) and "local failure" (`Install`).
- The root `ModelSpec` re-export is the declarative manifest type from `spec`. The suite's catalog
  type is `suite::catalog::ModelSpec`, and `try_ensure_entitled` takes that one.

## Entitlement downloads and bounded lease waits

Two ways to call the entitlement-gated add-on download. They differ in the bearer
they take, so check which one you call:

- `ModelStore::ensure_entitled(spec, bearer, ...)` and `suite::whisper::ensure_whisper_model`
  take the full `Authorization` header value, for example `Bearer <token>`, and send it
  unchanged. A bare token is not corrected, so the server answers 401.
- `ModelStore::try_ensure_entitled(spec, token, ...)` takes the raw token. The crate
  sends `Authorization: Bearer <token>`. Surrounding whitespace and one leading `Bearer `
  (any case) are stripped, so a pasted `Authorization` value works. A value that is then
  empty, or still has whitespace or non-ASCII characters, is refused before any request
  with `EntitlementError::InvalidRequest`.

`try_ensure_entitled` returns typed errors so an app can branch on them:
`NotEntitled { status }` for 401 or 403; `Refused { status, message }` for other
non-success statuses after the transient-status retries; `RateLimited(GrantError)` for
429, with `retry_after()` giving the server's `Retry-After` (the same type the grant API
returns); `Transport` when no response arrived; and `Install` for verify, disk, hash or
install failures. Its `Display` text matches the string API.

A lease wait with no bound is unlimited: `LeaseOptions { wait: None, .. }` waits as long
as another process holds the model. An interactive app should bound the wait and show who
holds it. `LeaseOptions::interactive()` waits at most `suite::lease::INTERACTIVE_WAIT`
(120 seconds) and has no cancel hook; set `cancel` and `waiting` with struct update
syntax. `LeaseOptions::within(d)` sets any bound. The struct default is unchanged.

## RightApps promoted private artifacts (`rightapps` feature)

The example below is illustrative and not compiled as a doctest. It shows the call sequence, and the host in the example is a placeholder, not a verified endpoint.

`RuntimeArtifactClient` resolves an artifact ID, current promotion row ID or
signed manifest pointer through `POST /v1/apps/:appKey/runtime-artifacts/resolve`.
Pass RightApps
`signedToken` from license activation/refresh, not
`activationToken` or a purchase key. Server checks current Pro entitlement,
active device & license status before minting an object-scoped download grant
that expires within five minutes. Model access does not require an active
software-update window.

Pin the raw 32-byte Ed25519 public key corresponding to
`rightkit-runtime-artifacts-2026-07` in application source/build configuration.
It must equal server `RIGHTSITES_RUNTIME_ARTIFACT_PUBLIC_KEY`; never trust a key
returned by resolve. Signing-key material is not needed in consumers.

```rust,ignore
# #[cfg(feature = "rightapps")]
# fn install(signed_token: &str, runtime_public_key: [u8; 32]) -> Result<(), Box<dyn std::error::Error>> {
use rightkit_models::{RuntimeArtifactClient, Store, InstallOptions};
use rightkit_models::rightapps::RuntimeArtifactTarget;

let client = RuntimeArtifactClient::new("https://api.example.invalid", runtime_public_key)?; // placeholder host
let artifact = client.resolve(
    "genright",
    "qwen3-customvoice",
    signed_token,
    &RuntimeArtifactTarget::current(),
)?;
let store = Store::new("/application-data/models", "genright"); // use app's native data directory
let installed = client.install(
    &artifact, &store, "qwen3-customvoice-talker", &InstallOptions::default(),
    |event| { /* forward progress, pause, activation events to UI */ },
)?;
let model_path = installed.dir.join(&artifact.envelope().manifest.object.filename);
# let _ = model_path;
# Ok(()) }
```

Run this blocking API on a worker thread (`spawn_blocking` in Tauri/Tokio).
Installation reuses model-store locks, signed SHA-256 & size pins, resume with
strong ETags, immutable digest revision directories & atomic activation. Raw
artifact bytes are installed; archives remain archives. Configure
`InstallOptions::pause` for retained partial downloads; cancellation discards
staging. After `ExpiredToken`, refresh the signed license token, resolve again
& install with the same model ID. An unchanged object digest resumes partials
even when its grant URL changes. Network errors retain staging too.

Errors include `NotEntitled`, `ExpiredToken`, `SignatureMismatch`,
`DigestMismatch`, `SizeMismatch`, `Network`, `InvalidManifest`, `NotFound` &
`Store`. Download URLs are sensitive capabilities: do not log or persist them;
`ResolvedRuntimeArtifact` Debug output omits its URL. Resolve & download do not
follow redirects or forward a license token to the download host.

OS-independent bytes use promotion target `{ "os": "any", "arch": "any" }`.
Consumers send their concrete native target. Half-wildcards are invalid. One
`artifactId` promotion serves its exact target or `any/any`; object keys always
bind digest & filename. Artifact IDs use lowercase slug syntax
`^[a-z0-9]+(?:-[a-z0-9]+)*$` with a 128-byte limit. A pointer explicitly names
its promotion slot; resolution never substitutes a different pointer. Legacy
manifests omit `artifactId` & retain their original signed JSON.

`distribution.bucket` names the real bucket and each lane admits two: `private-r2`
accepts `rightsites-updates` or `rightapps-updates`, `public-r2` accepts
`rightsites-downloads` or `rightapps-downloads`, and `bundled` takes none. Any
other bucket, a lane naming the other lane's bucket, or a null R2 bucket is
`InvalidManifest`. Additive from 0.5.1 (#903): the legacy `rightapps-*` names
still verify, so existing signed manifests are unaffected, but a client older
than 0.5.1 refuses a manifest that names a `rightsites-*` bucket.

Enable with `features = ["rightapps"]`.

JS interoperability fixture regeneration (test-only deterministic key):

```sh
node crates/rightkit-models/tests/fixtures/generate-runtime-vectors.mjs
rustright cargo test -p rightkit-models --features rightapps
```

Test-only commands. Run Rust through `rustright cargo` per the workspace's `docs/rules/rightkit.md`.
