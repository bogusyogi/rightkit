# Changelog

## 0.6.7

- Removed: `rightkit-legal rust-licenses`. The command only called RightKit's deleted Node release tool; it now names its replacement, `right-package notices`.

## 0.6.6

- Company facts name Rotten Hand LLC, doing business as Orthic Labs, at 169 Madison Ave STE 15182; new `paymentsTakenBy` fact (Damned Ventures LLC) prints in paid apps' commerce texts, and `paid: false` (also a `legalPoliciesModule` option, default paid) renders no refund policy or commerce text. Policy digests change.
- Legal, privacy and security contact is `hello@orthiclabs.com`, the support address.

## 0.6.5

- The gate contract refuses a manifest document whose role it neither lists nor is told to leave out (`unlistedRoles`, default `third_party_notices`).
- `./tooling`: `runManifestSnapshot` (an app's snapshot check/apply command), `suiteNoticeProvenance` (the suite notice's provenance rules) and `planLegalGateContract` / `assertLegalGateContract`. Moved from an app; additive. Written, not compiled.
- `./tooling`: `legalPoliciesModule`, a bundler plugin that serves the default policies and checks the committed receipt. Moved from an app; additive. Written, not compiled.
- `rightkit-legal contract [--check]`, `planLegalAcceptanceContract`, `syncLegalAcceptanceContract` and `assertLegalAcceptanceContract`: the legal acceptance contract is generated from the manifest, and drift fails the check.
- Fixed (rightkit#972): the package no longer declares `@rightkit/release` as an optional peer, so a root devDependency on the release tool no longer enters an app's production install through `@rightkit/legal`. `rightkit-legal rust-licenses` is unchanged: it resolves the app's own `@rightkit/release` when it runs, and says to install it when it is absent.

## 0.6.4

- Add manifest-driven tooling (`./tooling`): `planManifestSnapshot`, `applyManifestSnapshot`, `manifestSnapshotChanges`, `syncLegalGateContract`, `syncNoticeProvenance`, `assertNoticeProvenance`. They keep an existing manifest's key order and report drift against the masters.

## 0.6.3 (unpublished staging)

- **Fixed: `@rightkit/legal` 0.6.2 refused `@rightkit/release` 0.6.x.** Its `@rightkit/release` range stopped at `^0.5.0`, so an app on release 0.6.0 (registry-checked RightKit pins at build admission) could not keep legal 0.6.2 (Pulse TestFlight, rightkit#918). The range is now `^0.4.1 || ^0.5.0 || ^0.6.0`; no code change.

## 0.6.2 — 2026-10-23

Additive (PK10-2, PK10-4). Manifest, receipt and digest behaviour is unchanged; compatible additions take the next patch (R5).

- Add `acceptanceDeclaration(manifest)` and `LegalAcceptanceDeclaration` (root and `/browser` entries): the manifest identity and document set a renderer declares to a native receipt service, with no `acceptedAt` and no eligibility. The native side stamps its own time. `@rightkit/onboarding` `LegalReceiptPort.create` takes a document shape that matches `acceptanceDeclaration(manifest).documents`, but onboarding source does not import this helper yet. `createAcceptanceReceipt` is unchanged and records the same document set.
- `rightkit-legal rust-licenses` is no longer BLOCKED. It delegates to `right-release license-notices cargo` (`cargo-license-notices.mjs` in `@rightkit/release`, cargo-about through the managed cargo client) found in the app's installed `@rightkit/release`, or at `--right-release FILE`. New options: `--config`, `--output`, `--check`. The route's exit status is returned unchanged; a missing `@rightkit/release` is reported by name. No licence data or cargo logic is added to this package. Requires `@rightkit/release` with the `license-notices cargo` route (PK17-5). The published `@rightkit/release` 0.4.0 has only `license-notices npm`, so this command fails until `@rightkit/release` 0.4.1 is published.
- `@rightkit/release` `^0.4.1` is declared as an optional peer dependency. `rust-licenses` resolves it from the app's own `node_modules` at runtime (`bin/rust-licenses.mjs:23`), so the app installs it; a regular dependency would not be resolvable from the app root under pnpm.
- README: the tooling section no longer says "(unreleased)". `rust-licenses` was already in 0.6.0 and 0.6.1 as a BLOCKED stub; this release replaces the stub.

## 0.6.1 (2026-10-19)

- Repairs legal snapshot and policy handling.

## 0.6.0 (2026-10-17)

Legal snapshot and npm license notice tooling (Orthic-Labs/rightkit#472; source side of #673).

- Add `@rightkit/legal/tooling` (Node-only; not in the root or browser entries): `syncLegalSnapshot`, `assertFinalLegalSnapshot`, `generateNpmLicenseAppendix` and typed `LegalSnapshotConfig`.
- Ship `legal-snapshot` (sync, or `--final` read-only release check) and `generate-npm-license-appendix` bins. Sync copies masters, renders notices and writes the hash-bound manifest and gate contract; `--final` checks committed content without masters.
- Npm notices cover production packages only, exclude `@rightkit/*`, read every distinct installed instance, escape HTML and record the lockfile SHA-256. Packages without a packaged license file get a labeled MIT/ISC standard-text fallback; other missing texts fail.
- `refundPolicy` defaults to the suite 14-day window (`SUITE_REFUND_POLICY`, Adrian's decision 2026-10-17 06:20) and stays overridable per app with `{ kind: "window", days }` or `{ kind: "none", trialDays? }`. The "required per-app" note is removed.
- Export `effectiveRefundPolicy`; `renderDefaultPolicy` no longer throws when `refundPolicy` is omitted.
- Snapshot & npm tooling resolves real paths: writes and reads are refused when the resolved target lies outside its declared root, including through a symlinked ancestor. Source masters are contained in `sourceRoot`, which may sit outside the app root.
- Add `rightkit-legal` bin: `npm-licenses` delegates to `generateNpmLicenseAppendix`; `rust-licenses` was BLOCKED (no licence-metadata source decided; unblocked in 0.6.2).
- Add Node unit and CLI integration tests (`pnpm run test:tooling`); `pnpm test` runs them after the Vitest suite.
- Package version stays 0.5.0; the publish step sets the version.

## 0.5.0 — 2026-10-17

Additive (Orthic-Labs/rightkit#281). Existing manifests, receipts and digests are unchanged.

- `profile?: "proprietary" | "oss"` on `LegalManifest`. `oss` (free or open-source apps) requires only `privacy_notice` and `third_party_notices`; the four agreement roles are optional and still validated when present. Omitted means `proprietary`, which still requires all six roles.
- New browser-safe entry `@rightkit/legal/browser`: the manifest, receipt and `needsLegalAcceptance` API without `node:crypto`, plus `sha256HexAsync` and `materialAcceptanceDigestAsync` on WebCrypto. Output equals `sha256Hex` and `materialAcceptanceDigest` on the Node entry.
- Internal: the pure logic moved to `core.ts`; the root entry re-exports it and keeps the synchronous Node hashing. The default policy renderers stay on the Node entry.
- The 0.4.x and `@rightkit/legal-ui` 0.3.0 publish requested in #281 is a release step, not part of this commit.

## 0.4.1 — 2026-10-17

- `supportEmail` now has a suite default, `hello@orthiclabs.com`, and is an optional per-app override (#266, decision D1).
- The default privacy text states the product is not directed to anyone under the minimum age (18) (#266, decision D2). Rendered privacy text changes, which does not move the material digest.

## 0.4.0 — 2026-10-17

Additive (Orthic-Labs/rightkit#266). Manifest, receipt and digest behaviour is unchanged.

- `RIGHT_SUITE_COMPANY_FACTS` (frozen) and `CompanyFacts`: legal entity, address, contact email, governing law, venue and minimum age 18, each cited to its source file in code comments. `supportEmail` was required in 0.4.0 (see 0.4.1).
- `RefundPolicy`: required per-app field, either `{ kind: "window", days }` or `{ kind: "none", trialDays? }` ("no refunds except where the law requires"). Refunds are not a suite default.
- `renderDefaultPolicy` / `renderDefaultPolicies`: default EULA, privacy (data statement "data we receive: update checks only"), refund and terms texts rendered from the facts, with per-app `facts`, `dataStatement`, `append` and `replace` overrides.
- `defaultPolicyDescriptors`: `LegalDocumentDescriptor`s hash-bound to the rendered text (eula -> eula, terms -> license, refund -> product_schedule, privacy -> privacy_notice), so a facts change moves `materialAcceptanceDigest`.
