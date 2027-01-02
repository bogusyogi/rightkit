# Suite end-to-end testing standard

Use the [suite architecture](design/SUITE-QA-ARCHITECTURE.md) & [journey procedure](RUNNING-JOURNEYS.md). The external tester owns the case, input, observations, expected result & verdict. The product owns product behavior. Its private development entry provides control & isolated state. Never package the entry.

## D1–D6. One route per case

1. Declare each case once in `journeys.toml`. Use stable IDs, supported platforms, a typed surface, tier, class & resource tokens. A group selects leaves. An unavailable case stays visible with its reason.
2. Build the external test program through Gate. Resolve it from the exact commit's stored output. Reject changed programs, duplicate mappings, unsupported selectors & missing inputs before launching.
3. Drive desktop behavior through `right-ctl` & the private `<app>-dev` entry. Require the right app, session, credentials, an isolated test profile with scratch data & live controls before mutation. A copy of real data is used only when a bug or an upgrade depends on it & Adrian asks for that run (orthic OD-54). An unavailable dev entry blocks the case. Never fall back to a shipping binary.
4. Keep compatible headless cases serial within their managed session. Reset & read back the baseline for every leaf. A failure stays failed after recovery. Missing cleanup blocks reuse. Never discard an unresolved recovery journal.
5. Record expected & observed behavior, host, program identity, case ID, status, evidence & cleanup. Check a meaningful negative. Keep secrets, user content & raw test transcripts out of receipts. A skipped, missing or manually declared case cannot pass.
6. QA reports inform the owner. Release approval is independent. Packaging must reject private entry points & QA payloads regardless of QA results.

## Regression ownership

**D7. Each test sits at the lowest layer that can reproduce the bug** (Adrian, 2026-12-23, orthic OD-44; replaces "none by default" of 2026-11-03).

- **Unit: does the rule work?** Parsing, calculations, validation and state transitions, with their edge cases, without launching the app. For an app it is written in Go & asks the built app through a boundary it already has: its private `<app>-dev` entry, command line, API or FFI (Adrian, 2 January 2027: "i asked for go tests, so apps don't need to waste time compiling rust tests"). The case & expected result are in Go; the app's logic is never copied there.
- **Integration: do the pieces agree?** Command payloads between the interface and the backend, real database migrations against temporary databases, and whether a denied or failed operation leaves state unchanged.
- **In-app journey: can someone actually use it?** A handful of critical journeys through the real app: first launch, the core job, close and reopen, verify the result; signed install and upgrade where packaging or OS behavior matters. Input edge cases do not go through the interface.

Run the focused test first on the warm local cache. Add a journey when the bug depends on wiring, packaging, OS behavior or what the user sees. Made-up data is fine at every layer (Adrian, 2026-12-31, orthic OD-54, which overturns real data for journeys); a mock is not. Unit tests alone never prove that a feature works in the app. Reviewers reject tests of mocks or of implementation details, tests asserting call sequences, and golden files with no named behavior. No approval is needed to add a test. `debug_assert!` and `cfg(debug_assertions)` switches are not used for QA or anything else.

**D8. Coverage ownership.** Map every required behavior to an executable test or an explicit gap. Verify each platform separately. Demonstrate that a wrong result fails the ordinary required command for the case ID, then restore the assertion & verify it passes. A historical replay, optional run or inventory count cannot establish enforcement.

**D9. Deleting and restoring tests.** Delete a test only if it protects no distinct behavior, never because a broader test also exercises the feature; the commit names the test and the reason. Tests deleted under the ruling of 2026-11-03 that covered real behavior or a past bug come back where their code still exists; tests of mocks or implementation details do not. No deletion or restoration by count.

## D10–D11. Qualification

The app owner qualifies the private entry on each supported host. Mark unsupported hardware, external accounts & missing prerequisites explicitly. Keep distinct engine, browser, media, native & device checks. A successful build alone establishes no UI result.
