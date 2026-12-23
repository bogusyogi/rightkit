# RightKit

RightKit is the shared library for Right Suite apps. It ships three things:

- Rust crates under [`crates/`](crates). The public ones are published to crates.io as `rightkit-*`.
- npm packages under [`packages/`](packages). The public ones are published as `@rightkit/*`.
- The Swift package [`RightKitSwift`](swift/RightKitSwift/README.md), consumed by git URL and exact tag.

Current versions and the full crate and package inventory are in [INDEX.md](INDEX.md). It is generated; do not edit it by hand. The table below covers only part of that inventory.

Which package is in which app, and how far each app has ported, is in [docs/PORT-MATRIX.md](docs/PORT-MATRIX.md) (generated with INDEX.md; the same data as a filterable page is [docs/port-matrix.html](docs/port-matrix.html)).

| Package | Runtime | Responsibility |
|---|---|---|
| [`@rightkit/ci`](packages/ci) | Node CLI | Public-repository GitHub Actions workflow templates and visibility gate (`right-git`) |
| [`@rightkit/issues-tracker`](packages/issues-tracker) | Node CLI | Per-repository `issues.html` tracker generated from GitHub issues (`right-issues`) |
| [`@rightkit/legal`](packages/legal) | TypeScript | Legal manifest schema 2, assent receipt, and release-contract primitives |
| [`@rightkit/legal-ui`](packages/legal-ui) | TypeScript + React | Shared desktop legal acceptance gate |
| [`@rightkit/license`](packages/license) | TypeScript | License network, storage, and UX client |
| [`@rightkit/logs`](packages/logs) + [`rightkit-logs`](crates/rightkit-logs) | TypeScript, Rust | Durable local JSONL logging and privacy-safe diagnostics bundles |
| [`@rightkit/media-ui`](packages/media-ui) + [`rightkit-playback`](crates/rightkit-playback) | TypeScript + React, Rust | Brand-neutral media player, image viewer/editor, and FFmpeg playback-compat core |
| [`@rightkit/platform-ui`](packages/platform-ui) | TypeScript + React | Platform detection, shortcut rendering, capabilities, and headless window controls |
| [`@rightkit/pdf-ui`](packages/pdf-ui) + [`@rightkit/doc-render`](packages/doc-render) + [`rightkit-pdf`](crates/rightkit-pdf) | TypeScript + React, Rust | PDF viewing, editing, merge/extract & sanitized Markdown/HTML rendering |
| [`@rightkit/theme`](packages/theme), [`@rightkit/settings-ui`](packages/settings-ui) & [`@rightkit/onboarding`](packages/onboarding) | TypeScript + React | Theme tokens, settings sections & legal-first onboarding |
| [`@rightkit/qa`](packages/qa) | TypeScript (Node) | Shared QA evidence, ownership, browser helpers, and release-backdoor guards |
| [`@rightkit/release`](packages/release) | Node CLI | Native-host signed release, hardening, explicit GitHub/R2 distribution, and add-on adoption |
| [`@rightkit/tauri`](packages/tauri) | TypeScript | Typed Tauri host adapters for license, device, log, and diagnostics commands |
| [`@rightkit/app-update`](packages/app-update) | TypeScript | Runtime update policy helper |
| [`RightKitSwift`](swift/RightKitSwift) | Swift package | Apple-platform license, diagnostics, artifacts, purchases, sync, store, speech, and UI primitives (44 library products at 0.9.8) |
| [`ax`](ax) | Go module + command | Agent-experience gates over a product's plugin, MCP server and command line: static, conformance, behavioural, adversarial, one scorecard (`right-ax`) |
| [`plugin-install`](plugin-install) | Go module + command | Registers a product's agent plugin with each harness, reads it back, removes the product's earlier registrations (`right-plugin`); [contract](docs/PLUGIN-INSTALL.md) |

This repository (`bogusyogi/rightkit`) is the only source home for shared RightKit crates, npm packages, and the Swift package. Apps consume the published crates and npm packages, and the Swift package by exact tag. Consumers must not depend on this checkout, a sibling path, or a Git URL for crates or npm packages; `right-release` checks refuse such dependencies.

## Versions and lifecycle

Each shared version moves through four states: implemented, staged, published, adopted. `docs/RIGHTKIT-SHARED-PACKAGES.md` in the workspace root has a copy of the definition below.

### Lifecycle: implemented, staged, published, adopted

Every shared RightKit version moves through four states, in this order. Paths below
are relative to `rightkit`. The record for the last three states is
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

## Public-repository build boundary

Only Membrane and Legion have an authorized native Windows unsigned-installer
development exception, declared in `.rightkit-local-development.json` & enforced
by managed client, broker & command policy. See `docs/rules/rightkit.md` in workspace root.
The default public policy below still owns signing, publication & qualification.

Public repositories set `"compile": "github-actions-only"` in `.rightgit.json`. Each task receives one binding:

- `local-static-only`: edit or inspect source/docs/config; run only formatting, lint, schema, manifest, workflow-drift, syntax, or doctor checks guaranteed not to compile, test, package, sign, qualify, install, or release.
- `github-build`: compile, link, test, execute built code, package, sign, notarize, staple, qualify, installed-smoke, finalize, or publish. Push source & run generated `right-git` workflow on target-native GitHub runner.

Wrong or missing public manifest policy fails validation. `right-release` also exits `125` outside GitHub Actions in such a repository for build/release/package entrypoints, signing or updater creation, Cargo target resolution, add-on and DMG builds, & Cargo/Swift publication. A local broker, cross-host shell, package-manager wrapper, direct binary, or dry run cannot change task binding. This binding is the current manifest policy, not the target: [docs/GATE-CONTRACT.md](docs/GATE-CONTRACT.md) (locked 2026-10-28) has every app compile locally through the gate with Class A first, and CI qualifies public apps.

RightKit is not such a repository. Its GitHub visibility is public (read 7 December 2026; this line said private until then, finding F14). Whether that visibility changes this binding is for the release owner (bogusyogi/rightkit#2099). Its crate, package, and Swift builds compile locally through the shared gate (Mac and Dell through the RustRight broker, Linux direct; second priority after RustRight); CI qualifies each push and publishes automatically from git ([docs/GATE-CONTRACT.md](docs/GATE-CONTRACT.md)). The npm and crates.io packages stay public. See [docs/CI.md](docs/CI.md).

Fast Rust templates cancel superseded jobs (pull-request runs always; a push to the default branch cancels an older run that only just started or is failing, and waits for one that is nearly done, unless `.rightgit.json` sets `concurrency.mainPushes` to `"queue"` with a recorded `concurrency.reason`, as RightKit's does), check out full history for change-aware gates, build the pinned RustRight gate on the runner & carry its home between runs (the gate builds under `GATE_HOME`, never in the checkout's `target`), name no compiler wrapper (the gate's is the only one; no `sccache`), & save no cache from a failed or stopped job. Keep LTO & `codegen-units=1` out of fast-build policy. Current coverage is RightKit, Legion, Membrane, Citadel, ScreenRight, & static `orthic-labs.github.io`; static repositories add no compile workflow until dynamic work exists. Policy automatically covers future public `Orthic-Labs` repos.

Private repositories use no GitHub Actions. They build, test, package, sign, qualify, & release locally on native hosts through RightKit.

## @rightkit/license

The one licence client for every Right Suite app. Since 0.3.0 native code (the `rightkit-license` crate, through the host's Tauri commands) owns credentials, lifecycle, clocks, persistence and authorization; the renderer gets validated display views over `invoke` and `listen`. The renderer no longer stores licences or calls the licence server, so the old `storage`, `deviceId`, `fetchImpl` and HTTP-plugin wiring is gone.

The current API, with examples (`createLicenseClient({ invoke, listen })`, `createAccountClient`, `createProBridgeClient`, the lifecycle monitor, `createAppLicense`, `createAppAccountSession` and the access helpers), is in [packages/license/README.md](packages/license/README.md). The access helpers are UI hints that fail closed while busy or unresolved; native code must authorize protected operations.

> **Enforcement.** Tamper resistance lives in Rust, verifying the server-signed entitlement token. The design (server signs, Rust verifies and enforces, JS displays) is in **[ARCHITECTURE.md](ARCHITECTURE.md)**.

### Install

```bash
pnpm add --save-exact "@rightkit/license@<version>"  # current version: see INDEX.md
```

Do not install this SDK from `git+https://github.com/bogusyogi/rightkit.git` or a Git tag. App repos depend on an exact registry package version in `package.json`; release checks reject ranges for the `@rightkit/*` packages recorded in `packages/release/rightkit-versions.json`. Lockfiles pin the resolved package integrity.

Native enforcement is supplied only by the separately published `rightkit-license` crate on crates.io. Tauri apps pin an exact `=x.y.z` registry version recorded in `packages/release/rightkit-versions.json`; Git, path, sibling-checkout, and vendored-copy dependencies are forbidden.

In `packages/release/rightkit-versions.json`, the top-level `cargo` entries are the adopted pins. Release checks accept an exact pin that is in `cargo`, `stagedCargo` or `legacyCargo`. `stagedCargo` holds the next version, and `registry.cargo` holds what crates.io serves. See the lifecycle section above.

---

## Repository truth docs
- [Product overview](docs/product.md) — what this is and does (generated, code-grounded)
- [Architecture](docs/architecture.md) — components, flows, interfaces (generated, code-grounded)
<!-- cortex:docs:end -->

## Build broker

The build broker (`rustright cargo|rustc|rustdoc`) is the Rust product RustRight (repo `bogusyogi/rustright`, binary `rustright`; its old `rightkit` alias is retired); see [RustRight](../rustright/README.md). The Node broker packages were removed on 2026-10-09. `packages/build-control-policy` stays here and carries the agent permission hooks.
