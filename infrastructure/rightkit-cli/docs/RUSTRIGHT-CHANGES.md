# RustRight changes

RustRight is the foundation and this design runs on `rustright@fbd696b0` or newer.
RR-1 has landed; three optional items remain. None changes what the gate decides.

## RR-1 (landed in `rustright@fbd696b0`): stored packages and authoritative digests

**Shipped in `rustright@fbd696b0` (E2):**
- A `--to package` (or `--to build`) request answered from the store carries:
  `stored: { "<workspace>": [{"step": "package:1", "class": "package", "folder": "<GATE_HOME>/artifacts/<key>", "sha256": {"<rel>": "<hex>"}}] }`.
- Steps that ran carry `"sha256"` beside `"artifacts"` in the job's result.
- Read-only inspection is also available via `gate stored <repo> --commit <sha> --to package [--workspace <id>]`.

**In RightKit:** `internal/door` parses both `stored` and step `sha256`, and `internal/release` verifies every packaged file strictly against the gate-returned `sha256` digests and refuses if they are absent or mismatched. There is no fallback reading `<GATE_HOME>/jobs/`.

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
