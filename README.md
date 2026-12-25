# RightKit

RightKit is the shared library for Right Suite apps. It ships three things:

- Rust crates under [`crates/`](crates). The public ones are published to crates.io as `rightkit-*`.
- npm packages under [`packages/`](packages). The public ones are published as `@rightkit/*`. [INDEX.md](INDEX.md) marks the crates and packages that are not yet published.
- The Swift package [`RightKitSwift`](swift/RightKitSwift/README.md), consumed by git URL and exact tag.

Apps use the published packages, not this checkout. npm packages are installed by name at an exact version, crates are pinned as `=x.y.z`, and the Swift package by exact tag.

Current versions and the full crate and package inventory are in [INDEX.md](INDEX.md). It is generated; do not edit it by hand. The table below covers only part of that inventory.

Which package is in which app, and how far each app has ported, is in [docs/PORT-MATRIX.md](docs/PORT-MATRIX.md) (generated with INDEX.md; the same data as a filterable page is [docs/port-matrix.html](docs/port-matrix.html)).

| Package | Runtime | Responsibility |
|---|---|---|
| [`@rightkit/ci`](packages/ci) | Node CLI | Public-repository GitHub Actions workflow templates and visibility gate (`right-git`) |
| [`@rightkit/issues-tracker`](packages/issues-tracker) | Node CLI | Per-repository `issues.html` tracker generated from GitHub issues (`right-issues`) |
| [`@rightkit/legal`](packages/legal) | TypeScript | Legal manifest schema 2, assent receipt, and release-contract primitives |
| [`@rightkit/legal-ui`](packages/legal-ui) | TypeScript + React | Shared desktop legal acceptance gate |
| [`@rightkit/license`](packages/license) | TypeScript | Native licence invoke client and display views |
| [`@rightkit/logs`](packages/logs) + [`rightkit-logs`](crates/rightkit-logs) | TypeScript, Rust | Local JSONL logging and privacy-safe diagnostics bundles |
| [`@rightkit/media-ui`](packages/media-ui) + [`rightkit-playback`](crates/rightkit-playback) | TypeScript + React, Rust | Brand-neutral media player, image viewer/editor, and FFmpeg playback-compat core |
| [`@rightkit/platform-ui`](packages/platform-ui) | TypeScript + React | Platform detection, shortcut rendering, capabilities, and headless window controls |
| [`@rightkit/pdf-ui`](packages/pdf-ui) + [`@rightkit/doc-render`](packages/doc-render) + [`rightkit-pdf`](crates/rightkit-pdf) | TypeScript + React, Rust | Read-only PDF viewer; PDF inspect, compose and merge/extract in Rust; sanitized Markdown/HTML rendering |
| [`@rightkit/theme`](packages/theme), [`@rightkit/settings-ui`](packages/settings-ui) & [`@rightkit/onboarding`](packages/onboarding) | TypeScript + React | Theme tokens, settings sections & legal-first onboarding |
| [`@rightkit/qa`](packages/qa) | TypeScript (Node) | Shared QA evidence, ownership, browser helpers, and release-backdoor guards |
| [`@rightkit/release`](packages/release) | Node CLI | Native-host signed release, hardening, explicit GitHub/R2 distribution, and add-on adoption |
| [`@rightkit/tauri`](packages/tauri) | TypeScript | Typed renderer adapters for shared device, log and diagnostics commands, the app command registry, native fetch and file dialogs |
| [`@rightkit/app-update`](packages/app-update) | TypeScript | Runtime update policy helper |
| [`RightKitSwift`](swift/RightKitSwift) | Swift package | Apple-platform license, diagnostics, artifacts, purchases, sync, store, speech, and UI primitives (87 library products on `main`; the latest tag, 0.12.0, has 45) |
| [`ax`](ax) | Go module + command | Agent-experience gates over a product's plugin, MCP server and command line: static, conformance, behavioural, adversarial, one scorecard (`right-ax`) |
| [`plugin-install`](plugin-install) | Go module + command | Registers a product's agent plugin with each harness, reads it back, removes the product's earlier registrations (`right-plugin`); [contract](docs/PLUGIN-INSTALL.md) |
| [`rundb`](rundb) | Go module | The run record that Gate and Legion share: event record, redaction, journal, cursor reader, and one SQLite database with snapshots and restore; [contract](docs/RUNDB.md) |

This repository (`bogusyogi/rightkit`) is the only source home for shared RightKit crates, npm packages, and the Swift package. Apps consume the published crates and npm packages, and the Swift package by exact tag. Consumers must not depend on this checkout, a sibling path, or a Git URL for crates or npm packages.

## Versions and lifecycle

Each shared version moves through four states: implemented, staged, published, adopted.

### Lifecycle: implemented, staged, published, adopted

Every shared RightKit version moves through four states, in this order. Paths below
are relative to the repository root. The record for the last three states is
`packages/release/rightkit-versions.json`.

| State | Meaning | Recorded in | Changed by |
|---|---|---|---|
| implemented | Source at this version in the tree. Not on any registry. | `version` in `crates/*/Cargo.toml` or `packages/*/package.json`; `swift/RightKitSwift/VERSION` | Source edit |
| staged | The next version the workspace intends to release. May be unpublished. Release checks accept an app pin at this version; pin drift is measured against `registry.*`, not against it. | `stagedCargo`, `stagedNpm`, `stagedSwift` | `node packages/release/rightkit-sync.mjs stage <npm\|cargo> <name> <version>`, which refuses a version below the current one |
| published | A registry serves the version. | `registry.cargo` and `registry.npm`, verified by `rightkit-sync.mjs`. Swift has no registry: the `swift` section records the tag after `right-release publish swift` pushes it. | `rightkit-sync.mjs` after a registry check, or `node scripts/ci/publish.mjs ledger` for a `publish.yml` receipt; the `swift` section by hand. |
| adopted | An app pins the version. | Top-level `cargo`, `npm` and `swift` (the adopted pins). Consumer manifests: `Cargo.toml` `=x.y.z`, `package.json`, `Package.swift` `exact:`. | Each app, by hand. No command bumps app pins. |

Rules:

- Staging adds the staged version to the pins release checks accept; it removes none.
- When a registry serves a version newer than the staged one, `rightkit-sync.mjs`
  raises the staged entry to it. After publication, staged equals published until a
  newer version is staged.
- A version replaced in a registry stays in `legacyCargo` or `legacyNpm`, so apps
  pinned to it still validate.
- Once every app has moved, set the top-level pin to the new version by hand. The
  staged entry may then be deleted. Sync does not re-add it unless the registry serves
  a newer version.
- Swift pins are always exact tags. There is no range or registry resolution.

## Builds, CI and publishing

Builds and tests run through the shared gate, [RustRight](https://github.com/bogusyogi/rustright) (`gate`), either on local machines or in the manual CI workflow [`.github/workflows/ci.yml`](.github/workflows/ci.yml). That workflow starts only when it is dispatched by hand, so pushes and pull requests do not run it. Publishing is run locally by default. See [docs/CI.md](docs/CI.md).

## @rightkit/license

The one licence client for every Right Suite app. Since 0.3.0 native code (the `rightkit-license` crate, through the host's Tauri commands) owns credentials, lifecycle, clocks, persistence and authorization; the renderer gets validated display views over `invoke` and `listen`. The renderer no longer stores licences or calls the licence server, so the old `storage`, `deviceId`, `fetchImpl` and HTTP-plugin wiring is gone.

The current API, with examples (`createLicenseClient({ invoke, listen })`, `createAccountClient`, `createProBridgeClient`, the lifecycle monitor, `createAppLicense`, `createAppAccountSession` and the access helpers), is in [packages/license/README.md](packages/license/README.md). The access helpers are UI hints that fail closed while busy or unresolved; native code must authorize protected operations.

> **Enforcement.** Rust verifies the server-signed entitlement token and enforces it; the renderer only displays the result. The design (server signs, Rust verifies and enforces, JS displays) and its limits are in **[ARCHITECTURE.md](ARCHITECTURE.md)**.

### Install

```bash
pnpm add --save-exact "@rightkit/license@<version>"  # current version: see INDEX.md
```

Do not install this SDK from `git+https://github.com/bogusyogi/rightkit.git` or a Git tag. App repos depend on an exact registry package version in `package.json`. Lockfiles pin the resolved package integrity.

Native enforcement is supplied only by the separately published `rightkit-license` crate on crates.io. Tauri apps pin an exact `=x.y.z` registry version recorded in `packages/release/rightkit-versions.json`; Git, path, sibling-checkout, and vendored-copy dependencies are forbidden.

In `packages/release/rightkit-versions.json`, the top-level `cargo` entries are the adopted pins. Release checks accept an exact pin that is in `cargo`, `stagedCargo` or `legacyCargo`. `stagedCargo` holds the next version, and `registry.cargo` holds what crates.io serves. See the lifecycle section above.

---

## Licence

Licensed under MIT OR Apache-2.0 ([LICENSE-MIT](LICENSE-MIT), [LICENSE-APACHE](LICENSE-APACHE)), unless a package's manifest says otherwise; `@rightkit/blender-worker` is GPL-3.0-or-later.

## Repository truth docs
- [Product overview](docs/product.md) — what this is and does (generated, code-grounded)
- [Architecture](docs/architecture.md) — components, flows, interfaces (generated, code-grounded)
<!-- cortex:docs:end -->
