# Where everything came from

## 1. What was taken from each source

| Source | Taken | Not taken |
|---|---|---|
| **R1** (`rightkit-rustright-target-design-R1`) | The skeleton of this pack. The trust contract: enrolment that fails closed, one receipt format, a compared nonce, results that tell queued from finished. The handoff's checkpoints as the governing order. The 25 gaps and 56 tests | Leaving 91 files "unknown". A dynamic, trusted planner as the first step: signed lists come first |
| **D** (`rightkit-release-design`) | Everything that was run: the step-list shape, rules as commands, the generator with its check of itself, one list per host, the door's command and exit maps, checks that leave Class A, no file moves, the cut steps with a way back, the proof | Dropping the test judge. Deleting the exported `managed-cargo.mjs`. Treating three of its twenty "unused" files as unused. Accepting the weaker door for the package switch |
| **RD** (`rightkit-release-redesign`) | The cycle break as step one. Every export and command name preserved. The reasons four groups of files are release code, not gate code. The small test-judge helper | The delete list (40 of its 107 deletions are kept, held or taken apart here). The adapter code as written. `cargo deny` as a Class A check. Hand-written step lists |
| **GPT's review** | R1 as the foundation. Five actions per file instead of keep or delete. The false success in RD's adapter. The forgeable door. The setup-reuse and integrity points. Conditions on thirteen named files | Nothing turned down. Its claim that the native-tool gap must be closed before the cut is made decision 10 |
| **Gemini's review** | The nine settled disagreements. The exports check. Delete-now against delete-after-cutover. Quarantine for contested files | One detail corrected in section 4 |

## 2. The disagreements, and how each was settled

| # | Disagreement | R1 | D | RD | Settled as | Evidence |
|---|---|---|---|---|---|---|
| 1 | The foundation | Itself | Itself | Itself | R1's skeleton, D's measured mechanics | GPT; conceded by this pack's author |
| 2 | How much to delete | 1 file | 78 files | 107 files | R2: 17 now, 53 after a named step, 25 held, 9 to verify. R2.1: none now, 8 candidates, 54 after a named step, 25 held, 15 to verify (section 7) | Callers computed at head |
| 3 | `deterministic-scans.mjs` | Unknown | Split | Delete | Split; and not before RightKit's own CI is moved | `scripts/ci/gate.mjs:45` imports its runner |
| 4 | Who writes the step list | A trusted planner | A generator, owner-signed | By hand | Generated and owner-signed; run from the sealed copy | `host-gate.mjs` `trustedGate` |
| 5 | The test judge | Keep | Drop | Small helper | Keep, as the test step's command | `gate/tests.mjs:9` |
| 6 | What `--to compile` maps to | Verify | `build` | `b` | Fixed by row parity, not by name | T57 |
| 7 | Exit codes | 0, 1, 2; never a queued pass | 0, 1, 2; always `--json` | Passed through | R1's and D's | `cli.go:23`, `cli.go:318`; proof case 9 |
| 8 | The release door | Job-bound authority | Commit and lease, admitted weaker | Commit and lane | Job-bound, by RR-3; the package switch waits for it | `broker.go:198`, `broker.go:284` |
| 9 | Network checks in Class A | Not addressed | Moved to admission | `cargo deny` in Class A | Moved to admission | Proof case 2 shows a pass reused without running |
| 10 | The 11 acceptance files | Keep | Wait | Delete | Held; decision 8 | |
| 11 | `managed-cargo.mjs` | Unknown | Delete | Thin | Thin at the same path | It is in `package.json` `exports`; 26 importers |
| 12 | Folders | Not addressed | No moves | Optional last | No moves; areas declared and checked | |
| 13 | Speed of the cut | Owner checkpoint per item | Eight steps, shadowed | Five phases | The checkpoints, with the steps inside item 3 | The handoff |

## 3. What the check at head added

Nobody had these, because nobody had the live repositories.

| Finding | Effect |
|---|---|
| All 429 audited files are at head with the same line counts | The three file tables can be trusted as a list; the audit is current |
| 39 scripts in `scripts/ci/` import the package; RightKit's own gate imports the scan runner | A new step (3b) and a new gap (G29) |
| The door apps call is `rightkit-host-gate`, in another package | A new section (`01` 1.5, `03` 3.7), a decision (6) and a gap (G30) |
| `broker-client.mjs`, the one unanimous deletion, has four outside callers | "Delete after", with its callers named |
| Three of D's twenty unused files have a caller or a reason to pause | R2 cut the list to 17. R2.1 deletes none at once and leaves eight candidates (section 7) |
| `scripts/ci/run-deterministic-scans.mjs` imports `externalInputs` from the gate file, not from the scans file | Corrects Gemini's point 6; the function must move before the door is thinned (G36) |
| The gate was at 6,096 lines on its working branch (6,084 at `f2c8d10`) | Decision 1 |
| The old broker and its installer are gone from RustRight's tree | Something else must install the sealed RightKit copy (G34, RR-9) |
| The ten proof cases give the same results on the current branch | D's mechanics still hold |

## 4. Where this pack's author was wrong earlier

In the plan given to Adrian before the two reviews:

| Said | Should have been |
|---|---|
| Build on D | R1's skeleton. GPT's argument is right: the work is a transfer of responsibility that must lose no enforcement, and R1 is the design organised around that |
| Delete where two designs agree | Agreement between designs is not a caller check. The 71 files D and RD both delete include files with live callers |
| D's `--to compile` mapping was confirmed by running | The run confirmed the stage order and the exit codes. It did not confirm that the old stage and the new one cover the same work |
| Nothing about the test judge, the public export, or the door | All three were raised by the reviews and are in this pack |

## 5. Reviewer points checked at head

| Point | By | At head |
|---|---|---|
| Unsigned list accepted when key and signature are both absent | GPT, Gemini, R1 | Confirmed: `sign.go:42` |
| Nonce validated for shape and never compared | GPT, Gemini, R1 | Confirmed: `qualification-verify.mjs:38` to `41` |
| A matching key is enough to skip setup | GPT, R1 | Confirmed: `setup.go:35` |
| Integrity by size, time and mode | GPT, R1 | Confirmed: `pipeline.go:127` |
| Exit 0 for queued as well as pass | GPT, R1 | Confirmed: `cli.go:318` |
| The test judge catches failures an exit code misses | GPT, Gemini, R1 | Confirmed: `gate/tests.mjs:9` |
| `managed-cargo.mjs` and `stage-binary.mjs` are exports | Gemini | Confirmed: `package.json` lines 35 and 46 |
| A CI script imports `externalInputs` from `deterministic-scans.mjs` | Gemini | Not as stated: it imports it from `bin/rightkit-gate.mjs` (line 12), and the planner and runner from the scans file (line 13) |
| RD's adapter returns success for an empty job list | GPT | Confirmed in RD's blueprint, line 187 |

## 6. What is still not known

- Whether the planner can be turned into a generator without reading the old broker: D assumed it; `planScans` has not been read in full by anyone.
- Whether release commands work when started in the gate's copy of the commit: not run.
- Whether the sealed set can be written under the gate's target folder: `release.mjs` has not been read.
- Anything on Windows or macOS.
- The app repositories not read here: ViewRight, ScrapeRight, CutRight, GenRight, PostRight, SwiftRight and others.

## 7. R2.1: corrections from the reviews of R2

GPT and Gemini each reviewed R2 on 6 December. Both approved the direction; neither asked for a redesign. Every code fact they cited was checked at head before it was applied.

| Asked | By | At head | Done |
|---|---|---|---|
| The publication claim is a second signed contract that R2 left out | GPT | Confirmed: `receipt-signature.mjs:89`; `gate-release-admission.mjs:51`; `app-acceptance-admission.mjs:115` | `02` section 2.4; RR-1; G37; T76 |
| A live lease does not prove who presents it | GPT | Confirmed: `standin.go:43` to `46` | `02` section 2.2; RR-3; decision 4; G38; T77, T78 |
| Reuse must be validated before the migration, and when everything is reused | GPT | Confirmed: `broker.go:185` to `194` | `02` section 2.5; RR-5 moved to checkpoint 2; G39; T79, T80 |
| Native tool enforcement cannot be optional | GPT | The handoff's first failure condition | RR-7 split; decision 10 changed; G40; T81 |
| No weakened safeguard during the migration | GPT | | `02` section 2.8; `05` section 5.1; G41; T82 |
| The 17 "delete now" files are not safe | GPT, Gemini | Confirmed, and worse: SwiftRight imports one of them | `03` section 3.8; step 0b removed; G42, G43 |
| Four test files import two of the 17, and three test other things | GPT, Gemini | Confirmed: `checker-closure.test.mjs:10`, `probe-memo.test.mjs:7`, `sealed-listing-store.test.mjs:4` | Two files reclassified; T83 |
| Two kept files import a file marked for deletion | Gemini | Confirmed: `app-check.mjs:13`, `windows-identity-plan.mjs:2` | `stage-ledger.mjs` taken apart; the map now checks for such edges |
| `control-plane.mjs` is not a mixed file | Gemini | Confirmed: one guard about the snapshot root | Deleted with the snapshot |
| Five gaps had no test | GPT, Gemini | | T71 to T75; every gap now names its tests |
| The matrix needs what each file does, the names kept, the replacement, tests, a condition and an approval status | GPT | | Nine columns added to the same 429 rows |
| An inventory for the scripts and the launcher | GPT | | `matrices/scripts-and-launcher.csv` |
| Only five app repositories were read | GPT | | Fourteen read, by file name |
| The proof prints exit codes and asserts nothing | GPT | | `proof/assert.sh`; run and passing |
| Decision 7 would reduce protection | GPT | | A scheduled advisory audit is part of the change, not an option |
| Decision 11: keep until the capability is known to be retired | GPT | | Changed, and widened to six files |

**Where this pack's author was wrong in R2.**

| Said in R2 | Should have been |
|---|---|
| An unexported file cannot have an app caller, so five repositories were enough | Apps import by file path inside the installed package. One of the 17 had such a caller |
| "Delete with its tests" | Three of those tests cover listing reuse and cache poisoning in other modules |
| A live lease is enough for the door | It must be the caller's own |
| Native tool admission is a question of speed | It is first a question of bypass |
| Validated reuse can wait for the contract audit | It has to hold before anything is switched on the strength of reuse |
| One signed format | Two already exist, and publishing reads the second |

**What was not taken from the reviews.** Nothing was turned down. Two things were applied differently from how they were asked:

- GPT listed nine files as candidates after its eight reclassifications. One of the nine, `msix-repair-guard.mjs`, turned out to have a caller and is kept, so there are eight.
- Gemini offered two ways to mend the `stage-ledger.mjs` edges. The second was taken (take the file apart), because the two names are used by kept code.

## 8. R2.2: three clarifications, and one finding from the gate's own work

GPT reviewed R2.1 and approved it for implementation with three clarifications. Gemini reviewed R2.1 and passed it with no changes. Both say: no further design.

| Asked | By | At head | Done |
|---|---|---|---|
| Nothing is authoritative before independent protection is in place at checkpoint 6. R2.1 let the package stage become authoritative after checkpoint 2 | GPT | The handoff puts protection at item 6 | `02` section 2.8; `05` sections 5.1 to 5.3; T82 extended |
| Being in the job's process tree must not be enough to sign: a build script from the repository is in that tree too. Compile authority is caller-bound before compiles are authoritative | GPT | | `02` section 2.2; RR-3; T78 extended |
| The staging ledger does much more than notice an edited commit, so "a step that edits the commit fails" is not parity | GPT | Confirmed in `stage-ledger.mjs`: attribution of outputs (line 126), declared outputs (138), reserved paths (8, 53), hard links (90), content digests (107) | The row's condition and `03` section 3.3 now require full T34 parity |

**Added from the gate agent's own work on 6 December.** While these reviews were under way the agent qualifying the gate reported that repeat runs on Windows fail with a job that reads as "unknown" while it is running. Reading the code at `f2c8d10` gives a likely cause, recorded as gap G44 and test T86: a state file that cannot be opened for an instant is treated as absent. It is this author's reading, not a reproduction; the agent's own trace decides. It is in this pack because the door must never take "unknown" for an ending (`02` section 2.3).
