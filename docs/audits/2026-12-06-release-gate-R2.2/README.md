# RightKit and RustRight: the consolidated design (R2.2)

6 December 2026. Proposed for Adrian's review. It approves nothing and changes no repository.

R2.2 is the last revision. R2.1 was R2 with the corrections GPT and Gemini asked for. Both then reviewed R2.1: Gemini passed it with no changes, and GPT approved it for implementation with three clarifications. R2.2 applies those three and adds one finding from the gate's own qualification work. Both reviewers say: no further design. What changed is in the next two sections and, in full, in `TRACEABILITY.md` sections 7 and 8.

## What this is

Three designs were written from the same audit of `@rightkit/release` 0.6.99. They agree on the shape and disagree on what is safe to delete, on who is trusted, and on how fast to cut. This pack is the one design that results, with every disagreement settled against the code.

It is not a new architecture. The Go gate's handoff says there is to be no new architecture exercise, and item 3 of that handoff says the RightKit migration works from a file-by-file table. This pack is that table, reconciled, with the order of work and the asks that fall on RustRight.

| Source | Called here | What it gave |
|---|---|---|
| `rightkit-rustright-target-design-R1` | R1 | The skeleton: two repositories, the trust contract, the owner checkpoints, the gap list, the acceptance tests |
| `rightkit-release-design` | D | The mechanics that were run on the real gate: the step list, rules as commands, the adapter's maps, the cut steps |
| `rightkit-release-redesign` | RD | The cycle break, the preserved exports, the reference adapter code. Not its delete list |
| GPT's and Gemini's reviews, of the three and then of R2 | GPT, Gemini | The defects and corrections listed in `TRACEABILITY.md` |

## What R2.2 changed

| Area | R2.1 | R2.2 | Raised by |
|---|---|---|---|
| When a stage may be authoritative | After checkpoint 2 | Only after checkpoint 6, when independent protection is operating. Checkpoint 3 reaches qualification at most | GPT |
| Who may sign | A process inside the job's tree | Only the sealed release operation. A build script from the repository is in the tree too, and is refused | GPT |
| The staging ledger | Deleted once an edited commit is seen to fail | Deleted only at full parity with what it does today | GPT |
| "Unknown" job state | Not covered | The door never takes it for an ending; gap G44 and test T86 | The gate agent's Windows runs |
| The gate's size | 6,096 lines | 6,084 at its current commit: 16 lines of room | Re-read |

## What R2.1 changed

| Area | R2 | R2.1 | Raised by |
|---|---|---|---|
| Signed evidence | One contract, the job receipt | Both existing contracts: the receipt and the publication claim, with shared test vectors | GPT |
| The release door | The gate confirms a lease is live | The gate confirms the caller: its process tree, job, stage and operation. Compile and signing authority are separate | GPT |
| Validated reuse | Fixed at checkpoint 4, after the migration | Fixed at checkpoint 2, before the compile switch, and checked even when everything is reused | GPT |
| Native build tools | Enforcement optional, by measurement | No bypass and counting are mandatory before a native path migrates | GPT |
| Authority | Not stated | Three states: shadow, qualification, authoritative. An unsigned result satisfies nothing protected | GPT |
| Deleting at once | 17 files at step 0b | None. Eight candidates, deleted at step 7 on Adrian's approval | Both |
| Tests | Two test files to go | No test goes unless it tested only deleted files | Both |
| Two kept files importing a deleted one | Present | None; `stage-ledger.mjs` is taken apart instead | Gemini |
| `control-plane.mjs` | Taken apart | Deleted with the snapshot: it is one guard about the snapshot root | Gemini |
| Conditions for deletion | "When the gate does this work" | Named tests and a checkable condition per row, with the names kept files still import | GPT |
| RightKit's scripts and the launcher | Found, not inventoried | Inventoried: `matrices/scripts-and-launcher.csv` | GPT |
| Gaps without a test | Five | None | Both |
| App repositories searched | Five | Fourteen, by file name | GPT |
| The proof | Prints exit codes | Also asserts them (`proof/assert.sh`) | GPT |

The wider search found what the reviews predicted. One of R2's "delete now" files, `msix-repair-guard.mjs`, is imported by SwiftRight by file path. ScrapeRight imports the door's `requireDoor` in three scripts.

## What was checked at head

Every earlier document worked from an archive. This one was checked against the live repositories on 6 December 2026.

| Check | Result |
|---|---|
| The audit's 429 files against RightKit `main` (`d2e5eae`) | All 429 exist with the same line counts: 92,030 lines |
| The Go gate's size | 6,100 production lines on `main` (`6b5f7a4`). On the qualification branch: 6,096 at `d4d1036`, 6,084 at `f2c8d10`. The cap is 6,100 |
| D's ten proof cases, re-run on the qualification branch | The same ten results, and `proof/assert.sh` passes, at `d4d1036` and again at `f2c8d10` |
| Each code fact the reviewers cited | Confirmed at head, with one correction (`TRACEABILITY.md` section 5) |
| Who imports each of the 429 files, and which names | Computed at head: inside the package, in RightKit's own scripts and workflows, and in fourteen app repositories |

Three findings from R2 stand, and they shape the plan:

1. **RightKit's own CI is a second consumer of the old gate.** 26 scripts need a change. `scripts/ci/gate.mjs` and `run-deterministic-scans.mjs` import the scan planner and runner by name, and `publish.yml` runs them.
2. **The door apps actually use is `rightkit-host-gate`**, in another package, `build-control-policy`.
3. **Not even the one file all three designs delete can go today.** `broker-client.mjs` is imported by CI scripts and pinned by hash.

## Read in this order

| File | What it holds |
|---|---|
| `01-ARCHITECTURE.md` | The one rule, the parts that remain, who owns what |
| `02-TRUST-AND-CONTRACTS.md` | Who is trusted for what: the step list, the door, signed evidence, results and exit codes, reuse, the three states |
| `03-RIGHTKIT-EXTRACTION.md` | What changes in RightKit, including the scripts and the host launcher |
| `04-RUSTRIGHT-ASKS.md` | What the Go gate must gain, in order, and what that does to the line cap |
| `05-ORDER-OF-WORK.md` | The handoff's checkpoints with the cut steps inside them |
| `06-QUALIFICATION.md` | What proves each step; the proof that was run |
| `DECISIONS-FOR-ADRIAN.md` | Twelve decisions and one separate approval |
| `TRACEABILITY.md` | What was taken from each source, what was turned down, and where this pack's author was wrong |
| `matrices/file-map.csv` | All 429 files: three verdicts, callers and imported names at head, one action, its condition, who replaces it, the tests, approval status |
| `matrices/scripts-and-launcher.csv` | 51 files outside the package that import it, call the old broker or name the gate |
| `matrices/outside-callers.csv` | The 81 files outside the package that name its files |
| `matrices/gaps.csv` | 44 gaps, each with its tests |
| `matrices/acceptance.csv` | 86 tests. None has been run |
| `proof/` | D's scripts and transcript, the re-run, and the asserting harness |

## The result in numbers

| Action | Files | Lines | Meaning |
|---|---:|---:|---|
| KEEP | 170 | 31,067 | Unchanged |
| EDIT | 144 | 32,135 | Stays; one named tie to the old gate is cut |
| EXTRACT | 9 | 6,827 | Mixed: named parts are kept, the rest goes |
| REPLACE | 4 | 5,570 | Becomes a thin file at the same path |
| DELETE-CANDIDATE | 8 | 754 | No caller found anywhere; deleted only on Adrian's approval |
| DELETE-AFTER | 54 | 9,332 | Goes at a named cut step, once its named tests pass and its callers are moved |
| HOLD | 25 | 4,230 | Waits on something outside RightKit |
| VERIFY | 15 | 2,115 | A caller was found, the designs disagree, or its capability may still be wanted |

Nothing in the file map is approved for deletion; the `approved` column says "no" on every row that changes.

Planning estimate for the package afterwards: 66,000 to 70,000 lines, from 92,030. It is an estimate and not a target, and it does not count the scripts or the launcher.

## Limits

- Design only. Nothing here was built. Only the ten proof cases were run, on Linux, with a toy crate. Of the 86 acceptance tests, none has been run.
- Read at head: the files cited. Not read: most of the 429 files line by line, and the test files beyond their imports.
- The caller search is by import and by file name. A file started through a computed path would not be found by it.
- GPT and Gemini reviewed R2.1, not R2.2. The four changes in R2.2 are small and are listed above.
- Neither reviewer could see the live repositories; what this pack says about them is its author's reading, and should be checked at the start of the work.
- This pack is not pushed anywhere. The Go gate's repository is public and its handoff forbids committing private history to it.
