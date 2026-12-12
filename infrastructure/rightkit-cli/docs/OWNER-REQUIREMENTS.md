# Owner requirements

Each requirement, where it comes from, and how this design meets it. Sources:
`D:` is `rustright/qualification-gate/DECISIONS.md`; `S:` is `STANDARD.md`;
`X:` is `CROSS-REPO.md`; `SSOT` is the archive's
`docs/audits/loop-2026-11-10/SSOT.md` (ask numbers from its section 2, decision
numbers from section 3). Where an older decision and a newer ruling disagree,
the newer one is used and the older one is named as superseded.

## The three objectives (D: G13, 9 December 2026)

> The gate is there to reduce compilation time, avoid using compile for finding
> bugs and max parallelisation within limit.

| # | Objective | Owned by | What this design adds |
|---|---|---|---|
| O1 | Least compile time, most reuse, across applications too | The gate: permanent build folder per workspace, registry crates seeded between build folders | Generated settings that make reuse possible: one toolchain, one release profile, the same command shapes, narrow `reads`, no volatile input |
| O2 | No compile spent finding what a check can find | The gate: Class A first | The floor (standard plus generated-file comparison), format, lock and type checks generated into Class A; release preflight before any gate run |
| O3 | Most useful parallelism inside the limit | The gate's broker | Nothing. RightKit sets no job count, no order, no lock. Every workspace is one request; the broker decides |

## Operating requirements

| # | Requirement | Source and newest ruling | Met by | Test |
|---|---|---|---|---|
| R1 | Two build commands in every repository: Class A; Class A plus local compile | D: 10 Dec 16:2x "it's 1 command. Either class A or class A plus compile" | `rightkit check`, `rightkit compile` | door tests; e2e 1 to 6 |
| R2 | A third in public repositories: Class A, compile, CI dispatch | D: same message | `rightkit ci`; refused in a private repository | door tests; e2e 7 |
| R3 | Each command is one gate-controlled invocation; no manual step | D: same; "So the agent cannot fudge class A to do compile" | One `gate run` per command; the door has no flags that skip a stage | `TestCheckIsOneRequest...`, `TestCompileWaits...` |
| R4 | Private repositories build locally or on approved private builders, never public CI | D: third command refuses a private repository; SSOT ask 12 | No workflow and no `ci` key generated for `visibility: private`; the gate refuses again at dispatch | `TestOnlyAPublicRepositoryIsGivenCI` |
| R5 | No CI compile on push, pull request or schedule | D: "no push will create a CI"; S: C1, C2 | The one generated workflow has `workflow_dispatch` only; gate-standard C2 fails any other compiling workflow | same test; `TestDriftIsNamedFileByFile` (a push trigger added by hand) |
| R6 | Class A passes before any compile | SSOT ask 4, D1; gate | Gate. In CI the job's one gate run starts with Class A | e2e 5, 6 |
| R7 | Class A results reused while their inputs are unchanged | gate (`ARCHITECTURE.md`, "What is reused") | Generated checks name narrow `reads`; nothing volatile is generated into a command | e2e 2, 3 |
| R8 | Standard toolchain, profile and build configuration | D: 10 and 11 Dec (1.100.1; Option B release table); S: P1, P2, P5, P6 | `rust-toolchain.toml` generated from policy; profile held by gate-standard | `evidence/standard-check.txt` |
| R9 | No redundant lint, check or compile pass | S: S7; D: "one of them duplicates the other" | No `cargo check` is ever generated; one command per stage; Tauri features aligned across every compile | generator shape test |
| R10 | One-pass lint and compile where qualified | D: 10 Dec 22:50; X: section 4 "Default on for each app fitted" after check A7 | `one_pass` on by default, off per workspace with `"one_pass": false` | `TestAWorkspaceThatLintsInAStepOfItsOwn` |
| R11 | Tests compiled under the gate, run without holding compile capacity | D: G11; SSOT ask 18, D3 | Generated shape: `cargo test --no-run` in `b`, the run in `tests` | e2e 1 (b compiled 2, tests compiled 0) |
| R12 | RustRight owns scheduling, admission, cache reuse | SSOT ask 11, D5 | RightKit has none of the three | `docs/OWNERSHIP.md`; review finding A1 |
| R13 | 80% on the Dell and the Mac, 100% in the cloud | D: 10 Dec 19:56 (narrows D41) | Gate. `--one-shot` is refused without a `GATE_HOME` of the run's own, so the owner's machines always use the resident broker's one budget | `TestOneShotIsGateCIAndNeedsAHomeOfItsOwn` |
| R14 | Live production servers are not build machines | prompt; `BUILD-AND-CI-AUDIT.md` section 1 | Nothing is generated that builds on a deploy target; Go services are built by the gate and shipped as files | by construction |
| R15 | No redundant compiler cache or wrapper | D: 10 Dec 22:50 "One cache: the gate's own"; S: W1 | None generated; gate-standard W1 fails any | generator shape test |
| R16 | An unexpected rebuild is logged against RustRight and does not block | D: 10 Dec 23:05 (supersedes SSOT D15) | Gate. The door shows the note and still exits 0 | `TestCompileWaitsForTheJobsTheGateQueued` |
| R17 | No signing, receipts or approvals in ordinary builds and CI | D: 10 Dec "Signing is out of the build" (supersedes G4, G6, R1 receipts, SSOT D10) | None exist. No key, receipt, nonce, exception ledger or approval file anywhere in the design | review finding A6 |
| R18 | Application release signing stays separate | D: "Application release signing by a sealed package step ... stays" | `rightkit-sign`, a sealed package step, only when `"sign": true`, only at the package stage | `TestASignedPackageNamesThePolicysSealedSigner` |
| R19 | A dispatch is never represented as a completed qualification | prompt; `RECEIPTS.md` "exit code 0 ... means answered" | The door words a dispatch as "STARTED, NOT A RESULT" and carries `"qualified": false`; release reads the run's own conclusion | `TestADispatchIsNeverReportedAsAResult`; `TestAPublicReleaseNeedsCI...` |
| R20 | Publication verifies the exact qualified artifact | X: E2 "publishes only the bytes whose SHA-256 the gate recorded" | Hash before upload against two records, hash after upload, record written last | `TestAStoreThatIsNotWhatWasPackaged...`; e2e 8 to 10 |
| R21 | Applications conform; the gate is not fitted to them | D: G14 | One generator, fixed command shapes, no per-application escape in the Rust, Tauri and Go kinds | spec test "own steps in a rust workspace" |

## Carried from the archive, still in force

| Ruling | Source | Here |
|---|---|---|
| Builds are of a commit, never the working folder | SSOT ask 45, D6 | The door always names a commit; release reads the version from the commit, not the folder |
| Release profile only | SSOT D7 | Gate refuses others; generator writes `--release` only |
| No cross-machine compilation | SSOT D33, D42 (29 Nov) | Each machine packages and publishes its own system; artifacts are declared per system |
| One standard build path for every application | SSOT ask 37 "Not ... change our pipeline to the whim's and fancies of every app" | One generator |
| One signing identity per product | SSOT ask 53; old GC-T12 | The identity lives in the machine's signer configuration, one per application |
| Commit and push run no gate and no hook | old GC-T20 | Nothing here installs a hook |
| No gate release per fault; batch | SSOT ask 47, cause C2 | RightKit releases move with the floor, in one sweep (`docs/MIGRATION.md`) |
| Publication from the machine that builds | SSOT D34 (25 Nov, reverses D29) | `rightkit release` runs where the package was built |

## Superseded, and not rebuilt

Signed receipts and publication claims; owner-held and signed step lists; the
`--nonce`; D15's stop on an unexpected rebuild; the run-twice Class A; sccache;
cross-target checks (old GC-A14); the old gate's seven stages
(`check|compile|dev|test|package|qualify|release`); the row cache, snapshot
lock, HOLD file, exception ledgers and local-build grant files.
