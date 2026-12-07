# 5. The order of work

The Go gate's handoff sets the order and the stops. After each of its numbered items the agent pushes to the qualification branch, records what happened, and stops for Adrian. Nothing here changes that. The cut steps from D sit inside item 3, and RD's cycle break is the first of them. Amended in R2.1: trust and reuse come before any switch that counts, shadowing comes before deletion, and nothing is deleted at the start. Amended in R2.2: nothing is authoritative before checkpoint 6.

Two limits from the handoff apply to all of it: work only on qualification branches of RustRight and RightKit; `main` and the live Dell and Mac are not touched.

## 5.1 Three states of authority

A stage's result is in one of three states (section 2.8 of `02`): **shadow** (observed only), **qualification** (enforced on the isolated branch; satisfies nothing protected), **authoritative** (may satisfy a protected merge check or release admission, with signed evidence and with independent protection operating). The steps below say which state each switch reaches. No step inside checkpoint 3 reaches authoritative.

## 5.2 The checkpoints

| Checkpoint | Handoff item | What is done | Stop for Adrian |
|---|---|---|---|
| 0. Baseline | before 1 | Record the heads. Read the contracts. Run `proof/assert.sh`. Search every app repository for callers by file name. Decide the line cap (decision 1) | Yes |
| 1. Platform gaps | 1 | The gate's skipped tests on Windows and macOS: containment, a killed runner, a build that outlives the broker, shared compile tokens | Yes |
| 2. Trust and reuse | 2 | RR-1 to RR-6 in the gate, and RR-7 (a) and (b) for the native tools in use. RightKit's nonce comparison. The interface Legion's agent needs, written down | Yes |
| 3. RightKit migration | 3 | The cut steps in 5.3 | Yes, after each step that switches a stage |
| 4. Contract audit | 4 | Every line of the handoff's binding behaviour mapped to evidence. RR-8 | Yes |
| 5. Cloud qualification | 5 | The sample workspace, then RightKit's own reference app through `rightkit-gate` to the gate. Ten green runs on one frozen commit | Yes |
| 6. Protection | 6 | Protected checks, keys and pins outside agent-writable paths, branch protection. Only after this may a migrated stage be made authoritative, and Adrian decides each one | Yes |
| After | deliverables | The Dell first, then the Mac, each in its own gate home, with a rollback tried before any switch | Adrian decides each host |

RightKit's extraction work (steps 0a to 1 below) writes no result anyone relies on, so it may proceed beside checkpoint 2. No stage is switched past **shadow** until the parts of checkpoint 2 it needs are done. None becomes **authoritative** inside checkpoint 3: that needs all of checkpoint 2, then checkpoints 4 and 5, then checkpoint 6.

## 5.3 The cut steps inside checkpoint 3

Each step has a proof to ask for and a way back.

| Step | What | State reached | Proof to ask for | Way back | Needs |
|---|---|---|---|---|---|
| 0a | Break the cycle (section 3.1 of `03`) | none | `right-release check` and `hooks install` behave as before; the release tests pass; every export resolves (T67) | Revert one commit | Nothing |
| 1 | Add `right-release scan` and `right-release steps`; keep the test judge as a step command | none | `scan --list` equals the rule inventory. For three real repositories, the generated rows equal what today's planner would run (T57). The sealed copy generates, not the commit's (T64) | Remove the two commands | Decision 2 on the release profile |
| 2 | Shadow | shadow | A week of real commits through both gates, on real apps, on RightKit's own CI and through the host launcher. Every lint, test or timing difference has a named cause | Stop the shadow | A signed step list per repository and host |
| 3 | Switch `--to check` | qualification | Class A results match the old gate on the shadowed commits; a second run reuses everything; names others import still resolve (T75) | Point the door back | RR-4 |
| 3b | Move RightKit's own CI (`scripts/ci/gate.mjs`, `run-deterministic-scans.mjs`, `publish.yml`) to `gate ci` | qualification | RightKit's own repository is green through the gate; no script imports the runner (T68) | Point the scripts back | RR-4 |
| 4 | Switch `--to compile`. The stand-in starts refusing direct compiles on that host | qualification | Cold, warm and one-leaf-edit runs on a real app; a direct `cargo build` is refused; a fully reused request notices missing setup outputs (T79) | Point the door back and stop the stand-in refusing | RR-5; the old broker unused on that host |
| 5 | Switch `--to package` | qualification | A sealed set built through the gate, verified from its signed receipt and publication claim (T76), passes installed QA. The forged-door and lease negatives pass (T60, T77, T78). A repository-controlled child cannot sign (T78). Native tools cannot bypass (T81) | Point the door back | RR-1, RR-2, RR-3; RR-7 (a) and (b) for the path |
| 6 | Units and `qualify` | qualification | A publication dry run for one crate, one npm package and one Swift package | Point back | Step 5 |
| 7 | Delete. First the eight candidates, on Adrian's approval; then what each step retired | | Each row's condition in the file map is met, its named tests pass, its outside callers are gone, and no test is lost (T83, T84) | Restore from history | The step that retired it; Adrian's approval of the list |
| 8 | Folders, optional | | Imports still obey the area rule | Revert | Not before everything else |

Step 3b was new in R2. Without it the scan runner has a live caller and cannot be deleted (section 3.6 of `03`).

R2 had a step 0b that deleted 17 files at the start. It is gone: the candidates are deleted at step 7, after the search of every app repository and Adrian's approval.

## 5.4 What is never done

- No two gates enforcing at once on one host. Shadowing is observation.
- No permanent fallback to the old gate. A way back is a deliberate step by Adrian, not something the door does by itself.
- No automatic retry, cancel or resubmission.
- No unsigned result used as if it were authoritative.
- No deletion to reach a line count, and no deletion that takes a test of something kept.
- No claim of "ready for production" before the hosts have been tried.

## 5.5 What each checkpoint hands Adrian

The commits on both branches. What changed, file by file. Lines before and after, with deleted, moved and added counted apart, and the gate's line count against its cap. The tests run, with their real output; failures and skips shown. What is still open. One line asking for: go on, fix first, or stop.
