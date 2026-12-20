# RkE2E Third-Party Notices

Build provenance: RkE2E 0.1.0, effective 2026-10-24.
inputs: pnpm-lock.yaml sha256 28feaf933543f53a7aec0b1579d849a7f8bbcebec20f7864c852953cc1699ac6; Cargo.lock sha256 49db9e936c6a132e99c6fbf7a42727088d5e1bd787bbf0e0eacac693b5f80c3c; legal/THIRD_PARTY_NPM_LICENSES.html sha256 60727bb27cf7061f43a43d11c267a2b9bd147e9b2beed93905a1ee5f2aa89701.
generated-by=@rightkit/legal legal-snapshot from legal/NOTICES.template.md

RkE2E includes third-party software that stays under its own licences. This notice does not reduce any permission those licences grant.

## npm packages

The production npm packages bundled into the RkE2E interface, with their licence texts, are in the appendix THIRD_PARTY_NPM_LICENSES.html (sha256 above). RightKit packages (`@rightkit/*`) are Damned Ventures LLC software under the Right Suite licence documents and are not listed there.

## Rust crates

The Rust crates linked into the RkE2E program are exactly those locked by Cargo.lock (sha256 above); each crate's licence is declared in its manifest on crates.io.
