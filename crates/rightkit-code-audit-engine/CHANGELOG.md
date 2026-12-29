# Changelog

## 0.2.4

- Moved the security scanner and attack path modules to `rightkit-code-audit-providers-security`; public paths are unchanged.
- Moved `wf_port`, except `wf064::runtime`, to `rightkit-code-audit-review-runtime`; the public path is unchanged.
- Split every source file over 2,500 lines into submodules and moved large inline modules to their own files. Grouped integration tests into three test binaries. No public API or behavior change.

## 0.2.3

- Fixed `SourceCache` to track live per-lease entries in memory instead of writing per-object `.pinned` metadata on disk, and to clear any stale `.pinned` file on writable open under the exclusive writer lease so crashed audits never leave permanent cache reservations or trigger quadratic `.pinned` rewrites.

## 0.2.2
- **Fixed**: the host's record of known findings is written with retries on Windows. A write refused for a moment left no record, and a findings store deleted later went unnoticed. Private folders two runs create at the same moment are opened again instead of leaving a gap.
- Changed (not compiled): on Windows the refusal says issuer enrollment is not available there; authenticated artifact evidence is still refused, fail-closed.
- **Fixed** (not compiled): an imported evidence record or obligation evidence read from JSON never reports `authenticated: true`; only the importer's verification sets it. Not compiled.
- **Fixed** (not compiled): an out-of-scope `--out` path with `..` parts after a folder name is refused. Not compiled.
- **Fixed** (not compiled): candidates with numeric ids are no longer merged into one. Not compiled.
- **Fixed** (not compiled): the runtime pass no longer raises a wide-rerender flag when keystrokes are 0, and an entry whose typing pass measured nothing counts as untested. Not compiled.

- Fixed, not compiled: a waiver expiry must be an RFC 3339 UTC second; evidence and policy expiry with another UTC offset is refused instead of read hours off; an evidence path outside its root is an error; an obligation called inapplicable without host proof no longer leaves a run complete.
- **Fixed** (not compiled): a variant ledger with entries and no `matched` count is refused; it closed the gap as if everything matched had been examined.

- **Fixed** (not compiled): tracked source in folders named `target`, `node_modules`, `.audit` or `.legion-cache` is inventoried; it was dropped by name.

- **Fixed** (not compiled): the accessibility check no longer crashes on a letter of several bytes, and a `border:` rule no longer counts as giving a focus frame back.

- **Security** (not compiled): excerpts mask every secret name-value pair of a line, not only the first, and a quoted value whatever signs it holds.

- **Fixed**: an interrupted continuation preparation is replaced on retry instead of refusing the child forever. Not compiled.
- **Fixed**: registry and git URLs in a lock file lose their `user:secret@` userinfo before they reach the inventory. Not compiled.
- **Fixed**: a provider that panics is recorded as that provider's failure at every wave width, and async provider panics are contained too. Not compiled.
- **Fixed**: a fallback retires its primary's failure gaps only once it reached a validated proof state. Not compiled.
- **Fixed**: a shebang line longer than 4 KiB is classed Unknown, and a launcher that runs a script by path is checked by that script's shebang. Not compiled.
- **Fixed**: concurrent gates hold one lock across the host ledger read, compare and write. Not compiled.
- **Fixed**: clearing a finalized run verifies the journal chain and head seal before deleting it. Not compiled.
- **Fixed**: Rust and Xcode evidence agree that `freshUntil` equal to now is stale; a non-RFC 3339 freshness is its own gap. Not compiled.
- **Fixed**: a host receipt marked passed with a non-zero build exit is unmet, and a simulator is supported only when `SUPPORTED_PLATFORMS` does not name the set. Not compiled.
- **Fixed**: an unresolved deployment-target macro and a truncated Periphery report each raise a gap. Not compiled.
- **Fixed**: a symlinked source is never read; it is a gap. Not compiled.
- **Fixed**: an owner violation without capability, package or fingerprint is refused instead of panicking. Not compiled.
- **Fixed**: visual matrices over the cap are unproven, out-of-range viewports are unsupported, and a regression keeps its id when captures move. Not compiled.
- **Fixed**: a disposable-copy test without a policy id uses the same policy id as preparation. Not compiled.
- **Fixed**: tool reports and project files are read with a size bound; a source file with a NUL byte is a gap. Not compiled.
- **Fixed**: coverage budgets no longer overflow for very large run budgets. Not compiled.
- **Fixed**: code after a triple-quoted secret's closing quote stays visible to the lens when a `;`, `,` or closing bracket separates it. Not compiled.
- **Fixed**: an unreadable parent `facts.json` fails a follow-up instead of writing null facts. Not compiled.
- **Fixed**: key material fails closed without OS entropy, and an epoch key directory that cannot be restricted to 0700 is an error. Not compiled.
- **Fixed**: an ingested anchor's truncated paths are not credited as examined, and a `reviewAxis` outside `spec`/`standards` is refused. Not compiled.
- Requires `rightkit-agents` 0.4.0.
- A finding hand-marked superseded without a successor record now still blocks the audit gate until resolved or dismissed with authority. Not compiled.
- Budget transactions hash run artifacts through a fixed buffer instead of reading each file whole. Not compiled.
- Apple test result bundles are hashed through a fixed buffer, so large results no longer spike memory. Not compiled.

## 0.2.1

- The JavaScript provider accepts pnpm 12.29.0 (GATE-CONTRACT GC-T26, rightkit#2239). pnpm 12 ships its executable as same-version `@pnpm/exe.<target>` optional dependencies and places that binary in the pnpm package on install; the closure check now allows those optional dependencies only when the package's `pnpm` entry is the native binary (Mach-O, ELF or PE), so the snapshot of the pnpm package still holds the bytes that run. The pinned run protocol moves from pnpm 11.24.0 to 12.29.0, measured to write `$ <script>` to stderr and the program's output to stdout.

## 0.2.0

- Requires `rightkit-agents` 0.3.0 (dependency requirement raised; no API change here).
- Documentation fixes the doc build refused under `-D warnings`: two intra-doc links to items that are private or no longer exist are plain code, and an `adjudicated:<candidateId>` placeholder no longer reads as an unclosed HTML tag (Mac release compile 2026-11-07).
- Unit tests and debug-assertion switches removed (Adrian, 2026-11-03: end-to-end tests only; no debug assertions). Release behaviour unchanged.
- The package no longer ships `src/native_providers/security/history_qualification_record.rs`, the emitter of a qualification record for a history test module (`history_qualification_tests`) that does not exist here; no `mod` declared the file. No public item, feature or behaviour changes; the compiled library is unchanged.

## 0.1.0 (unreleased)

- First RightKit release, moved from `legion-audit` (engine).
