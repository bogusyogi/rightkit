# RightKit ownership approvals

> **Retired for exceptions (bogusyogi/rightkit#262).** Ownership exceptions are plain entries in `.rightkit/ownership-exceptions.json`, reviewed through git; signing, drafts and `verifyException` no longer exist. See `OWNERSHIP-ENFORCEMENT.md`. The text below is historical, except the protected trust and key-log sections.

Ownership exception signatures are verified by `crates/rightkit-ownership` (`src/approval.rs`). A signed record binds repository identity, ownership catalog digest, fingerprint, exact repository-relative paths, hashes of each baseline occurrence, reason, owner, expiry, request ID, and a verified HTTPS tracking reference. The verifier rejects unsigned records, wildcards, changed inputs, expired records, revoked keys, and host keys outside protected enrollment.

## Trust and rollout

Trust is read only from `C:\ProgramData\Orthic Labs\RightKit\ownership\trust.json` on Windows or `/Library/Application Support/Orthic Labs/RightKit/ownership/trust.json` on macOS. Windows audits each trust-path ACL, owner, broad write permissions, reparse points, and refuses elevated verifier processes. macOS checks the trust file & each parent for root ownership, write permissions, ACL grants, and symlinks. A failed protection check blocks trust loading. Repository files and environment overrides cannot provide trust.

Both distinct host keys must be enrolled before any exception verifies. Missing enrollment is reported as pending and grants no authority. Trust also carries revoked key IDs, a protected repository registry (`repositories` entries with canonical identity, exact roots, and `public`/`private` visibility), externally verified tracking evidence, and monotonic `minimumScannerVersion` and `minimumCatalogVersion` floors. Never seed example keys or infer enrollment from a machine name.

Protected provenance uses `provenance` entries with canonical repository identity, exact paths, a content digest, `third-party` or `generated` kind, and request ID. `verifyProtectedProvenance` requires every path's bytes and an exact protected entry match; names such as `vendor` or `generated` alone confer no exclusion.
