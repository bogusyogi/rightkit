# 2. Who is trusted for what

Line numbers for the gate are on its qualification branch at `d4d1036`, where R2 read it. The branch has since moved to `f2c8d10`; every fact cited here was checked again there and holds, with line numbers a few lines later. For RightKit they are on `main` (`d2e5eae`). Paths in RightKit are inside `packages/release/` unless they start with `scripts/` or `packages/`.

## 2.1 The step list

The gate runs what the owner's step list says and nothing else. A request names a repository, a commit and how far to go. It cannot name a command.

| Question | Answer | Source |
|---|---|---|
| Who writes the list? | RightKit generates it: `right-release steps --host mac\|win\|linux`. Same commit and same RightKit version give the same bytes. It runs nothing | D decisions 4 and 6 |
| Who signs and installs it? | The owner, by hand at first. The door never signs and never installs a list | D decision 4; R1 section 2.1; Gemini 4 |
| Where does it live? | In the gate's home, outside the repository, one per host | D section 3.3 and 3.5 |
| How is a stale list caught? | The list carries a Class A check of itself: `right-release steps --verify --digest <d>`. If the commit now needs a different list, the check fails and says so | D decision 5 |
| Which RightKit generates and verifies? | **A sealed copy from outside the commit.** Never the copy in the commit's own `node_modules` | R1 section 2.1, made concrete here |
| How does a RightKit upgrade re-run the rules? | The sealed copy's version and digest are in the list's `fingerprints` | D decision 8 |

**Why the sealed copy.** If the commit could supply the program that decides what the commit must pass, a commit could quietly drop a check. R1 states the rule; D's design did not say which copy runs. RightKit already has the mechanism: on the Mac and the Dell, `rightkit-host-gate` finds the newest intact gate in the host's trusted folder, checks every file against its manifest, and runs that one with a pinned Node (`packages/build-control-policy/src/host-gate.mjs`, `trustedGate` and `main`). The step list's commands should name that copy. No new mechanism is needed.

Two things follow that need a decision or a check:

- On Linux the launcher uses the checkout's own copy, held only to the lock file's version (`linuxGate`). That is weaker. Hosted CI should use a copy pinned by digest (decision 5 in `DECISIONS-FOR-ADRIAN.md`).
- The sealed copy is installed today by `rustright-install trusted-gate`, a tool of the old broker. The old broker has been removed from RustRight's tree. Something has to install the sealed copy afterwards (gap G34).

**Signing by hand is the start, not the end.** A RightKit upgrade changes every list, so signing by hand happens at every upgrade. Later the owner can approve the generator itself (its sealed digest) and the bounds it may work within, so that an ordinary commit needs no new signature and only a change that drops coverage or widens authority does. That is R1's direction and GPT's. It is not designed here, and it must never become a way for an agent to obtain a signature.

**Enrolment fails closed.** Today, when the owner's key file and the list's signature are both absent, the gate accepts the list unsigned (`sign.go:42`). The comment there says this is for a machine that never had a key. An enrolled machine that loses both files looks the same. The gate must remember, somewhere an agent cannot write, that this machine is enrolled, and refuse (ask RR-2). Confirmed at head.

## 2.2 The release door

A release command that must not run outside the gate refuses unless the gate started it. Amended in R2.1 after GPT's review of R2.

**What does not prove it.** A variable does not: any caller can set one. Both sketches of the door (D's and RD's) check variables. A lease does not either. The gate's stand-in checks only that the lease's file exists (`standin.go:43` to `46`), so a process that copies a live job's lease would pass. R2 proposed "the gate confirms the lease belongs to a live job". That is still not enough: it says the lease is real, not that the caller is entitled to it.

**What the door needs from the gate (ask RR-3).** The gate started the step, so the gate knows the step's process tree. A step asks the gate, and the gate answers yes only when all of these hold:

| Bound to | Meaning |
|---|---|
| The caller | The asking process is inside the process tree the gate started for this job |
| The job | This job, this workspace, this commit |
| The stage | The stage now running, by name |
| The operation | What is being allowed: a compile, or a release action such as signing. One does not stand in for the other |
| Time | The lease is live; an ended or cancelled job's lease is refused |
| Where it is kept | In the gate's own state, which a build cannot write |
| Who may sign | Only the sealed release operation: the signing command of the sealed RightKit copy, known by its digest. Being inside the job's process tree is necessary and not enough |

**A place in the tree is not authority to sign** (added in R2.2 after GPT's review of R2.1). A build script that comes from the repository is also a descendant of the job. If ancestry alone allowed signing, any code in the commit could sign. So the gate allows a release action only to the sealed release operation, and a repository-controlled child of an otherwise authorised packaging job is refused.

**Compile authority is caller-bound too.** The same binding holds for compiles before the compile stage counts as authoritative; RR-3 is not only a condition of packaging.

Tests T60, T77 and T78 are the negatives: variables set by hand, a stolen live lease, a lease from another job or an earlier stage, an expired lease, a lease file written by hand, a compile lease offered to a signing step, and a repository-controlled child that asks to sign from inside an authorised packaging job.

**Until RR-3 exists** the package stage is not switched (decision 4). The check and compile stages do not sign anything and can be qualified without it.

Other rules that stay, because they are RightKit's own:

- The gate runs on `main` only.
- `--worktree` and a faked hosted-runner variable are refused.
- A release command that would compile is sent through the gate or refused. It never calls the gate from inside a gate step (no loop).
- `door.mjs` keeps its exported names. ScrapeRight imports `requireDoor` from it in three scripts.

## 2.3 Results and exit codes

**A queued job is not a pass.** The gate exits 0 for both `pass` and `queued` (`cli.go:318`). RD's adapter returned 0 when the job list was empty. The door must do this instead:

1. Always ask with `--json`. The plain output of `gate ci` drops the list of problems when a step list is refused (proof cases 4 and 4b).
2. If the answer is queued, wait with `gate wait` for the named job.
3. Exit 0 only when every required job has ended in a pass.

The gate's message after a wait times out says to run the same command again (`cli.go:309`). The door does not do that. It reports the job id and exits non-zero; observing the same job is the gate's to offer (ask RR-6).

**"Unknown" is not an ending.** `gate wait` treats a job whose state reads as unknown as finished and failed (`cli.go:449`). On Windows a running job can read as unknown for an instant (gap G44; line at `f2c8d10`). For a job the door itself submitted, unknown means "not settled": the door keeps waiting until its timeout and never reports it as a result (T86).

| The gate says | The door exits | And prints |
|---|---|---|
| pass, all jobs ended | 0 | |
| the code failed | 1 | the failing step and its log |
| bad request; a step list with problems; busy, naming the running job | 2 | the reason |
| the service is down (gate exit 3) | 2 | that it is down and how to start it |
| timed out (gate exit 4) | 2 | the job id |

Apps and workflows know 0, 1 and 2. Exit 3 used to mean "partial" in RightKit (`bin/rightkit-gate.mjs:80`) and means "service down" in the gate (`cli.go:23`). The door never lets 3 through. Confirmed by proof case 9.

**What `--to compile` maps to is not settled by its name.** D maps it to the gate's `build` stage; RD maps it to `b`. The gate runs the stages in order and always runs tests after any stage past `check`, and a test step cannot compile (proof cases 1 and 7). So test binaries must be built before `tests` whatever the mapping. The mapping is fixed by comparing rows: the generator's list for a commit against what today's planner would run for the same commit, including feature sets, per-target lints and consumer checks. Today's lint calls carry `--target <triple>` for each OS (`gate/calls.mjs:39`); the comparison must show those survive (test T57).

## 2.4 Receipts

The gate writes an unsigned `result.json` today (`broker.go:407`). An unsigned file is an observation. It authorises nothing.

- **Two existing contracts, and no third.** RightKit already verifies two signed payloads, both defined in `receipt-signature.mjs`: the job receipt `rustright.provenance.v1` (line 3) and the publication claim `rustright.publication-claim.v1` (line 89), each with its own signing domain. The publication path reads the second (`gate-release-admission.mjs`, `app-acceptance-admission.mjs`): it checks the claim's nonce, the archive's identity, the sealed gate's identity and the launch evidence. R2 named only the first; GPT caught it. Both are produced or migrated with their consumers (ask RR-1; the handoff's item 2). No old-style receipt is made up from a new job.
- **Same bytes in both languages.** The gate is Go and the verifier is JavaScript. They must agree on the canonical bytes of each payload and on the signature form (P-256, ES256). Shared test vectors prove it (T10, T76).
- **What is bound.** Commit and tree, repository and workspace, request and job, the step list's digest, toolchain, each step's result and whether it was reused, output digests, host and key, and a nonce.
- **Who verifies.** RightKit, against pins it holds itself, never against pins the receipt carries.
- **The nonce is compared.** Today `verifyCiCompileReceipts` checks the nonce's shape and then calls the verifier without it (`qualification-verify.mjs:38` to `41`). Confirmed at head. It is fixed with RR-1, with a test that a replayed receipt is refused.
- **Publishing waits for this.** The package stage is not switched until signed receipts exist. Check and compile can switch first.
- **Legion waits for the same thing.** Legion's documents of the same date wire observation and failure classes now and leave the signed rungs "not run" until the gate's item 2. This pack changes nothing in Legion.

## 2.5 Reuse

The gate alone decides whether a result is reused. RightKit keeps no verdict cache.

| Kind | Rule | Status at head |
|---|---|---|
| Class A | Keyed on the command and the content of the files it reads | Works (proof case 2) |
| Setup steps | A matching key is enough to skip the step (`setup.go:35`), and setup is looked at only when some step has to run (`broker.go:185` to `194`). A request that is reused whole never checks that setup's outputs are there | To fix before the compile switch: outputs are validated before the decision that dependent work can be reused (ask RR-5; T79, T80) |
| Build outputs | Checked by size, time and mode (`pipeline.go:127`) | A fast path only: size and time are not proof of content. A digest of the sealed set does not show that the build outputs it was made from were valid, so reuse of those needs its own check of content where it matters (T38, T80) |
| Tests | A stored pass is reused only for the same test binary | The judge's version must be part of what is keyed (section 3.3 of `03`) |

**Checks that are not about the commit leave Class A.** A Class A pass is reused without running. That is right for a rule about the commit and wrong for an advisory audit, whose answer changes when an advisory is published, and for a check of the machine, such as signing readiness. RD's example list had `cargo deny` in Class A. These become release admission rows, which RightKit already has in three tiers (`admission.mjs`): host rows at the start of packaging, network rows at the start of upload and publish (D decision 11).

## 2.6 Tests are judged, not just run

An exit code is not enough. RightKit's judge catches a run that exits 0 with a failure in its output, a missing or cut-off summary, a count of started runs that does not match the count of results, and zero tests (`gate/tests.mjs:9`). It also holds the policy on ignored tests and on crates that must also run serially.

- The gate runs the tests, contained, without compile capacity.
- RightKit's judge is the test step's command: it starts the built test binaries, reads their output and exits 0, 1 or 2. It compiles nothing; the gate refuses it if it tries.
- D dropped the judge and trusted exit codes. R1, RD, GPT and Gemini all keep it. It is kept.

## 2.7 What is not trusted

- A step's own word that it passed.
- An environment variable as proof of anything.
- A list, a key or a pin that arrives inside the thing being checked.
- A green result from before a change.

## 2.8 Three states of authority

Added in R2.1 after GPT's review. A stage can be in one of three states, and only the last can satisfy anything that is protected.

| State | What the gate's result may be used for |
|---|---|
| **Shadow** | Nothing. Both gates run; the new one is observed and compared |
| **Qualification** | Enforcement on the isolated qualification branch and in an isolated gate home. It cannot satisfy a protected merge check or release admission |
| **Authoritative** | Protected merge checks and release admission. Only with signed evidence verified by RightKit against its own pins, **and** only once independent protection is operating: protected checks, keys and pins outside agent-writable paths, branch protection (checkpoint 6) |

So stages may be switched for qualification during checkpoint 3. Nothing becomes authoritative there. Signed evidence (checkpoint 2) is necessary and not sufficient; a stage is eligible to be authoritative only after checkpoint 6. R2.1 let the package stage become authoritative after checkpoint 2; GPT caught the inconsistency. An unsigned result never satisfies a protected requirement (T82).
