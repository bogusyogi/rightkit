# 4. What the Go gate must gain

Things RightKit cannot solve inside its own package. Lines are on the qualification branch at `d4d1036`, where R2 read it; the facts were checked again at `f2c8d10` and hold. The handoff's own numbered items are named where an ask falls under one. Amended in R2.1: RR-1, RR-3, RR-5 and RR-7 changed after GPT's review of R2.

## 4.1 The asks, in order

| # | Ask | Why | Evidence at head | When | Blocks |
|---|---|---|---|---|---|
| RR-1 | Signed evidence in **both** existing contracts: the job receipt `rustright.provenance.v1` and the publication claim `rustright.publication-claim.v1`, each in its own signing domain, with a nonce the verifier compares. Shared canonical test vectors for Go and JavaScript | Publishing must know what was built and by whom. RightKit's release admission reads the publication claim, not only the receipt. Legion's upper evidence rungs need the receipt | `broker.go:407` writes `result.json` unsigned. `receipt-signature.mjs:3` and `:89` define the two payloads; `gate-release-admission.mjs:51` and `app-acceptance-admission.mjs:115` verify the claim. The nonce is never compared (`qualification-verify.mjs:38`) | Checkpoint 2 | The package switch; anything authoritative; Legion R2 and R3 |
| RR-2 | Remember enrolment where an agent cannot write, and refuse a list when the key or the signature is missing on an enrolled machine | Losing both files must not turn signing off | `sign.go:42` returns no error when the key file and the signature are both absent | Checkpoint 2 | Trusting any owner list as authoritative |
| RR-3 | **Caller-bound authorisation.** A step asks the gate whether it may do a named operation, and the gate says yes only for a process inside the job's own process tree, for this job, workspace, commit and stage, while the lease is live. A compile lease does not allow a release action, and a release action is allowed only to the sealed release operation, not to any other descendant of the job. A step is told its stage | A lease that only exists is not proof of who holds it | `standin.go:43` to `46`: the check is that the lease file exists. A package step is given `GATE_LANE=build` and no stage name (proof case 1; `broker.go:198`) | Checkpoint 2 | The package switch; anything authoritative, compiles included |
| RR-4 | One final, machine-readable result from `gate ci --json` after every job has ended; the problems of a refused list printed in plain output too | The door must not take "queued" for "pass" | `cli.go:318` exits 0 for both. Plain `gate ci` drops the problem lines (proof case 4) | Checkpoint 2 | The compile switch on hosted runners |
| RR-5 | **Validated reuse, before the decision to reuse.** Setup outputs are checked for presence and content before the gate decides that dependent work can be reused, including when the whole request would be reused. Metadata alone is not proof of content where it matters | A matching key is not proof the files are there, and today nothing looks when nothing has to run | `setup.go:35`; `broker.go:185` to `194` runs setup only when a step must run; `pipeline.go:127` compares size, time and mode | Checkpoint 2. R2 had it at checkpoint 4 | The compile switch |
| RR-6 | Observe the same job after a wait times out, instead of advising the caller to run again | No duplicate work, and no second job on an unclear state | `cli.go:309` | Checkpoint 2 | Nothing; the door reports the job id meanwhile |
| RR-7 | **Native build tools.** (a) `xcodebuild`, `gradle`, `cmake`, Clang and MSVC cannot run outside the gate or inside a Class A check. (b) Inside a step they are counted by the machine's one allowance. (c) Finer scheduling of them | The stand-in governs `rustc` only. The handoff's first failure condition is any build that bypasses the gate | `broker.go:175` (the pool is Cargo's jobserver); `standin.go` | (a) and (b) before a build path that uses native tools is migrated. (c) only if measurement asks for it. R2 had all of it optional | Step 5 for Mac, iOS and Android paths |
| RR-8 | A way to trim the gate's home | Nothing prunes builds, artifacts, cache, jobs or logs | D's ask A3 | Checkpoint 4 | Three held files |
| RR-9 | Install and cutover instructions for the Dell and the Mac, including what installs the sealed RightKit copy now that the old installer is gone | `right-release rustright-stage` still runs the old stage scripts; the trusted copy was installed by a tool of the removed broker | The handoff lists these as a deliverable | Deliverables | Cutover |
| RR-10 | Optional: a check that is run every time | Would let an advisory audit stay in Class A | D's ask A5 | Any time | Nothing; decision 7 covers it |
| RR-11 | Optional: a quiet lane for tests bound to the wall clock | Tests of several workspaces can overlap a running build | D's ask A6 | After measurement | Nothing |

For RR-7 (a), part of the answer already exists on RightKit's side and is kept: the agent hook and its door policy refuse an agent command that would build outside the gate (`bin/rightkit-agent-hook.mjs`, `door-policy.mjs`; both KEEP or EDIT in the file map). R1's gap G10 says the same: do not remove shell and release-entry enforcement on the strength of a `rustc` guard. What is missing is the equivalent of the stand-in for native compilers started by something other than an agent's shell.

## 4.2 The line cap

The handoff holds the gate to 6,100 production lines. It allows a measured, minimal increase only with Adrian's explicit approval, a dated reason and an updated scope test in the same commit.

| Where | Production lines |
|---|---:|
| `main` (`6b5f7a4`) | 6,100 |
| Qualification branch when R2 read it (`d4d1036`) | 6,096 |
| Qualification branch now (`f2c8d10`) | 6,084 |
| A scratch branch with gap fixes (`039f8e4`) | 6,095 |

There are 16 lines of room on the working branch. R2.1 asks for more than R2 did: a second signed contract, caller-bound authorisation, and validation before reuse. None of the three designs, and neither review, says where the lines come from.

There are three honest ways through, and they are Adrian's to choose between (decision 1):

1. **Find the lines inside the gate.** The handoff asks for this first: trim dead code and duplication, never working behaviour or a safeguard. Whether enough exists is not known until someone looks.
2. **Approve a measured increase**, for the trust work only, with the number stated before the work starts.
3. **Count signing apart.** Put the signer in its own small program with its own cap. That keeps the gate's cap and adds a second thing to trust and install; the handoff's rule against additional infrastructure argues against it.

This pack recommends the first, then the second for the remainder, and not the third. Test T73 holds whatever number is approved.

## 4.3 What is not asked

- No RightKit rule moves into the gate.
- No GitHub call, no routing between public and private, no workflow dispatch in the gate.
- No third signed format.
- No change that makes the gate need RightKit.
