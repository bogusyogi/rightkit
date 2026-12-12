# Integration and migration handoff

For the agents who can read the real RightKit and application repositories.
This pack is a reference design. It was written without seeing those
repositories and claims nothing about them. Your first job is the comparison,
not the replacement.

## 1. Compare before changing anything

For each file of the existing `@rightkit/release` and each script an
application runs to build or release, put it in one row of this table:

| It does | Verdict |
|---|---|
| Something the gate does: Class A scans or their cache, a row or pass cache, a snapshot or its lock, a queue or hold, request windows, job counts, broker calls, cargo wrappers, receipts and their verification, release admission by receipt, exception or grant ledgers, sealed or trusted gate folders, hooks that build | **Delete**, after the application passes through the gate without it |
| Chooses between gates or routes stages (`go-door`, `legacy-main`, `SWITCHED_STAGES`) | **Delete** with the old gate |
| Something this design's `rightkit` does: generating step lists, toolchain files or workflows; the three commands; staging sidecars; collecting artifacts; publication | **Replace**, once the replacement has produced the same outputs for that application |
| A check that compiles nothing and reads only the commit (recipe hash, lockfile closure, version pin conflicts, `preflight.mjs`) | **Retain as a Class A check**: either a `checks` entry in `rightkit.json`, or, if every application needs it, a proposal for `gate-standard` |
| Exact-archive checks in publication | **Retain** (X: R4) until `release`'s verify-before and read-back-after are shown to cover them on a real release; then delete |
| Platform signing: identities, notarization, Authenticode, updater signatures | **Retain**, move behind the sealed signer's machine configuration |
| Product concerns this design does not cover: legal manifests, QA journeys, brand generation, ownership sets, dependency freshness | **Retain, untouched**. They are not build integration. Where they are deterministic, run them as Class A `checks` |
| Anything you cannot place | Stop and report the row. Do not decide quietly |

Then diff behaviour, not code: for one application, generate with `rightkit sync`
and compare with its current `gate.json` and workflow, line by line. Every
difference is either a rule this design applies (write it down) or something
the application needs that the design lacks (report it; do not add a special
case to the generator: G14).

## 2. What the real repositories will show that this pack could not see

- Tauri: the real feature the bundler passes, signing inside the bundler, updater artifacts, NSIS and DMG options. Expect `package.bundle` and the signer recipes to need real work.
- Applications whose Cargo root is only in `src-tauri` (`"manifest": "src-tauri/Cargo.toml"`), or with several lock files.
- Checks that need the network (advisories). They are not deterministic on the commit; key them on the lock and the day in a check of their own, or keep them out of Class A.
- HeardRight's locally patched Tauri dependency (X: section 9) against P3.

## 3. RustRight changes

`docs/RUSTRIGHT-CHANGES.md`. RR-1 is the only one to ask for now. It is six
lines and goes through RustRight's own rule: a failing test first, then a
mutation.

## 4. Order of work

One fix list per phase, one qualification, both machines together (the archive's
causes C2 and C5; `CROSS-REPO.md` section 15).

| Phase | Do | Done when |
|---|---|---|
| M0 | Put `rightkit/` and `apps/` into the RightKit repository. Set the three unset pins (`NOT-VERIFIED.md` 15 to 17). Give RightKit its own `rightkit.json` (`kind: go`). | `go test ./...` green; the real-gate test green on Linux |
| M1 | Run the real-gate test on Windows and macOS runners and on the Dell and the Mac in a trial `GATE_HOME`. Fix what Windows shows (E1). | green on all four |
| M2 | Comparison table of section 1 for RightKit and for HeardRight. One list of differences. | the list, reviewed |
| M3 | HeardRight on a commit of its own: `rightkit.json`, `rightkit sync`. In a trial home with the floor pinned: cold, repeat, documents-only, leaf edit, frontend edit, package, on both machines. Record `--json` output. | the scenarios of `VERIFICATION.md` section 3 pass; `unexpected_rebuilds` explained |
| M4 | RR-1 in RustRight. First real signed release of HeardRight through `rightkit release`, beside the old path; compare the published bytes. | same bytes; old path's checks all covered or listed |
| M5 | Public path on one public repository: `rightkit ci`, the workflow on GitHub, the status, then `rightkit release` reading the run. Only then remove that repository's push triggers (the owner: "that has to be implemented first"). | one dispatch, none on repeat, release refused while the run is in progress |
| M6 | Every other application, one at a time, the M3 checks each. Commits are prepared; nothing is pinned yet. | every application in the suite has a commit that passes in the trial home |
| M7 | The switch, per machine, in one sitting: install gate, gate-standard, rightkit; pin the live floor; land the prepared commits. | `rightkit doctor` clean; `rightkit compile` passes for each |
| M8 | Delete what section 1 marked delete, one application's leftovers at a time. A phase is finished only when the old code is gone (owner, 17 Nov). | nothing in the suite calls the old door |

Until M7 the live floor is not pinned: a pinned floor refuses every list that
does not name the standard check, and an unpinned one refuses every list that
does (`config.go` `applyFloor`). The trial home is how applications are fitted
ahead of the switch without a flag day spread over weeks.

## 5. Updating RightKit across the suite afterwards

1. One RightKit release (batched changes, never one fix per release).
2. Its tests, including the references against the pinned `gate-standard` and the real-gate test, on three systems.
3. Install on both machines in one sitting; new floor pin.
4. In each repository: `rightkit sync`. If it writes nothing, nothing to commit. Otherwise commit what it wrote.
5. Applications not yet synced fail Class A with `RK2` and a one-line fix, in seconds, without compiling.

## 6. Rollback

RightKit and the floor pin are files. Keep the previous `rightkit` beside the
new one; rollback is the previous file and the previous `floor.json`. Generated
files are in git; revert the sync commit. There is no state to migrate.
