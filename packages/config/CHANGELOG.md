# Changelog

## Unreleased

- `settings-manifest`: `transcriptArchive` is a protected remote tools key.
- Additive, moved from an app (bogusyogi/prana#774): `@rightkit/config/native-catalog` writes the rows of a native program's string table from an Xcode string catalog and the program's own strings, with the merge checks and a `check` mode. Not run.
- `settings-manifest`: `ownerKeys: "remote-gateway"` checks a manifest against the remote tools' owner-only list, shipped as a generated file, so a host need not keep its own copy. Additive. Not run.
- `@rightkit/config/settings-manifest`: `hubSwift` writes the manifest as a Swift `SettingsSpec` (defaults, choices, number ranges) for a settings screen; `hubSwiftFile` is exported.

## 0.1.2
- `@rightkit/config/vite`: `themeBootAsset({ source, urlPath? })` serves a pre-paint theme script in dev and emits it as a build asset (default `/theme-boot.js`); the app passes its own script, so this package holds no theme. `dropBuildFolder({ folder })` deletes a folder from the build output after the bundle is written (a QA-only folder, so a release carries none). Both are exported from the package root too. Moved from an app's `vite.config.ts`; no new dependency (the `Plugin` type comes from the existing optional `vite` peer).

- `@rightkit/config/vite`: `katexWoff2Only` (ships only KaTeX's woff2 fonts) and `nodeStreamAlias` (a browser stand-in for Node's `stream`).
- `@rightkit/config/settings-manifest`: `generateSettings` turns one TOML settings manifest into Swift defaults, a name list, Rust constants, a TypeScript table and a docs table, and checks owner-only keys against the Rust protected lists. The host passes every path and its wording. Moved from an app.

## 0.1.1 (unpublished)

- **`rightkitQaDefine()` and the one web QA define (rightkit#1480).** `@rightkit/config/vite` exports `rightkitQaDefine(env?)`, returning `{ __RIGHTKIT_QA__: "true" | "false" }` from `RIGHTKIT_BUILD_MODE === "dev"` (the variable `right-release dev` sets for every command it runs), and `rightkitViteConfig` now includes it as `define`, so an app writes nothing. Written from code, not run.
- `rust/deny.toml` and `rust/audit.toml` document the optional per-app platform scope (`[graph] targets`, `[target] os`) for apps that ship only some targets (CutRight: macOS and Windows).

## 0.1.0

- First release: Vite base config, flat ESLint preset, tsconfig presets and Rust toolchain/deny/audit/rustfmt/about templates.
