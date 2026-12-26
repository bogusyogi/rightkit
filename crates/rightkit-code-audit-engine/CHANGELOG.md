# Changelog

## 0.2.2

- Fixed, not compiled: a waiver expiry must be an RFC 3339 UTC second; evidence and policy expiry with another UTC offset is refused instead of read hours off; an evidence path outside its root is an error; an obligation called inapplicable without host proof no longer leaves a run complete.
- **Fixed** (not compiled): a variant ledger with entries and no `matched` count is refused; it closed the gap as if everything matched had been examined.

- **Fixed** (not compiled): tracked source in folders named `target`, `node_modules`, `.audit` or `.legion-cache` is inventoried; it was dropped by name.

- **Fixed** (not compiled): the accessibility check no longer crashes on a letter of several bytes, and a `border:` rule no longer counts as giving a focus frame back.

- **Security** (not compiled): excerpts mask every secret name-value pair of a line, not only the first, and a quoted value whatever signs it holds.

- Requires `rightkit-agents` 0.4.0.

## 0.2.1

- The JavaScript provider accepts pnpm 12.29.0 (GATE-CONTRACT GC-T26, rightkit#2239). pnpm 12 ships its executable as same-version `@pnpm/exe.<target>` optional dependencies and places that binary in the pnpm package on install; the closure check now allows those optional dependencies only when the package's `pnpm` entry is the native binary (Mach-O, ELF or PE), so the snapshot of the pnpm package still holds the bytes that run. The pinned run protocol moves from pnpm 11.24.0 to 12.29.0, measured to write `$ <script>` to stderr and the program's output to stdout.

## 0.2.0

- Requires `rightkit-agents` 0.3.0 (dependency requirement raised; no API change here).
- Documentation fixes the doc build refused under `-D warnings`: two intra-doc links to items that are private or no longer exist are plain code, and an `adjudicated:<candidateId>` placeholder no longer reads as an unclosed HTML tag (Mac release compile 2026-11-07).
- Unit tests and debug-assertion switches removed (Adrian, 2026-11-03: end-to-end tests only; no debug assertions). Release behaviour unchanged.
- The package no longer ships `src/native_providers/security/history_qualification_record.rs`, the emitter of a qualification record for a history test module (`history_qualification_tests`) that does not exist here; no `mod` declared the file. No public item, feature or behaviour changes; the compiled library is unchanged.

## 0.1.0 (unreleased)

- First RightKit release, moved from `legion-audit` (engine).
