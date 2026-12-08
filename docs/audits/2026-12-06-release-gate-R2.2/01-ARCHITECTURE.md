# 1. The shape

## 1.1 The one rule

**RightKit says what must be true. RustRight's gate decides how and when it is run. RightKit checks that it happened before anything is published.**

All three designs and both reviews state this rule in their own words. Everything below follows from it.

So nothing in RightKit may copy a commit, store a verdict, schedule or limit work, find or talk to a broker, or wrap `cargo`. And everything in RightKit that judges a commit is a plain command, because a command is the only thing the gate runs.

The gate needs nothing from RightKit to work. A repository with no RightKit in it uses the gate with its own step list.

## 1.2 What remains in RightKit

Five parts. They are responsibilities inside the existing package, not new packages or services.

| Part | What it is | Source |
|---|---|---|
| **Rules** | The app check, the shared checks, ownership. Each is a command that reads the folder it is started in and exits 0, 1 or 2 | D section 5 |
| **Step-list generator** | Knows which checks and which cargo calls a repository needs, and prints them as a step list. It runs nothing | D section 3; R1 section 2.1 for who may trust it |
| **Test judge** | Reads a test run's output and decides whether it really passed. It compiles nothing | R1 gap G08; RD's helper; D had dropped it |
| **Thin door** | `rightkit-gate`: turns today's flags into one gate request and the gate's answer into the exit codes apps know | D section 4 |
| **Release work** | Staging, signing, notarising, packing, installed QA, publishing, and the offline check of the gate's receipt | All three |

## 1.3 What the gate owns

The exact commit in its own copy; Class A checks and their reuse; Class B, build, package and test steps; one scheduler and one compile allowance for the machine; containment and cancellation; the compiler stand-in; the owner's signed step list; and, once item 2 of its handoff is done, signed receipts.

## 1.4 Who owns what

| Matter | RightKit | RustRight's gate |
|---|---|---|
| Entry | The commands apps call today, with their flags and exit codes | `gate run`, `gate ci`, `gate wait`, `gate cancel` |
| Policy | Which rules, which feature sets, which targets, which tests | Checks the list is the owner's; refuses a step outside the release profile |
| Source | Says what a step may read and write | Holds the exact commit; fails a step that edits it |
| Execution | Supplies the commands | Starts every process, and stops it |
| Reuse | Says what each rule reads | Decides whether a result is reused. One cache authority |
| Tests | Judges the output | Runs them, without compile capacity |
| Release | Signing, sealing, installed QA, publishing | Produces the receipt that says what was built |
| Trust | Checks the receipt against pins it holds itself | Signs with a key the build cannot reach |

## 1.5 Three doors, not one

The designs speak of one door, `rightkit-gate`. At head there are three, and all three must agree after the cut.

| Door | Where it lives | Who calls it |
|---|---|---|
| `rightkit-host-gate` | `packages/build-control-policy` | Every app and Legion: 237 mentions across the ten app repositories that use it. It finds the sealed, trusted copy of the gate on the host and runs that |
| `rightkit-gate` | `packages/release/bin/rightkit-gate.mjs` | Workflows, hooks, scripts and the host launcher above: 208 mentions in the same ten |
| `scripts/ci/gate.mjs` | RightKit's own repository | RightKit's own CI. It imports the scan planner and runner directly |

The host launcher matters for trust (section 2.1 of `02`): it already runs a sealed copy of RightKit from outside the commit. That is the copy that should generate step lists and run rules.

## 1.6 What is not built

No new service, database, scheduler or policy language. No second receipt format. No port of RightKit's rules to Go. No change to Legion. No change to an app to make a check pass. No folders rearranged during the cut.
