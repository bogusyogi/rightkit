# RustRight changes

RustRight is the foundation and this design runs on it as it is at `35e390f`.
One change is needed for a clean release path. Three are optional. None changes
what the gate decides.

## RR-1 (needed): the reply says where declared outputs are

**Gap.** When every step of a workspace is answered from the store, the reply
lists the workspace under `cached` and queues no job. The location of a stored
output (`artifacts/<key>`) appears only in a job's `result.json`. So after a
package has been built once, a caller asking for the same commit again is told
"pass" and cannot learn where the verified package is. The gate has just
checked that very store (`outputsStored`), so it knows.

**Change.** In `pipeline.go`, `pipelineRun`, inside the workspace loop after
`workspacePlan`, for every planned step with declared outputs:

```go
for _, step := range steps {
    if len(step.Outputs) > 0 {
        outs = append(outs, M{"workspace": ws.ID, "step": step.Name, "key": step.Key, "artifacts": p("artifacts", step.Key)})
    }
}
// after the loop:  out["outputs"] = outs
```

About six lines, one new reply key, no behaviour change. A test: package a
commit, ask again, and require `outputs` to name the same folder the first
job's result named; a mutation that drops the key.

**Until then.** RightKit falls back to the newest passed job of the same
repository, commit and workspace in `<GATE_HOME>/jobs`, and holds what it finds
to the gate's sums like any other package. This was exercised against the real
gate (`evidence/e2e-real-gate.txt`, step 9). It is weaker in one way:
`RECEIPTS.md` says to correlate by job id, not by commit, and `gate trim`
removes old job records while a stored output is still in use; RightKit then
refuses and names RR-1. RightKit already reads `outputs` when it is present
(`TestAPackageTheGateAnsweredFromItsStoreIsFoundAndVerified`).

## RR-2 (optional): `gate run --wait`

`gate run --to compile` returns when jobs are queued. Every caller must then
`gate wait` and read each job. The door does that in about forty lines. A
`--wait` flag would make "one command, one invocation" literally one process
and remove the only sequencing RightKit does. Not needed.

## RR-3 (optional): tell CI which system asked

The dispatch sends `expected_sha`, `expected_tree`, `request_id`. A fourth
input naming the asking machine's system would let the workflow skip the job
for a system that has just been built and tested locally on that exact tree.
Cost: `ciStartable` and `gate-standard` C1 must accept the input; every
workflow must take it. Saving: one runner per dispatch (the macOS one when the
Mac asks). Worth measuring before doing.

## RR-4 (to observe, then decide): the bundle configuration and the rebuild audit

A Tauri workspace with a sidecar compiles with a cleared `TAURI_CONFIG`
(`STANDARD.md` S3) and bundles without it. Cargo therefore recompiles the one
application crate at package time, and again at the next compile. Whether the
gate's audit records the second as a rebuild nothing accounts for was not
observed (no Tauri compile ran here). If it does, every release would add a
note to the RustRight issue. The fix would be in RustRight: count a step's
inline variable as a reason. Observe on the first real Tauri run before
changing anything (G14: show it in the lab first).

## Already planned in RustRight, relied on here, not new

| Item | In `CROSS-REPO.md` | Effect on this design |
|---|---|---|
| The floor read from the elevated install folder, not the gate's home | E3 | `floor.json`'s location changes; `rightkit floor-pin` output does not |
| The gate's home writable only by a service account | D1 | Closes the remaining ways to forge a store or a job record (review findings B2, B5) |
| A required commit status | B10 | The generated workflow already posts `gate/<system>` on the commit |
| gate-standard standard additions | B7 | Proposed additions: `beforeBuildCommand` empty for a Tauri app (today RightKit's floor half checks it as `RK2`) |
