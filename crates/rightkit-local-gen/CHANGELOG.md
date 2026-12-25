# Changelog

## 0.1.5
- Security (not compiled): whether a URL is loopback (and skips the proxy) is read with `rightkit_http::parse_url_target` (requires `rightkit-http` 0.4.4).

- Fixed, not compiled: `http::Http` calls `127.0.0.1`, `localhost` and `::1` without a proxy. With `HTTP_PROXY` set and no `NO_PROXY`, the local image server never became ready.
- `machine::report` says `"state": "unknown"` with the `error` when the machine lock cannot be checked, instead of `"free"`.

## 0.1.4

- Publish the dependency requirements main already declares: `rightkit-fs` 0.5.0, where the published 0.1.3 requires 0.4.9. The 0.1.3 manifest on crates.io stays as published; this version carries the new requirements.

## 0.1.3

- Added `roots::configure_process_defaults(ProcessDefaults { known_workspace, workspace_folder_name })`: set once at startup, it changes what `EnvValues::from_process()` uses besides the environment, for every caller in the process (`service_host::Host`, `rightkit-media-gen`'s local image provider, `rightkit-media-pipeline`, `rightkit-media-gen-models`). Without a call the defaults stay no known workspace and `<home>/RightKit`. A host that shipped another default workspace (`<home>/<App>`, or a fixed workspace folder) passes it here and keeps its users' folders.


## 0.1.2

- `profiles::CATALOGUE_JSON` is public: the bundled profile catalogue as shipped. `rightkit-media-gen-models` reads it instead of keeping a copy (`rightkit-remote-compute` 0.1.0 shipped one as `data/local-image-profiles.json`). Additive. Taken on the recommended option of the 2026-11-11 shape review, pending the owner's confirmation (docs/audits/2026-11-11-shape-matrix/reports/genright-redraw.md).

## 0.1.1 (unpublished)

- Unit tests and debug-assertion switches removed (Adrian, 2026-11-03: end-to-end tests only; no debug assertions). Release behaviour unchanged.

## 0.1.0 (unreleased)

- First RightKit release, moved from `genright-local-image` (genright).
- `service_host`: the `local_image.*` named commands over one lazily started `LocalImageService` per host (`Host::dispatch`, `Host::warm`, `Host::shutdown`), with `HostError` codes taken from the service's `snake_case:` message prefix. Moved from `genright-engine` `local_image_service.rs`.
- `probe`: the debug-build-only machine-lock probe (`<engine> local-model acquire|status|identity|sleep|spawn-orphan|tied-owner|memory-launch`), now taking the data folder from the caller. Moved from `genright-engine` `probe.rs`.
