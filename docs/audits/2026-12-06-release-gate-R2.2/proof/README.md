# The proof

The script and its inputs are from `rightkit-release-design`, unchanged. They build the Go gate from source, make a toy Rust crate in a scratch folder, install an owner step list in the designed shape, and run ten cases with `gate ci`.

| File | What it is |
|---|---|
| `run.sh`, `provider.sh`, `list.py`, `toy-step-list.json` | The script and its inputs |
| `transcript-release-design.txt` | The output in the original design, from the gate source in the audit archive |
| `transcript-rerun-d4d1036.txt` | The output of running it again for this pack on 6 December 2026, against the gate on the qualification branch at `d4d1036` |
| `assert.sh` | Added in R2.1. Runs the same cases and fails unless each ends with the expected exit code and three lines of output are present |
| `assert-output-d4d1036.txt` | What `assert.sh` printed against the qualification branch: 10 cases and 3 content checks, all passing |
| `assert-output-f2c8d10.txt` | The same, run again for R2.2 against the branch's later commit `f2c8d10`: all passing |

The two transcripts differ only in the toy repository's commit id. The ten exit codes are the same.

To run it again, with the checks:

```
sh assert.sh <folder with the gate's *.go files> [scratch folder]
```

It needs `go`, `git`, `python3` and `cargo` with Clippy and rustfmt. It writes only inside the scratch folder. The re-run used go 1.24.7 and cargo 1.97.0 on Linux.

What it does not show is in `06-QUALIFICATION.md`, section 6.2.
