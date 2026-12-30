# rightkit-child-process-core split: evidence

Branch `decomp/child-process-core-1230`, cut from `f226ac2963`. Code commit checked: `64ca747f`.

New crate: `rightkit-child-process-core` 0.1.0. Facade: `rightkit-child-process` 0.5.24. Nothing published.

## Lines in src/

| Crate | Before | After |
| --- | --- | --- |
| rightkit-child-process | 22,862 | 5,808 |
| rightkit-child-process-core | - | 17,115 |

## Checks on Linux (Claude cloud container)

Gate: simple-gate 0.6.38, built from RustRight `b4b51e87d0a5` (the commit `ci.yml` pins); no published release was reachable.
Node 26.15.0 and the `time` package were added to the container.

`gate build . --workspace rightkit-child-process-core --workspace rightkit-child-process`: **pass** (exit 0).

```
workspace rightkit-child-process: pass
  pass     b:1  2.9 s  crates: 2 built, 21 reused (91%)
  pass     build:1  11.3 s  crates: 10 built, 0 reused (0%)
  pass     b:2  20.9 s  crates: 11 built, 12 reused (52%)
  pass     test:1  37.6 s
workspace rightkit-child-process-core: pass
  pass     b:1  1.7 s  crates: 1 built, 21 reused (95%)
  pass     build:1  0.7 s  crates: 0 built, 9 reused (100%)
  pass     b:2  6.5 s  crates: 1 built, 21 reused (95%)
  pass     test:1  6.1 s
took 87 s, 0 s of it in line
```

Test result lines, rightkit-child-process:

```
test result: ok. 14 passed; 0 failed; 1 ignored; 0 measured; 0 filtered out; finished in 0.03s
test result: ok. 0 passed; 0 failed; 0 ignored; 0 measured; 0 filtered out; finished in 0.00s
test result: ok. 3 passed; 0 failed; 0 ignored; 0 measured; 0 filtered out; finished in 0.01s
test result: ok. 8 passed; 0 failed; 1 ignored; 0 measured; 0 filtered out; finished in 0.16s
test result: ok. 6 passed; 0 failed; 0 ignored; 0 measured; 0 filtered out; finished in 0.10s
test result: ok. 0 passed; 0 failed; 0 ignored; 0 measured; 0 filtered out; finished in 0.00s
test result: ok. 1 passed; 0 failed; 0 ignored; 0 measured; 2 filtered out; finished in 7.79s
test result: ok. 1 passed; 0 failed; 0 ignored; 0 measured; 2 filtered out; finished in 7.87s
test result: ok. 3 passed; 0 failed; 0 ignored; 0 measured; 0 filtered out; finished in 7.87s
test result: ok. 2 passed; 0 failed; 0 ignored; 0 measured; 0 filtered out; finished in 0.00s
test result: ok. 1 passed; 0 failed; 0 ignored; 0 measured; 0 filtered out; finished in 0.13s
test result: ok. 3 passed; 0 failed; 0 ignored; 0 measured; 0 filtered out; finished in 3.16s
test result: ok. 7 passed; 0 failed; 0 ignored; 0 measured; 0 filtered out; finished in 4.21s
test result: ok. 5 passed; 0 failed; 0 ignored; 0 measured; 0 filtered out; finished in 4.75s
test result: ok. 49 passed; 0 failed; 0 ignored; 0 measured; 0 filtered out; finished in 0.38s
test result: ok. 2 passed; 0 failed; 0 ignored; 0 measured; 0 filtered out; finished in 0.01s
test result: ok. 1 passed; 0 failed; 0 ignored; 0 measured; 0 filtered out; finished in 0.00s
test result: ok. 4 passed; 0 failed; 0 ignored; 0 measured; 0 filtered out; finished in 0.18s
test result: ok. 0 passed; 0 failed; 0 ignored; 0 measured; 0 filtered out; finished in 0.00s
test result: ok. 4 passed; 0 failed; 0 ignored; 0 measured; 0 filtered out; finished in 5.01s
test result: ok. 9 passed; 0 failed; 0 ignored; 0 measured; 0 filtered out; finished in 9.42s
test result: ok. 7 passed; 0 failed; 0 ignored; 0 measured; 0 filtered out; finished in 0.05s
test result: ok. 47 passed; 0 failed; 0 ignored; 0 measured; 0 filtered out; finished in 2.06s
```

Test result lines, rightkit-child-process-core:

```
test result: ok. 86 passed; 0 failed; 0 ignored; 0 measured; 0 filtered out; finished in 6.07s
```

## Windows and macOS (measure-build.yml at 64ca747f)

| Run | Crate | Result |
| --- | --- | --- |
| [52742748333](https://github.com/bogusyogi/rightkit/actions/runs/52742748333) | core, macOS | pass |
| [52742748333](https://github.com/bogusyogi/rightkit/actions/runs/52742748333) | facade, macOS | not run: no runner acquired, job cancelled |
| [52745869982](https://github.com/bogusyogi/rightkit/actions/runs/52745869982) | facade, macOS | in progress |
| [52742745251](https://github.com/bogusyogi/rightkit/actions/runs/52742745251) | core and facade, Windows | in progress |

Neither Windows nor macOS code was compiled in the container. Moved files with code for those systems, under `crates/rightkit-child-process-core/`:

- Windows only: `src/{windows_job,windows_job/tests,spawn_windows,spawn_windows/tests,process_windows,job_keeper,native_capture/windows}.rs`
- With Windows or macOS branches: `src/{lib,child_usage,exit_watch,foreign,foreign/scan,identity,liveness,native_capture,no_window,owned,parent_tie,process_handle,process_table,process_unix,registry,run,session_tie,tokio_support,unix_child}.rs`
