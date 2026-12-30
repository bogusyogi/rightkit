# Changelog

## 0.5.24

- The process-ownership core moved to the new crate `rightkit-child-process-core`; every public path here is unchanged.
- On Unix a reader wakes when output arrives instead of sleeping: a short command no longer costs up to 20 ms.
- A child that is likely to end soon is tied to its parent only if it still runs after a delay; until then a parent-death signal covers it.
- Carried from CodeRight's harness comparison (branch `ooga` of bogusyogi/coderight). Not compiled.

## 0.5.23

- Fixed (Windows): `AdoptedIdentity::request_close` also closed the hidden window a tao or winit event loop wakes itself with. The app then could not finish its own close, so it hung until it was ended by force and unsaved web storage was lost. That window is now left alone.
## 0.5.22
- **Security, not compiled:** the parent-death watchdog ended 200 ms after a group's leader left, so a member still running was not ended when the supervisor died later. It now watches the supervisor until the group is empty.

## 0.5.21
- **Security, not compiled:** `run_git_read` refuses `git grep` with `-O` or `--open-files-in-pager`, also shortened or in a cluster; only the process limit, which does not hold root on Linux, stopped the program before.

## 0.5.20
- Additive, moved from a host, not compiled: `reveal::show_item`, which opens a folder on Windows and reveals everything else.
- **Security:** `StderrTail` cutting an over-budget line could take a URL's `https://` or `?` away and keep its query, which a later redactor then missed. The rest of a URL cut that way is now dropped. Not compiled or run.
- Fixed (macOS and Linux): `tokio_support::terminate_tree` returned success without a signal when the leader had already exited but not been waited for, so members of its group kept running. It now stops them. Not compiled or run.
- Fixed (Windows): `run_git_read`, `run_git_read_with_stdin` and `export_tree` did not compile, and the job that keeps git to one process was closed before git ran, which would have killed it. The job is now held until git has ended. `WindowsJob` implements `AsHandle`. Not compiled.
- **Security:** `run_git_read` with `diff` wrote the refreshed index back into the repository (through a planted `.git` file, into another one). It now works on a copy in the temporary folder. An index that is a link or not an index file is refused. Not compiled.
- **Security:** with `core.splitIndex` set, `export_tree` wrote a shared index into the repository. It now writes nothing there. Not compiled.
- **Security:** new `run_git_read`, `run_git_read_with_stdin` and `export_tree`: git reads a repository that somebody else may have prepared and can start no program its config names. `git_program` finds the git to run. Not compiled. (audit mailright-006-1)
- Fixed: `output_detached_within` no longer waits for ever when something the command left running keeps its output open; the caller gets what was printed until then. Not compiled or run.
- Additive, moved from a host, written, not compiled: `ArgLimit`, `limit_for`, `status_detached_within`, `output_detached_within` and `sibling::find_beside`; `Cooldown::new` is now `const`.
- Fixed (macOS): on an exFAT or FAT drive, `open` let `.pm`, `.rbw` and PHP script files (`.php`, `.php3`, `.php4`, `.ph3`, `.ph4`, `.phtml`) with no leading `#!` through. They are now refused like other scripts. Not compiled.
- Fixed: `signal_session`, `suspend_session` and `resume_session` stopped at the first process group that refused the signal (`sudo` in front), so the groups after it kept running. They now signal every group and return that error only when none was reached. Not compiled.
- Fixed (macOS): on an exFAT or FAT drive, `open` refused photos, transcripts and other documents as programs. It now ignores the execute bit there for a file with an extension; listed extensions, files without one, and script and Terminal profile files (by extension or a leading `#!`) are still refused. Not compiled.
- Fixed: with fish as the login shell, `env_values` returned nothing, so keys set only in the shell were missing. It now writes a script fish can read. Not compiled.
- `UsageSampler`: this process's usage once per interval, with the CPU percent since the sample before. Moved from a host.

- Additive, from a host: `show`. Written, not compiled.
- Additive, moved from a host: `ReadLedger`, bytes read per named reader against the process total. Not compiled or run.
- Moved from a host, written, not compiled: `sibling::launch`, an alias launcher for the program beside this one.
- Additive, moved from an app, written, not compiled: `run_or_stderr`. Written, not compiled.
- Fixed (macOS and Linux): the parent-death watchdog could keep a pipe that another thread opened just before the fork, so the reader of that pipe saw no end until the watched child left. It now closes those too.
- Fixed (macOS): the parent-death watchdog left once the group leader exited, so a member that ignored `SIGTERM` kept running. After the supervisor's exit it now waits until the group is empty, or sends `SIGKILL` after two seconds. A leader that exits first (also before the watchdog registered it) now leaves the watchdog waiting 200 ms for the supervisor's exit, as on Linux. A supervisor that exits later than that is unchanged: the leader left on its own and members it left running are not signalled. A leader id of 0 or 1, or the supervisor's own group, is now refused (`InvalidInput`). Not compiled or run.
- Fixed: jobs of a terminal could outlive a killed host when the shell died before the session watchdog had recorded them. On macOS a job is now proven by its original parent; everywhere the first second is scanned every 25 ms.

- Additive, moved from a host. `JobKeeper` (Windows): one kill-on-close job per adopted process. Not compiled or run.

- Additive, moved from a host: `adopted_stop::stop_adopted` asks an adopted process to close, then forces it, and says what happened. Not compiled or run.

- New `command_terminal` (and `tokio_support::command_terminal`): a command for a child that writes to the user's terminal. No Windows creation flag, so the console stays attached; on Unix only descriptors 0 to 2 stay open (rightkit#1849).
- New `pid_liveness(pid) -> PidLiveness` (`Alive`, `Dead`, `Unknown`), so callers need not run `kill -0` or `tasklist` (rightkit#1849).
- New on Unix: `jobserver_descriptors()` and `SanitizeDescriptors::keep_jobserver`, which keep the jobserver pair open in a sanitized child (rightkit#1849).

- New (macOS and Linux): `tie_session_to_parent(leader_pid)` ties every process of a terminal session, including jobs in their own process groups, to this process (coderight#448).

- macOS thread samples carry `cpu_seconds`; the kernel already returned it (Prana issue #444). Not compiled.

## 0.5.18

- bundled helper: the Windows no-visible-window change from 2a85de778. 0.5.17 on crates.io keeps the earlier files (preflight G34).

## 0.5.17

- Windows: a pseudoconsole child is started with invalid standard handles, so it writes to the pseudoconsole and not to this process's redirected stdout (seen under a test harness and CI).

## 0.5.16

- New: `tie_group_to_parent(child_pid)` arms the parent-death watchdog of `OwnedCommand::kill_on_parent_exit` for a child the caller already spawned (rightkit#1688). For a host that builds and spawns its own commands and cannot go through `OwnedCommand::spawn`: CodeRight's shells are `tokio::process::Command`s with Landlock and seccomp `pre_exec` hooks, so they only had `PR_SET_PDEATHSIG` on the direct child and a `sh -c 'a & b'` outlived a SIGKILLed daemon (CodeRight #448). The child must lead its own process group; one that does not is refused with `InvalidInput`. macOS and Linux only; other platforms return `Unsupported`. No change to existing behaviour.
- New end-to-end test `tests/tie_existing_child_e2e.rs` (Linux and macOS): a supervisor spawns `sh -c 'sleep A & sleep B'` with a plain `Command`, ties it and is SIGKILLed; both sleeps are gone within three seconds, and the same run without the tie leaves them running. A child sharing its parent's group is refused.

## 0.5.15

- Fixed (Linux): `OwnedCommand::kill_on_parent_exit` now takes the child's whole process group with this process, as on macOS. Before, Linux only set `PR_SET_PDEATHSIG` on the direct child, so anything the child started outlived a supervisor that died without cleanup: CodeRight's daemon, SIGKILLed, left a `sh -c` command's `sleep` running (CodeRight #448). Linux now arms the same double-forked, re-parented watchdog as macOS, holding pidfds on the supervisor and the child (`pidfd_open`, Linux 5.3; older kernels poll `kill(pid, 0)` every 50 ms). When the supervisor dies first it sends `SIGTERM` to the child's process group and `SIGKILL` two seconds later. Because the direct child's death signal fires with the supervisor, the watchdog does not stand down when the child is already gone: it signals whatever is left of the group (a group id is not reused while a member lives), and a child exit is only taken as "left on its own" when the supervisor is still alive 200 ms later. The direct child still gets `PR_SET_PDEATHSIG`. Cost: one helper process per tied child on Linux too.
- New end-to-end test `tests/parent_death_e2e.rs` (Linux and macOS): a supervisor starts `sh -c 'sleep A & sleep B'` tied to it and is SIGKILLed; both sleeps must be gone within three seconds. It fails on 0.5.14 (both sleeps survive) and passes here.

## 0.5.14

- Added `resolve_bundled_app` & `resolve_app_in_bundle` for canonical nested `.app` discovery inside host bundles, rejecting path traversal, symlink escapes, plain files & aliases to host bundle itself. Resolution verifies placement only & never launches a helper.
- Added detection-only `probe_codesign(path, event_sink)`: macOS signature diagnostics use an owned process with twenty-second wait plus bounded cleanup; other platforms return immediately. Signature validity does not establish expected helper identity or authorize notification actions.

## 0.5.13

- Fixed (Windows): `OwnedChild::tree_members` no longer lists a member that has already exited. The member list is read from the job first and the console-host check ran afterwards, so a `conhost.exe` that exited in between was treated as unidentified and kept, and a caller recording survivors saw a false "descendant outlived the child" (`membrane where --json` on windows-2025, publish verify). A member missing from a readable process table, or gone while it is identified, is dropped; the leader's console host is also recognised by its table command line when its image cannot be read. A process table that cannot be read still excludes nothing. Source only: not compiled for a run or run on Windows.

## 0.5.12

- Added `resolve_bundled`, `resolve_bundled_login_item` (with `LoginItemOptions`, an opt-in development fallback to a bare sibling executable, off by default) and `verify_team_signature` (`codesign --verify --strict` against a Developer ID team): the bundled-helper placement and signature checks that lived in `rightkit-credentials`, moved here unchanged. Added `launch_bundle(path, background, env)`: `open [-g] --env KEY=VALUE <app>` through LaunchServices (macOS; `Unsupported` elsewhere).

## 0.5.11

- Fixed: `RestartTracker::request_restart` on an `OnDemand` policy no longer clears the pending demand when the budget is spent. It returns `Exhausted` and keeps waiting, so a later demand, once the rolling window has moved on, gets a `Restart` permit (before, the next call answered `AwaitingDemand` for good). `Automatic` and `Disabled` policies behave as before.

## 0.5.10

- Fixed (Windows): `OwnedChild::tree_members` no longer lists the leader's own console host (`conhost.exe` whose parent is the leader). Windows attaches it to a console leader inside the same job, so a caller recording survivors saw a false "descendant outlived the child" (Pulse membrane g01 on the Dell, 2026-11-05, 3 of 3 runs). A process table that cannot be read excludes nothing. Source only: not compiled or run here; needs a Windows run of Pulse's `e2e_binaries` without its `without_console_host` workaround.

## 0.5.9 (unpublished)

- Removed the no-op `pause_for_test` hook in `unix_child.rs` (test seam). Release behaviour unchanged.

Issues #872, #1116, #737, #592, #694, #403, #741, #819, #1115, #1141, #1281, #555, #557 (support for `rightkit-pty`); #1408 is not fixed (see below). Source only: not compiled or run here; the root integration owns the check batch.

- Added `run_command_capture_secret_stdin(command, Zeroizing<Vec<u8>>, &CaptureOptions)` (#872): the stdin payload is owned by the writer thread and wiped when it ends, on success or failure. The existing runners now carry their stdin in `Zeroizing` too. New dependency `zeroize = "1.9"`.
- Added `RunOutput::pid` (#1116): the leader's pid, recorded at launch. The pid is not yet added to the timeout and cancel errors (`RunnerFailure`).
- Added `ProcessQuery::exe_prefix(dir)` (whole path components; case-insensitive on Windows), `ProcessQuery::arg_containing_ignore_case(needle)` (#737), and `status_with_timeout(command, timeout)` (#737): spawn, wait with a deadline, terminate the tree at the deadline.
- Added `AdoptedIdentity::terminate_tree(grace)` (#592): descendants deepest first, then the root, through the identity-checked `sweep`; refuses this process's own pid. Not a process-group kill: members are the descendants read once before the first signal.
- Added `AdoptedIdentity::children()` (#694): direct children only, with the same start-time guard as `descendants`.
- Added `process_usage_of(pid) -> PidUsage` and `process_usage_of_identity(&AdoptedIdentity)` (#403, #694): resident, private (commit) bytes, CPU seconds, wake-ups and disk figures of another process, plus `thread_count`; macOS `proc_pid_rusage` and `PROC_PIDTASKINFO`, Linux `/proc/<pid>`, Windows `OpenProcess` with `GetProcessMemoryInfo`, `GetProcessTimes`, `GetProcessIoCounters` and a Toolhelp snapshot. An unavailable figure is `None`; an exited pid is `NotFound`; the identity form returns `None` for a pid that changed hands. Added the NDJSON soak sampler `SoakSampler::sample_line` and `run_soak(pid, interval, stop, max_samples, out)` (one JSON object per line, flushed per sample, ends when the process is gone).
- Added `ProcessQuery::exe_ignore_case(path)` and `ProcessQuery::exe_name_ignore_case(name)` (#741): the executable path or file name compared without regard to case on every host, for the "is the other app running" check (`exe` is case-insensitive on Windows only). Counts as a criterion; an empty name or a name with a path separator is `InvalidInput`.
- Added `AdoptedIdentity::request_close()` and `CloseRequest` (#819 item 3). Windows: `EnumWindows` for the top-level windows of exactly this process (identity proved on one open handle, so the pid cannot change hands) and `PostMessageW(hwnd, WM_CLOSE, 0, 0)` to each; `CloseRequest::NoWindow` when it owns none (nothing sent, the caller escalates with `signal(AdoptedSignal::Force)`). Unix: `SIGTERM`. `quit_gracefully` now goes through it, so on Windows it asks the process to close instead of `TerminateProcess` (and returns `Ok(false)` for a windowless process). Deliberate difference from the issue text: `AdoptedSignal::Graceful` itself still terminates on Windows, because `rightkit-agent-server` (`terminate_pid_best_effort`) relies on that for windowless daemons and `SignalResult` has external exhaustive matches (`rightkit-remote-gateway`). New Windows feature `Win32_UI_WindowsAndMessaging`. Needs a Windows run: the Pulse hub quits Claude Desktop through `quit_gracefully` without `taskkill /PID`.
- Added `OwnedCommand::windows_new_console()` (#1115): `CREATE_NEW_CONSOLE` in place of `CREATE_NO_WINDOW` and, in the denied-breakaway fallback, of `DETACHED_PROCESS`; wired through `process_windows::creation_flags`, `in_job_detached_flags`, `configure`, `configure_in_job_detached` and `spawn_windows::spawn`. `windows_hide` clears it. Needs a Windows run: `coderight attach` opens a visible console from a console-less daemon.
- Added `WorkerJournal` (`open`, `record`, `record_child`, `finish`, `reset`), `OwnedCommand::spawn_journaled(&mut journal)` and `recover_journal(path) -> JournalRecovery` (#1141): an append-only, `sync_data`-flushed text journal of worker identities (pid plus start time) and their owner; recovery drops a torn final line, skips corrupt lines, and returns the workers that are still the recorded process, split into `orphans` (owner gone: adopt, or `terminate_orphans(grace)` through the identity-checked `sweep`) and `held` (owner still running). A recycled pid never matches. On Windows `spawn_journaled` creates the child suspended and releases it after its record is durable.
- Added `ChildUsage` (user and system CPU time, peak resident set) read when a child is reaped (#1281): `OwnedChild::resource_usage()`, `OwnedChild::wait_with_usage()`, `ProcessHandle::resource_usage()` and `RunOutput::usage`. Unix: the reap is now one non-blocking `wait4`, so the rusage arrives with the status (the std `Child` is no longer asked to reap; the figures include descendants the child waited for). Windows: `GetProcessTimes` and `PeakWorkingSetSize` on the retained handle after exit. New public field `RunOutput::usage` (struct literals of `RunOutput` outside this crate need it). Needs macOS and Windows runs: a CPU- and memory-heavy child reads non-zero CPU time and peak resident set.
- Added `OwnedCommand::spawn_tokio()` and `OwnedTokioChild` (feature `tokio`, #555): the ordinary contained spawn (suspended Job Object on Windows, process group or session on Unix) with stdin, stdout and stderr as `tokio::process::Child*` (`AsyncStdin`, `AsyncStdout`, `AsyncStderr`), `async wait()`, `async terminate_tree(options)` and a staged kill on drop. The Windows async-pipe decision: the parent ends of this crate's pipes are overlapped named pipes, which tokio adopts with `from_std`, so no bridge thread is needed. `lead_session` already covers the "no unsafe `pre_exec` for `setsid`" part. The tokio dependency gains the `rt` feature.
- Added, for `rightkit-pty` (#557): `OwnedCommand::unix_controlling_terminal(true)` (`setsid`, then `ioctl(0, TIOCSCTTY)`), `OwnedCommand::pre_exec_last(hook)` (`unsafe`, Unix: runs after every hook of this crate, as the last step before `exec`) and `OwnedCommand::windows_pseudoconsole(hpcon)` (`unsafe`, Windows: the child attaches to a ConPTY pseudoconsole through `PROC_THREAD_ATTRIBUTE_PSEUDOCONSOLE`, with no handle inheritance and no standard handles in the startup information).
- Not fixed, #1408 (`spawn_uncontained_detached` intermittently `Ok` for a missing program, macOS): no root cause could be established from source without running it. Read: the pre-exec descriptor sweep only marks close-on-exec and never closes (`process_unix.rs` `Inheritance::exclude`), so it cannot drop std's exec-error pipe; `UnixChild::new` and `require_identity` run only after std's `spawn` returned `Ok`. What remains is std returning `Ok` for a child that died between `fork` and `exec` (the error pipe then closes with no report), for instance from a stray signal to a recycled group, or another thread of the host process closing a descriptor number that std's pipe then reused. A `legion:debugger` run on the Mac host under the gate's parallel load is needed.

## 0.5.8 (unpublished)

- Unit tests and debug-assertion switches removed (Adrian, 2026-11-03: end-to-end tests only; no debug assertions). Release behaviour unchanged.

rightkit#1260 follow-up. Written without compiling or running Cargo; CI builds and runs the Windows tests. 0.5.7 is on crates.io, so this cannot be published under that number: bump `Cargo.toml` to 0.5.8 and re-pin the path consumers' lockfiles in the same push.

- **Fixed (Windows): `terminate_tree_bounded` and `terminate_tree_bounded_with_options` report `ReapOutcome::Exited` only once every process that was in the child's private Job Object when the kill was issued has itself exited**, on top of the 0.5.7 conditions (the root exited and the job's `ActiveProcesses == 0`), within the same absolute deadline. A job drops a process from its accounting when the process's last thread has exited, which can be before the kernel signals the process object and closes its handles, so 0.5.7 could return `Exited` while a swept descendant still held its handles and locks for a few more milliseconds (`owned::tests::bounded_reap_sweeps_descendants_of_an_already_exited_root` failed with "descendant was not swept" on every hosted windows-2025 run that executed it). The call now lists the job's members and opens each one for waiting before it kills (a pid is kept only if `IsProcessInJob` says it is in the job, so a pid recycled between the listing and the open is never waited for), then waits on those process objects before the job-emptiness wait; a held handle pins the process object, so the pid cannot name anything else meanwhile. A listing that fails, a member this process cannot open, and a process created after the listing are covered by the job-emptiness wait only (the 0.5.7 guarantee), never by a wait that could not be made. A process still running at the deadline is `TimedOut`. No signature change; Unix and children without a private job (`spawn_uncontained_detached*`, a failed non-strict assignment) are unchanged.
- Tests (Windows, unit tests in `src/owned.rs`): a held member is not running as soon as the wait on the members returns, and the wait cannot be confirmed while it is alive; a pid that is not in the job (this test process) is not held, with the leader as the control. The existing `bounded_reap_*` tests are unchanged and now rest on the stronger guarantee.

## 0.5.7

rightkit#1260. Published from the Mac under the local-build grant (Adrian, 2026-10-29: "run it, do both").

- **Fixed (Windows): `terminate_tree_bounded` and `terminate_tree_bounded_with_options` report `ReapOutcome::Exited` only once the root has exited and the child's private Job Object holds no active process** (`JobObjectBasicAccountingInformation.ActiveProcesses == 0`), within the same timeout budget. `TerminateJobObject` is asynchronous, so a root's exit did not prove that its descendants were gone, and a caller that read `Exited` as "the tree is gone" could reuse outputs or locks while a grandchild still ran. A job that is not seen empty before the deadline is `TimedOut` (unconfirmed); a job query that fails is returned as `Err`, never read as empty. A root that already exited and was reaped still has its job terminated and its descendants swept before `Exited`. A child with no private job (`spawn_uncontained_detached*`, or a failed non-strict assignment) has no tree to prove and keeps root-exit semantics. Unix is unchanged. Adoption: RustRight pins the legacy crate `rightkit-process` 0.4.0 (the same bounded wait, before the rename), so it gets this fix by moving to `rightkit-child-process` 0.5.7.
- One absolute deadline (an `Instant`, fixed when the call starts) covers every step of the bounded call: the root's reap, the job-emptiness wait and, on Windows, the kill step's wait for a leader that `TerminateProcess` finds already exiting each read what is left of it when they actually wait, so a pause between steps never buys a fresh budget. An empty job counts only when the query that saw it returned by the deadline (seen later, after the last poll overran it or after the thread was descheduled, it is `TimedOut`). The exiting-leader wait is at most 2 s and never past the deadline; unbounded terminations and `terminate_all` keep the 2 s wait.
- Tests (Windows, unit tests in `src/owned.rs`): a live grandchild is gone and the job empty as soon as the call returns `Exited`; a root that exited on its own still has its grandchild swept; a job held non-empty past a 500 ms budget (test fault) is `TimedOut` within 750 ms; a job seen empty only 5 ms after the wait's deadline is not reported empty (control: empty inside the budget is); a refused termination with a 300 ms budget returns within 550 ms, not after the fixed 2 s; a thread stalled 350 ms between the root's reap and the job wait, with the job emptying 20 ms after a 300 ms deadline, gets `TimedOut`, not `Exited`.

## 0.5.6 (unpublished)

ADR-0001 (shared E2E runner), W2-0. rightkit-qa 0.9.0 requires these (`rightkit-child-process >= 0.5.6`). Compiled and tested on Windows (RK Dell) and macOS (RK Mac), 2026-10-24.

- Added `WindowsJob::process_ids() -> io::Result<Vec<u32>>` (Windows): the process ids of every process currently in the job, grandchildren included, read with `QueryInformationJobObject(JobObjectBasicProcessIdList)`. The buffer starts at 32 ids and grows on `ERROR_MORE_DATA` (to the count the OS reports, plus room for arrivals, or doubled), up to 8 queries before it fails. Order is unspecified; the list is a snapshot, so a caller that wants a run's survivors reads it before cleanup and checks each id's identity afterwards. A descendant created with `CREATE_BREAKAWAY_FROM_JOB` in a job that allows it has left the job and is not listed. Additive, no existing signature or behaviour changes; no new re-export (the method rides on `WindowsJob`).
- Added `OwnedChild::tree_members() -> io::Result<Vec<u32>>`: the pids of everything the child left running besides the leader, read without signalling or reaping, so a caller can record survivors before a kill removes the evidence. Windows: every member of the retained job (grandchildren included, also after the leader exited) plus parent-link descendants. Unix: members of the leader's process group while the leader is unreaped, plus parent-link descendants (`descendant_identities`). The leader is never listed; order is unspecified; the list is a snapshot. A listing that fails, or that the host cannot give in full (macOS: more than 256 group members, or `proc_listpids` failing while the group exists), is `Err`, never an empty or partial tree. Platform semantics differ as described: on Windows the whole job, on Unix the group. The rightkit-qa floor that needs it is the release that carries this entry.
- Fixed (Windows): `sweep`, `sweep_descendants` and the other foreign-identity signals no longer report a process that is already exiting as `failed`. `TerminateProcess` fails with `ERROR_ACCESS_DENIED` while a process exits, and the foreign path returned that error (the owned path in `process_windows::terminate` has handled it since 0.3.0). The foreign path now waits on the same handle for up to 2 s and reports the process `Gone` when it exits; any other failure still stands. Found by Legion's CI qualification wrapper, which counted such a descendant as a failed sweep and turned passing lanes into exit 125. Compiled and clippy-clean for `x86_64-pc-windows-gnu` in the cloud session; the Windows run is the publish verify.
- Test: `tree_listing_tests` in `src/owned.rs` (all hosts): an unknown listing is an error, a known one (empty included) passes through.
- Tests (Windows, unit tests in `src/windows_job.rs`, the test binary re-run as a helper assigned to the job): a breakaway spawn inside a no-breakaway job fails with `ERROR_ACCESS_DENIED` (5) and the child never exists (the job lists only the helper); the pid list holds every live member including a grandchild, also through a one-slot first buffer that forces the growth path; an empty job lists nothing.

## 0.5.5 (unpublished)

Orthic-Labs/rightkit#835. Written without compiling or running Cargo; the owner chat compiles and runs the tests.

- **Changed (safety): a spawned child no longer inherits the parent's open descriptors (Unix) or handles (Windows) beyond stdio.** A sandboxed child that inherited a socket or pipe of its parent could use it (Legion's `gradle_sandbox::tests::gradle_bind_only_native_confinement` failed because of it, and `legion-effects/src/unix.rs` carries a temporary gap-filler `pre_exec` that this release makes redundant). Unix: every `OwnedCommand` spawn (`spawn`, `spawn_suspended`, `spawn_uncontained_detached*`, and so the whole `run` family, `launch_app`/`open_url`, `reveal`, `login_shell`) now marks every descriptor above stderr close-on-exec between `fork` and `exec`, after std has wired stdio. Linux uses `close_range(2)` with `CLOSE_RANGE_CLOEXEC` and falls back to an `fcntl` loop; macOS and other Unix use the `fcntl` loop up to the descriptor limit (or the highest descriptor open at spawn, whichever is larger). The hook calls only `fcntl` and `syscall`, never allocates or locks, and never closes a descriptor (std's close-on-exec exec-error pipe stays open until `exec`, so exec failures are still reported). Previously only `inherit_handles_only` swept descriptors; that call sweeps as before and now only marks instead of also closing.
- Added `OwnedCommand::inherit_fd(RawFd)` and `inherit_fds(&[RawFd])` (Unix): keep named descriptors open in the child; unioned with `inherit_handles_only`; a descriptor that is not open fails the spawn with `EBADF`; the parent's flags are not touched.
- Added `OwnedCommand::inherit_all_descriptors(bool)`: the opt-out, unsafe by policy. Conflicts with `inherit_handles_only` and `inherit_fd(s)` (`InvalidInput`).
- Added `SanitizeDescriptors` (Unix) with `sanitize_descriptors(&[RawFd])` for `std::process::Command` and, with the `tokio` feature, `tokio::process::Command`: the same hook for commands the caller builds and spawns itself, which is how Legion's sandbox builds its children. `command_std` and `tokio_support::command` now call it with an empty list on Unix; a later `sanitize_descriptors(&[fd])` restores `fd` (the hook only marks, never closes). `status_inherited_terminal` now applies an empty-list sweep immediately before spawn on Unix, preserving foreground process-group & stdio behavior. It overrides earlier descriptor keep-lists.
- Windows: a command whose stdio and environment are known to the crate (`OwnedCommand::new` not edited through `command_mut`, or one given an explicit `windows_spawn_config`) now takes the native spawn with an empty handle list by default, so the child inherits only its stdio. A bare `from_command`, or `new` edited through `command_mut`, keeps std's spawn, which passes `bInheritHandles = TRUE` with no handle list and so still hands the child every inheritable handle of the parent; use `windows_spawn_config` (or `inherit_handles_only`) for those. std does not use a handle list on its own. Not verified on Windows.
- Tests: `tests/descriptor_sanitation.rs` (Unix): the parent opens a pipe and a socketpair, duplicates one end of each above descriptor 100, and the re-executed test binary reports `fcntl(F_GETFD)` per number; absent by default and present only when named, through `OwnedCommand` (`run_command`, `spawn`, detached), `command_std`, plain std and tokio commands, with stdio round-trip checks, the opt-out, the conflict error, `EBADF` for an unopened listed descriptor, unchanged parent flags and exec-failure reporting. `tests/handle_inheritance.rs` gains the default and opt-out cases for both hosts.
- **Fixed (performance): the non-Linux descriptor sweep no longer scales with RLIMIT_NOFILE.** The child-side `fcntl` loop was bounded by `max(sysconf(_SC_OPEN_MAX), highest open + 1)`, hundreds of thousands of calls per spawn at a large limit (8.6-11 ms per spawn at the broker's limit, 118 ms at `ulimit -n 1048576`). The bound is now the highest descriptor listed in the parent (`/proc/self/fd`, `/dev/fd`) plus a margin of 256, computed before the fork; the limit is used only when no listing works, capped at 65536. Linux keeps the O(1) `close_range(CLOEXEC)`. Race: a descriptor another thread opens between the listing and the fork, above the bound, is not swept. For `SanitizeDescriptors` commands the bound is taken at registration; new `SanitizeDescriptors::refresh_sanitized()` re-lists immediately before `spawn()`/`output()`/`status()` (a bare spawn later uses the larger of the registration-time bound and the last published one). Tests: `tests/sweep_cost.rs` (50 spawns at a 65536 soft limit, best-of-N against a std `Command`), and the stale-bound scenario in `tests/descriptor_sanitation.rs`.
- Version: 0.5.5, not 0.6.0. No signature changes and every workspace pin is a `^0.5` caret with `path`, so a patch keeps them all resolving and needs no re-pin; the changed default moves only in the safety direction, and the way to keep an inherited descriptor is documented above.

## 0.5.4 (unpublished)

- **Fixed (PK02-1): runners fail closed on incomplete capture:** `run`, `run_with_stdin`, `run_command`, `run_command_capture` & `run_streaming` refuse incomplete capture. Missing EOF after the drain budget is `Err(TimedOut)` with `RunnerPhase::Drain`, even after leader exit, cancellation or execution timeout. Intentional capture-cap truncation still drains through EOF & can succeed. Streaming callbacks can receive partial bytes before an error; they do not certify a complete response.
- Added `CaptureOptions` & `run_command_capture` for configured raw first-N stdout/stderr capture with an optional execution timeout (`None` by default), per-stream caps, window policy & configurable drain grace. Existing finite `RunOptions` signatures stay intact.
- Added `RunnerFailure`, `RunnerPhase` & `LeaderTermination`, carried inside `io::Error` & available through `RunnerFailure::from_io`. Failures distinguish pre-spawn `Spawn/NotStarted`, post-spawn setup/read/write/wait/termination phases & drain/cleanup failure. Leader certainty is independent of escaped descendants & EOF. The outer error preserves `kind()` but no longer exposes `raw_os_error()` on wrapped runner errors; inspect `source_io_error().raw_os_error()` for the original code.
- Added `StreamOptions::drain_grace` (default 2 s). Post-exit callback time is excluded from this budget so slow consumers do not discard backpressured output. EOF & reader shutdown are required for successful capture.
- Bounded runner termination/reap & partial-spawn cleanup to at most 5 s per cleanup observation, preserving stricter caller partial-cleanup bounds. Unobserved reap returns `Cleanup/Unconfirmed`; partial-spawn cleanup uses an exclusive eventual reaper. Unix identity rejection, macOS parent-watch setup failure & native Windows post-create failure use the same finite runner cleanup policy. Ordinary `OwnedCommand`, detached & explicitly unlimited execution policies are unchanged.
- Added `status_inherited_terminal(&mut std::process::Command)` for inherited terminal stdio/process-group behavior & unlimited wait, without containment, capture or new console flags. It returns standard-library errors unchanged.
- Regression sources cover slow callback backpressure, EOF refusal with surviving Windows breakaway holders, typed launch/cleanup errors, refused-reap budgets, optional raw capture & inherited terminal stdio/group behavior. Native verification belongs to the release gate.

- Added: per-thread usage for finding what causes wake-ups (RightKit R7, Windows wake-up overages). `process_usage_with_threads()` returns a `ProcessThreads` (the `ProcessUsage` plus a `Vec<ThreadSample>`: thread id, creation time, wake-up count, CPU seconds, thread name, Win32 start address), and `observe_idle_with_threads(duration)` returns an `IdleThreadObservation` (the same `IdleObservation` plus `ThreadDeltas`). `thread_deltas(start, end)` is the pure delta math: threads are matched by `(thread_id, started)` so a reused id is a new thread, a thread born in the window counts whole, a thread that exited is listed in `exited` (never an error), and a counter that went backwards counts as zero; `ThreadDeltas::result_lines(elapsed, top)` prints the top threads as `RESULT thread_wakeups_summary ...` and `RESULT thread_wakeups rank=..` lines, which the runtime-budget gate ignores (it reads only the `RESULT budget` line). On Windows the per-thread `ContextSwitchCount` values come from the same process-table read as `wakeups_total`, so their sum is exactly the total (`ProcessThreads::thread_wakeups_sum`), and listed deltas minus the exited threads' counts at the first snapshot equal the process delta. Names come from `GetThreadDescription`, start addresses from `NtQueryInformationThread(ThreadQuerySetWin32StartAddress)`, both read after the snapshot through a handle that is always closed; a thread gone or replaced by then keeps `None`. macOS (`PROC_PIDLISTTHREADS`, `PROC_PIDTHREADINFO`) and Linux (`/proc/self/task`) list thread ids and names only: their wake-up counter is not per thread, so it is `None`. Additive: `process_usage`, `ProcessUsage`, `observe_idle` and `IdleObservation` are unchanged, and the Windows `process_usage` figure is computed as before. Written without compiling or running Cargo; CI builds and runs the tests.

## 0.5.3 — 2026-10-20

- Added: breakaway on a caller-built Windows job, and on the current-process job (CodeRight B-1). `WindowsJobBuilder::allow_breakaway(bool)` sets `JOB_OBJECT_LIMIT_BREAKAWAY_OK` (explicit only: a member leaves the job only by creating a process with `CREATE_BREAKAWAY_FROM_JOB`, everything else stays contained). A caller-built job has no silent mode (the staged `allow_silent_breakaway` was removed before publication: no consumer, and silent breakaway is forbidden for new job-level use). New `WindowsJob::contain_current_process_with(WindowsJobBuilder)` installs the leaked kill-on-close job with those options (and the active-process and memory caps), so a daemon can contain its descendants and still launch a replacement with `CREATE_BREAKAWAY_FROM_JOB` that outlives it. `contain_current_process()` now delegates with the default builder and is unchanged: full containment, no breakaway. Default builders are unchanged. Additive: no existing signature or behaviour changes. README: `kill_on_parent_exit` documented as a Windows no-op (job containment covers it).
- Added: `run_command(OwnedCommand, input, &RunOptions)` — the bounded runner for a caller-configured command (env, cwd); `run`/`run_with_stdin` delegate to it unchanged (CutRight gap 6).
- Added: `run_streaming` — live raw stdout chunks and CR-aware stderr lines on the caller's thread, cancel predicate, timeout, bounded tails, bounded tree kill and reap (ScrapeRight G6).
- Fixed: `run`, `run_with_stdin`, `run_command` and `run_streaming` no longer return `Ok` with incomplete output when a pipe read or shutdown fails. After the reader threads are joined, each capture's stored error (`NativeOutputCapture::take_error`) is taken and returned as an `io::Error` that keeps the original `ErrorKind` and names the stream (`stdout capture failed, output is incomplete: ...`). Both streams are always taken before returning. No new error type or variant.
- Fixed: the bounded runners now deliver stdin and capture stdout/stderr for a configured command on the native Windows spawn path (`inherit_handles_only` with an explicit or automatic `WindowsSpawnConfig`). They used to replace only `std::process::Command`'s stdio, so an allowlisted spawn followed the config instead (default config: input dropped, empty captures), and their own `command_mut` call cleared an automatic config. One crate-private request (`OwnedCommand::pipe_stdio`) is now applied inside `spawn` to the std `Command` and to the native config together, after every caller edit, so a later `command_mut` cannot undo it. Environment, working directory, raw arguments and the job, token and handle-allowlist settings are unchanged. No API change.
- Tests: the bounded runners are covered end to end on Windows (PK02/Q4, adversarial review R8), not only on Unix. The `src/run.rs` unit tests re-run the test binary as a helper (a test that does nothing unless `RK_RUN_HELPER` or an `rk-run-helper=` argument arms it) that plays a leader and a holder: the holder inherits the leader's stdin, stdout and stderr, never reads stdin and sleeps, either inside the job (a descendant the runners must take down) or, with `windows_allow_breakaway(true)` and `CREATE_BREAKAWAY_FROM_JOB`, outside it (the counterpart of the Unix `setsid` holder). Every wait is bounded and every survivor is killed by an identity-pinned pid. New Windows cases: `run_with_stdin` and `run_command` round-trip 1 MiB through an echoing child while an in-job holder keeps the pipes, and the holder is gone on return; the same through `run_streaming` with `StreamOptions::input` (full 64 KiB stdout tail); a child that exits without reading 1 MiB is a normal early exit through `run_with_stdin`, `run_command` and `run_streaming` (status 7); a breakaway holder does not hold `run_command` past the leader's exit (2 MiB unread, the call returns inside its bound, no writer thread, and the holder later reads to end of input having received only what was already buffered, which proves the write end was closed), nor `run_command` and `run_streaming` past their timeouts (`timed_out`, no writer thread, holder still alive); `run_with_stdin` refuses a descendant's breakaway request (`ERROR_ACCESS_DENIED`), which is why it has no surviving-holder case; `run_streaming` cancelled on the first marker chunk ends the whole tree, leader and in-job grandchild checked by pid; a 4 MiB stderr flood through `run` with a 64 KiB cap and a 3 MiB flood through `run_command` with the default cap keep exactly the first `cap` bytes, report `truncated` and the full `total_bytes`, and let the child finish; a 400,000-line stderr flood through `run_streaming` delivers every line in order and keeps only the 1 KiB tail. Test code only: no production change.

## 0.5.2

Issue bogusyogi/rightkit#480. The `process_table` tests pass on macOS arm64; Windows is verified on the Dell before publication.

- **Fixed: `run_with_stdin` could outlive its deadline** (adversarial review R5). The stdin writer thread was joined unconditionally, so a grandchild that left the process group or session holding the read end of stdin without reading it left the writer blocked on input larger than the pipe, after the leader had exited or the tree had been killed. After the tree is down the writer now gets 500 ms to finish and is then cancelled, repeatedly, for up to 2 s, and joined: on Unix the parent's write end is non-blocking and polled every 50 ms (a failure to switch modes is an error, never a blocking fallback); on Windows the write is chunked and aborted with `CancelIoEx`. Every `Ok` return leaves no writer thread and no open write end behind, so nothing is delivered afterwards. If the writer cannot be stopped within the bound, `run` fails with `ErrorKind::TimedOut`; an earlier failure (output capture, waiting on the child) runs the same bounded cancel and returns its original error. In either case a thread can remain: on Unix the write end lives in shared state and the parent closes it before returning, so the thread (if still alive) can deliver nothing and ends on its next step; on Windows the writer thread may still be alive and blocked in a write, still owning the write end, with its cancel flag set (the parent cannot close a handle under a pending write; repeated `CancelIoEx` is expected to prevent this). BrokenPipe stays a normal early exit; other write errors still return `Err`. No API change.

- **Published here: `command_std` and `tokio_support::command`** (no-window command builders), which were on main after 0.5.1 without a version bump.

- **New: `process_table()` and `ProcessEntry`** (pid, parent pid, full command line, working set in bytes): one cross-platform snapshot of the process table that replaces shelling out to `ps` and to PowerShell `Win32_Process`. Linux reads `/proc/<pid>/stat`, `statm` and `cmdline`; macOS uses `proc_listpids`, `proc_pidinfo` (`PROC_PIDTBSDINFO`, `PROC_PIDTASKINFO`) and the `KERN_PROCARGS2` sysctl; Windows uses a Toolhelp snapshot, `GetProcessMemoryInfo` and `NtQueryInformationProcess(ProcessCommandLineInformation)`. A field the caller may not read (another user's, protected or exiting process, a kernel thread) is `None`; one unreadable process never fails the scan. Other hosts return `ErrorKind::Unsupported`. No new dependencies or features, nothing held between calls. Additive; `ProcessEntry` is `#[non_exhaustive]`.

## 0.4.3

Issue #271. Written without compiling or running Cargo here; CI builds and runs the tests.

- **New: `OwnedCommand::spawn_suspended`, `OwnedChild::resume`, `OwnedChild::is_suspended`** (Orthic-Labs/rightkit#292, RustRight start gate). On Windows the child is created `CREATE_SUSPENDED`, assigned to its Job Object, and then held: it runs nothing until `resume()`, so a caller can persist its identity first. `resume` is idempotent, retryable after an error, and releases through the primary thread handle (or by thread enumeration for a std-spawned child). Dropping a never-resumed child terminates it. On Unix `spawn_suspended` is `spawn` and `resume` is a no-op returning `Ok`. Detached spawns are unaffected. Additive. Written without compiling or running Cargo.
- **New: `PowerAssertion::acquire(reason, PowerKind)`**, a keep-awake guard released on drop. `PowerKind::System`
  prevents idle system sleep; `SystemAndDisplay` also keeps the display on. Windows: `SetThreadExecutionState` on a
  holder thread that lives as long as the guard (the state is per thread). macOS: an IOKit
  `IOPMAssertionCreateWithName` assertion (`PreventUserIdleSystemSleep` or `PreventUserIdleDisplaySleep`), visible in
  `pmset -g assertions`. Other hosts return `ErrorKind::Unsupported`. New Windows feature `Win32_System_Power`.
- **New: `ProcessPriority::Efficient`** (the enum was already `#[non_exhaustive]`). Windows: below-normal priority class
  plus EcoQoS (`PROCESS_POWER_THROTTLING_EXECUTION_SPEED` via `SetProcessInformation`, applied while the child is still
  suspended, best effort). macOS: nice 10 plus `QOS_CLASS_UTILITY` set between fork and exec (advisory; whether the
  class survives exec is to be confirmed on a Mac). Other Unix: nice 10.
- **Fixed: `spawn_uncontained_detached` on Windows inside a job that denies breakaway** (Orthic-Labs/rightkit#339).
  `CREATE_BREAKAWAY_FROM_JOB` fails with `ERROR_ACCESS_DENIED` there, so the launch used to fail. It now retries once
  as `DETACHED_PROCESS | CREATE_NEW_PROCESS_GROUP` (no breakaway, same stdio and handle allowlist) and the child stays
  inside the caller's job. **New: `OwnedChild::stayed_in_parent_job()`** reports that case (false everywhere else,
  including all of Unix). **New: `OwnedCommand::spawn_uncontained_detached_strict()`** never falls back and returns a
  `PermissionDenied` `io::Error` wrapping the new `BreakawayDenied` type. Unix unchanged. Additive. Written without
  compiling or running Cargo; the version stays 0.4.3 because 0.4.3 is not yet published (crates.io has 0.4.1).
- **New: Windows `wakeups_total` in `usage::process_usage`.** It is the sum of `ContextSwitchCount` over the live
  threads of the current process, read with `NtQuerySystemInformation(SystemProcessInformation)` (buffer grown on
  `STATUS_INFO_LENGTH_MISMATCH`, entries and thread array bounds-checked, `None` on any failure or layout mismatch,
  64-bit only). A thread is switched in once per wake, which matches the macOS meaning, so `observe_idle` and the
  `RESULT budget` line print a numeric `wakeups_per_s` on Windows and the release gate can record it. A thread that
  exits takes its count with it, so a sample can dip when threads end. New Windows features
  `Wdk_System_SystemInformation` and `Win32_System_WindowsProgramming`. Additive. Written without compiling or running Cargo.
- **Item 4 of #271 (macOS parent-death tie) is already delivered** by 0.4.2: `kill_on_parent_exit(true)` arms a kqueue
  `NOTE_EXIT` watchdog on macOS. Nothing further was added for it.

## 0.4.2

Issue #171. Written without compiling or running Cargo here; CI builds and runs the tests.

- **New: `terminate_all_owned(TerminationOptions) -> TerminateAllReport` and `owned_count()`.** A process-wide list of
  owned children (weak references; every `OwnedCommand::spawn`, never detached ones) lets a shutdown path stop them
  all without an app-kept list. Unix: SIGTERM to every group, one shared grace, SIGKILL to every group, bounded reap
  (2 s total); every signal goes through `UnixChild::signal`, so a reaped or recycled pid is never signalled
  (reported `already_gone`). Windows: each retained job and process is terminated (no graceful stage; the job is now
  an `Arc` inside `OwnedChild` so the list can hold a `Weak`, with unchanged close-with-the-child behaviour). The
  `OwnedChild` values stay valid. Dropping an `OwnedChild` removes it from the list.
- **New: `OwnedChild::terminate_tree_deep(options) -> TreeTermination { status, descendants }`.** On-demand tree
  termination without terminate-on-drop, for `spawn_uncontained_detached` children (which `terminate_tree` only
  signals directly) and ordinary ones: descendants' identities are recorded while the leader is proven, the leader's
  whole group gets TERM, the grace, KILL (Unix; a detached child leads its own session), the leader is reaped, then
  the recorded descendants are swept by identity, leaves first (the only path for a detached child's descendants on
  Windows). `Drop` behaviour is unchanged.
- **New: `kill_on_parent_exit` works on macOS.** A watchdog process (double fork, `setsid`, `kqueue` with
  `EVFILT_PROC | NOTE_EXIT` on the supervisor and the child) sends SIGTERM to the child's group when the supervisor
  exits however it exits, and SIGKILL after 2 s; it exits when the child does. `spawn` returns after the watchdog is
  armed and kills the child and fails otherwise. Differences from Linux: whole-process trigger (not the spawning
  thread), group-wide with KILL escalation, one helper process per tied child, a short untied window between spawn and
  arming, and a final signal that names the pid after the owner died. The helper never waits on or reaps a process
  (the problem that removed the earlier helper). Other Unix hosts still return `Unsupported`.
- **Tests.** `tests/owned_tree_control.rs` (list, shared grace, detached untouched, drop leaves the list, deep
  termination of detached and ordinary trees, repeat call); `tests/parent_death.rs` now runs on macOS too, plus a
  SIGTERM-ignoring child (macOS) and 20 tied children that exit at once (arming race).
- **New: sweep by executable path and command line (item 4 of #171).** `ProcessQuery` (`exe(path)`, `arg(token)`,
  `arg_containing(needle)`; all set criteria must hold, at least one is required, empty values are `InvalidInput`),
  `find_processes(&query) -> Vec<MatchedProcess>` (no signal; newest first) and
  `sweep_matching(&query, &MatchSweepOptions { grace, dry_run }) -> MatchSweepReport { matched, dry_run, sweep }`, which
  stops the matches through the existing identity-checked `sweep`. `MatchedProcess` carries the `AdoptedIdentity`, the
  executable and, when the query had an argument criterion, the command line. Sources: Linux `/proc/<pid>/exe` and
  `cmdline`; macOS `proc_pidpath` and the `KERN_PROCARGS2` sysctl; Windows `QueryFullProcessImageNameW` and
  `NtQueryInformationProcess(ProcessCommandLineInformation)` (Windows 8.1+; the raw line is split with the C runtime's
  rules). Safety: only processes of the current user (uid, or token user SID); never this process or its ancestors;
  each candidate is described before and after its command line is read and kept only if the start time agrees; an
  unreadable executable or command line never matches; a pid that changed hands before the signal is refused
  by the sweep. Limits: a process that `exec`s another program between the scan and the signal keeps its identity; a
  program that rewrites its argument area is matched on the rewritten text; Linux `... (deleted)` executables do not
  match. Tests: `tests/sweep_matching.rs` (marked child found, dry run, exe AND marker, exact token, sweep stops only the
  marked child, no match, refused empty query, self never matched) and unit tests in `src/foreign/scan.rs` (argument
  matching, ancestor walk, Windows command-line splitting, `KERN_PROCARGS2` parsing).

## 0.4.1

- **New: `OwnedChild::wait_then_kill(grace)`.** Like `wait_or_kill` but without the opening SIGTERM on Unix: the leader gets the whole grace period to exit on its own (for example on stdin EOF), then the tree is killed. On Windows it is the same as `wait_or_kill`. `rightkit-agents` `Session::shutdown` uses it, so a CLI that exits cleanly on EOF is no longer raced by SIGTERM.

- **Caller-settable process priority (additive, issue #129).** `OwnedCommand::process_priority(ProcessPriority)` selects
  `ProcessPriority::Normal` (the default, which adds nothing to the spawn), `BelowNormal` or `Idle`; the enum is
  `#[non_exhaustive]` and re-exported from the crate root. On Windows, `BelowNormal` adds `BELOW_NORMAL_PRIORITY_CLASS` and
  `Idle` adds `IDLE_PRIORITY_CLASS` to the creation flags, composed with the suspension or breakaway flag and `CREATE_NO_WINDOW`,
  which are never dropped; the allowlisted spawn path gets the same class. On Unix, the child raises its nice value to at
  least 10 (`BelowNormal`) or 19 (`Idle`) between fork and exec with `setpriority`; a value already at or above the floor is
  left alone, so no privilege is needed. Applies to detached spawns too. Tests: flag composition (`process_windows.rs`,
  Windows only: default unchanged, class added without dropping console, suspension or breakaway flags, distinct classes),
  nice floors and the default and setter (`owned.rs`, both platforms). Written without compiling or running Cargo here;
  CI builds and runs the tests.

- **Setuid children spawn on macOS (fix, issue #105).** `OwnedCommand::spawn` no longer refuses, and kills, a child the
  kernel will not describe because it is setuid or setgid (`/bin/ps`, `login`, `sudo`): `proc_pidinfo` returns zero bytes
  with errno 0 for those, which was read as "the child cannot be identified". The spawn now checks that the pid exists
  (`kill(pid, 0)`; `EPERM` counts) and, if so, records the child as opaque instead of missing. Actions by pid on an opaque
  child rest on the unreaped-child rule (the kernel is asked whether the pid is still our child before every signal and
  wait, as before) plus a parent check if the process becomes readable. A pid that does not exist at spawn is still refused,
  and every other identity check is unchanged. Limit, unchanged by the OS: an unprivileged parent cannot signal a
  setuid-root child (`EPERM`), so `terminate_tree` and `kill` on such a child report that error; waiting for it works.
  Tests (`identity_tests.rs`): opaque check against the parent, missing still refuses, `/bin/ps` spawn and reap on macOS.
  Follow-up: the GitHub macOS runner answers `proc_pidinfo` for a setuid child with an error (not zero bytes), which still
  read as "unidentified". An error from the description now also yields an opaque child when the pid is proven to exist
  (`kill(pid, 0)`), and the opaque proof treats a refused read as still unreadable. A pid that does not exist is still refused.
- **Byte-exact bounded output capture (additive, issue #120).** `OutputCapture::capture(reader, max_bytes)` drains a
  child's stdout (or any stream) on a thread into `CapturedOutput { bytes, truncated, total_bytes }`: the first
  `max_bytes` bytes unmodified (trailing newline and non-UTF-8 bytes kept), the rest read and discarded so the child never
  blocks on a full pipe. `try_capture`, `snapshot`, `finish`, `finish_within(timeout)`, `is_finished`, `take_error`;
  `read_bounded(reader, max_bytes)` is the blocking form. `StderrTail` is unchanged. Tests: unit tests in `capture.rs`,
  real-child tests in `tests/output_capture.rs`.
- **tokio helpers behind the optional `tokio` feature (additive, issue #121).** `NoWindow::no_window()` (and the public
  `CREATE_NO_WINDOW` constant) hides the console on Windows for `std::process::Command` always and for
  `tokio::process::Command` with the feature; a no-op elsewhere. With `--features tokio`: `tokio_support::terminate_tree(&mut
  tokio::process::Child, TerminationOptions)` is an async staged kill (Unix: `SIGTERM` to the group, grace, `SIGKILL`; the
  group is signalled only when the child leads it, otherwise descendants are swept by identity; Windows: descendants then
  the child, no graceful stage) and `tokio_support::terminate_process_group(pgid, options)` (Unix) does the same for a
  group id with no `Child`. Not built in: a session sweep by `getsid`. The feature adds `tokio` (`process`, `time`) as an
  optional dependency only. Tests: `tests/tokio_support.rs` (run with `--features tokio`), `no_window.rs` unit tests.
- **Priority tests and docs (issue #129 follow-up).** One real-spawn test per platform (Windows `GetPriorityClass`, Unix
  `ps -o ni=` at or above the floor); `ProcessPriority::Normal` is documented as "inherit the parent's class or nice
  value", not a reset to normal.

## 0.4.0

Renamed from rightkit-process; 0.3.3 remains published under the old name.

- **M3 environment policy (additive).** `OwnedCommand::env_allowlist_with_defaults(extra)` clears the inherited environment and keeps `DEFAULT_ENV_ALLOWLIST` plus the consumer's own names (a model-cache location, for instance); `OwnedCommand::env_is_cleared()` reports whether an allowlist cleared it (on every platform; the field was Windows-only). Gotcha now documented: `env_allowlist` starts from an empty environment, so call it once. Tests: `tests/env_policy.rs`. Not compiled when written (CI-only).
- **M3 restart policy: consecutive-failure cap and reset-on-ready (additive).** `RestartPolicy::with_consecutive_failures(cap, cooldown)`
  limits restarts granted in a row without a ready: at the cap the next restart waits `cooldown` instead of the exponential backoff and a
  new count starts; a zero cooldown returns `Exhausted`. The rolling-window budget is still checked first. `RestartTracker::ready(generation)`
  clears the consecutive count (a stale generation changes nothing); `RestartPolicy::with_reset_budget_on_ready()` makes it also clear the
  rolling budget (HeardRight's reset-on-ready). Defaults are unchanged, so existing policies behave as before. New `ConsecutiveFailures`,
  `RestartTracker::consecutive_failures`. Tests: `tests/restart_health.rs` (cooldown, zero-cooldown end, ready reset, stale-generation
  ready, zero cap refused). Not compiled when written (CI-only).

Additive; no version bump. Owner-gap lane M5 (items M5-O1, M5-O4, M5-O5, M5-O7). Written without running Cargo
(CI-only); the new code and tests were read for macOS and Windows cfgs but have not been compiled or run.

- **`reveal` module (M5-O1): reveal or open a file or folder through `OwnedCommand`, inside caller-supplied roots.**
  `reveal::reveal` / `reveal::open` (and `launch`, `launch_command`, the pure `plan`) start `open -R` (macOS),
  `explorer.exe /select,"<path>"` (Windows) or `xdg-open` on the parent folder (other Unix). The path is
  canonicalised and must lie inside a `PathScope` root (symlink, `..` and prefix-sibling escapes are refused with
  `PermissionDenied`; an empty scope is refused at construction). `open` also refuses files the system would run
  (executable bit, `.app`, `.bat`, `.lnk`, `.sh`, and similar). The helper is detached, with a null stdio and an
  allowlisted environment. Tests: scope and escape refusals (`tests/reveal_scope.rs`, unit tests).
- **`AdoptedIdentity` (M5-O4): identity for a pid this crate did not spawn.** Identity is pid plus start time
  (`StartToken`); the executable path is recorded for the caller but not compared, because a process that `exec`s keeps
  its pid and start time (commit b698ff37). `verify` and `signal(AdoptedSignal)` refuse a pid that now names another
  process (`SignalResult::IdentityMismatch`, nothing sent), report `Gone`, and never signal this process.
  `from_recorded` rebuilds a persisted identity; `AdoptedProcess::identity` bridges from the existing type, which still
  has no terminate method. Windows checks and terminates through one handle. Tests: identity-mismatch refusal by start
  time; a changed executable with the same start time is still the same process (`tests/adopted_identity.rs`).
- **Descendant enumeration and sweep (M5-O5).** `AdoptedIdentity::descendants`, `OwnedChild::descendant_identities`,
  `sweep(&[AdoptedIdentity], grace)` and `sweep_descendants(root, grace)` (graceful signal, bounded wait, forced
  signal; a target whose identity changed is `refused`). Descendants must be listed while their parent is alive.
- **Bounded termination on `Drop` (M5-O7).** Dropping an owned `OwnedChild` used to run the unbounded
  `terminate_tree`. It now kills at once and waits for the reap at most `drop_reap_timeout` (default
  `DEFAULT_DROP_REAP_TIMEOUT`, 2 s; `set_drop_reap_timeout`, `Duration::ZERO` for no wait); an unreaped leader is
  reaped by a background thread on Unix. Behaviour change only for a leader that does not die within the bound.
  Tests: `tests/drop_bounded.rs`.
- Not done, by decision: M5-O2 (Swift owner), M5-O6 (OS-tool wrappers), M5-O8 (release-time executable pinning); M5-O3
  (macOS parent-death) is a design note only, see the lane evidence file.

Published version number: this release changes or removes public items, so it is a breaking release under Cargo's rules for 0.x versions. It was developed as 0.3.4, which was never published; everything under the 0.3.4 heading below ships in 0.4.0. `PidProof` and the Windows tolerant-detach API are gone, `OwnedChild::child()` returns `UnixChild` on Unix, and `kill_on_parent_exit` is refused at spawn off Linux.

- **`StderrTail::finish_within` never joins the drain thread (two comparative reviews, 2026-10-12).** It waits, up to
  the timeout, for the thread's body to signal its end and returns what was captured; it does not join. Two ways a join
  could outlast the timeout were found: the first candidate joined as soon as the body signalled, while the caller's
  `map` and `on_line` are dropped after that signal; and 0.3.3 (and the first fix) joined once `JoinHandle::is_finished`
  was true, which can be true while thread-local destructors registered by those callbacks still run. Either way a
  destructor waiting on a lock the caller held made a bounded call wait for ever. The tail is complete without a join:
  every line is retained before the signal. `finish` (unbounded) still joins. Test:
  `finish_within_returns_while_the_callback_is_still_being_dropped`; the thread-local case has no test.

**Reduced candidate: mechanisms added after the published 0.3.3 were removed where a read found them
unsafe or their contract is not demonstrated by a test in this crate.** Five reads of this crate did
not converge because each fix added a platform mechanism that had not run, and the next defect was
inside it. What was removed is listed here with the reason; each item is restored to what 0.3.3 did.
None of the removed items was ever published, so removing them is not a break.

Removed:
- **Exit-event-driven reaping** (the `ExitWatch` that decided when to reap, its raw-pid
  `waitid(WNOWAIT)` fallback thread, `ExitWatch::wait_all`, and the blocking reap that followed an exit
  event). Reasons: a registration that answered `ESRCH` was read as "already exited" although XNU hides a
  process from registration before it is waitable, so a bounded wait entered a blocking reap holding the
  shared lock and outlived its deadline; and a failed pipe or thread allocation made an independent wait
  block `kill` and `terminate_tree` behind that lock. Replaced by the 0.3.3 contract: every wait on a shared
  child is a loop of non-blocking `try_wait` looks (the non-reaping `waitid(WNOHANG | WNOWAIT)` for
  `wait_exited*`), each under the lock and released at once (the exceptions are listed below), sleeping 5 ms
  between looks as 0.3.3 did. The kqueue `NOTE_EXIT` /
  pidfd descriptor remains **only as a wake-up hint**: a sleep on it ends early at the exit, never lasts
  past the caller's deadline or 1 s, and decides nothing; the look after it does. When it cannot be opened
  the wait polls at 5 ms. An unbounded `ProcessHandle::wait` releases the lock while it sleeps. A child
  still holds one extra descriptor for the hint. Waiting threads wake about once a second with the hint and
  about 200 times a second without it, for as long as the child lives.
- **Linux pidfd signalling and pidfd proof** (`pidfd_send_signal`, `Origin::Unavailable` on pidfd hosts).
  Linux now uses the same `/proc/<pid>/stat` identity proof as macOS, so there is one proof to reason
  about.
- **The macOS parent-death helper** (a forked helper process, its pipes, its kqueue, its descriptor sweep,
  its release protocol and its identity-checked reap) and `UnixChild`'s helper field. A reap of the helper
  could take another child's exit status once its pid was collected elsewhere and reused, and the
  ownership that would make it safe was not established simply. `OwnedCommand::kill_on_parent_exit` stays
  for Linux (`PR_SET_PDEATHSIG`, SIGTERM to the direct child, keyed to the spawning thread); on macOS and
  other Unix hosts it now fails the spawn with `ErrorKind::Unsupported` before anything is started.
  Nothing in this repository calls it.
- **`PidProof`** (public, Unix) and its use for a PTY child: it had no test in this crate, and its
  `wait_exit` reported a hint that its only caller took as "reap returns at once", the blocking-reap
  pattern above. `rightkit-sandbox`'s `PtySession` returns to polling `try_wait` as in 0.3.3 (an edit
  in that crate).
- **The macOS post-fork descriptor listing** in `inherit_handles_only` (`PROC_PIDLISTFDS` with `mmap` in
  the forked child). `Inheritance` is exactly the 0.3.3 code again, with its bound taken before the fork.
  See "Known limits" in the README.
- **Windows** `OwnedCommand::spawn_detached_tolerating_denied_breakaway` and `DetachedBreakaway`: the
  denied-breakaway branch that defines the feature has no test. `spawn_uncontained_detached` is unchanged
  and still fails closed.
- Tests of the removed mechanisms: `tests/atfork_handlers.rs`, `tests/spawn_ready.rs`,
  `tests/high_descriptor.rs`, the macOS cases of `tests/parent_death.rs`, the helper and descriptor-sweep
  tests in `src/process_unix.rs`, the exit-watch wake-up-count tests.

Changed (Unix) beyond the restorations:
- The macOS refusal of a group signal (`EPERM` while the last members are mid-exit) is retried for at
  most 300 ms **outside** the child lock (`OwnedChild` releases it between attempts), not inside it.
- The tree-wide grace of `terminate_tree*` lists the group every 5 ms (macOS `proc_listpids`, Linux
  `/proc`) until nothing but the exited, unreaped leader is left. It no longer opens a descriptor per
  group member.

Where the shared child lock is still held across a wait or a long action, stated precisely (README
"Where the shared lock is held", `unix_child` module docs) and not changed, because none is a bounded wait
that enters a blocking reap and only the first can hold a deadline-bearing caller back:
- `wait` through the `OwnedChild::child()` guard. The caller holds the lock by holding the guard, so a
  bounded wait on a clone, a `kill`, `terminate_tree` or `Drop` on another thread queues behind it. The
  caller chose that, and 0.3.3's `std::process::Child::wait` through the same accessor did the same. The
  wait itself reaps only with non-blocking looks. Use `OwnedChild::wait`, `wait_timeout` or a
  `ProcessHandle` where anything else must stay live.
- Failed-spawn cleanup with no timeout and the `rightkit-partial-reap` thread. Both wait under the lock, as
  in 0.3.3, on a child that only the spawning thread (then the reaper) can reach: the partial `OwnedChild`
  was never returned and no `ProcessHandle` was cloned from it.
- `OwnedChild::while_unreaped`, which holds the lock for as long as the caller's closure runs. New since
  0.3.3; `rightkit-sandbox` passes a descendant sweep with a 200 ms grace.
The `rightkit-detached-reap` thread (a detached child's eventual reap) makes non-blocking looks and releases
the lock between them. Waiting threads wake about once a second with the hint and about 200 times a second
without it for as long as the child lives.

Known limits, stated in the README and in `identity`, not closed here:
- Unix: the identity proof and the call it guards are two steps; foreign code that reaps our child in
  that gap, and a replacement that takes the pid there, defeats it for one call. The identity is read
  just after spawn, not by it.
- Windows: handles raised for inheritance by `inherit_handles_only` can reach a process created by code
  outside this crate (a plain `Command::spawn`). Not addressed and not verified on Windows.
- macOS: `inherit_handles_only` closes descriptors up to a bound taken before the fork (0.3.3).

Kept from earlier unreleased work, each covered by a test in this crate:
- Fixed (Windows, fourth read finding 6, partial): an ordinary spawn could run while an allowlisted spawn
  (`inherit_handles_only`) had the caller's handles raised for inheritance. Both spawn paths of this crate
  now take one lock that covers raising the flags, creating the process and restoring them. Added
  `with_windows_spawn_lock` so code that creates processes by other means can join the same
  serialisation (the lock is not re-entrant); a spawn made outside it is still exposed. A regression test
  stops an allowlisted spawn while its handle is inheritable and shows an ordinary spawn creates nothing
  until the handle is private again.
- Fixed (Windows): `wait_or_kill` terminates the retained job when the leader exits within `grace`, so
  descendants that outlived the leader no longer survive; the result is still `Exited` with the leader's
  status.
- Fixed (Unix), fourth read finding 7: a pid is no longer trusted because it is "one of my unreaped
  children". Foreign code can reap the leader and a replacement child can take its number. A new
  `identity` module reads parent and start time (macOS `proc_pidinfo`, Linux `/proc/<pid>/stat`) at
  spawn; `UnixChild::prove` compares it before every site that names the pid: group and leader
  signals, the `waitid` exit probe (proved again after a positive probe), the macOS `kill(-pgid, 0)`
  membership probe, `try_wait` and `wait`. A changed or missing description marks the leader lost: no
  signal, no wait, no reap, and the replacement keeps its status. A child the host cannot describe at
  spawn is killed and the spawn fails (`require_identity`). `UnixChild::wait` polls the proof and a
  non-blocking reap instead of one blocking `waitpid(pid)`, which would have waited on a replacement.
  Residual: foreign reap plus pid reuse inside the gap between proof and call (see above).
- Added `OwnedChild::while_unreaped(act)`: runs a pid-based action under the proof and the child lock,
  and skips it once the leader is reaped. `rightkit-sandbox`'s `SandboxedChild::terminate_tree` uses it,
  so its descendant sweep no longer signals a recycled number after the leader was reaped.
- `StderrTail::try_capture` returns `io::Result<StderrTail>` and surfaces a drain-thread spawn failure.
  `capture` keeps its signature and is documented as best effort: on a spawn failure it returns a tail
  that retains nothing.
- `process_usage`, `observe_idle` and their types (see 0.3.4 "Added"): unchanged, used by the runtime
  budget benches of other crates.

## 0.3.4

Safety release. Read "Fixed" first: 0.3.3 can signal an unrelated process group.

Fixed (Unix):
- **The 0.3.3 hazard.** After the leader of an `OwnedChild` was reaped, `terminate_tree`, `wait_or_kill`,
  the termination options and `Drop` could still send `SIGKILL`/`SIGTERM` to `-pgid`. Once the leader is reaped
  and its group is empty, the kernel may give that id to an unrelated group, so the signal could reach a program
  this process never started. An unreleased intermediate of this version checked group membership after the reap;
  that check and the signal were not atomic, other clones or the public `child()` accessor could reap in
  between, and the "sealed" state was kept in two atomics published in the wrong order.
- **The rule that replaces it.** A group signal is sent only while this process still holds the leader as its
  own unreaped child, because an unreaped (running or zombie) child pins its pid and group id and only this
  process can reap it. Every group signal is sent under the lock that guards reaping, after the leader is
  confirmed unreaped. After the first reap by any path (wait, try_wait, wait_timeout, a `ProcessHandle` or
  clone, the detached reaper, `child().wait()`/`try_wait()`), group signalling is retired for the `OwnedChild` and
  all its clones: no signal, no `kill(-pgid, 0)` probe. The state is one lock-guarded enum, not two atomics.
  Detached children follow the same rule for their direct pid.
- The terminating paths (`terminate_tree`, `terminate_tree_with_options`, `terminate_tree_bounded[_with_options]`,
  `wait_or_kill`, `Drop`) observe an exited leader with `waitid(WNOWAIT)`, signal the group while the zombie pins
  the id, and only then reap. During a tree-wide grace they stop waiting as soon as nothing but the exited,
  unreaped leader is left.
- **Behaviour change you will notice.** `wait()` (or any plain reap) followed by drop signals nothing:
  grandchildren that outlive a plainly waited leader are no longer killed. Use `terminate_tree`,
  `terminate_tree_with_options`, `terminate_tree_bounded` or `wait_or_kill` before the leader is reaped. A
  `ProcessHandle` clone that waits on another thread reaps as soon as the leader exits and retires signalling for
  the owner as well (a monitor that must not do that uses `wait_exited`). `wait_or_kill` whose leader exits inside the grace now kills descendants that are still
  running (before it reaps the leader) instead of leaving them for `Drop`.
- Windows: `OwnedCommand::from_command` again has no default spawn configuration, as in 0.3.3. An allowlisted
  spawn (`inherit_handles_only`) from a wrapped `Command` requires `windows_spawn_config`, so a wrapped command
  with `env_clear()` or piped stdio can never silently inherit the parent's environment or stdout. Only
  `OwnedCommand::new` supplies the default. (An unreleased intermediate had widened this.)
- `process_usage` on Unix targets other than Linux/Android/macOS returns `ErrorKind::Unsupported` (chosen at
  compile time) instead of reading a procfs that may not exist; Linux counters use checked arithmetic.

Fixed (Unix), second independent read of 0.3.4 (`docs/audits/2026-10-11-astra-rightkit-process-second-read.md`):
- **An exit monitor no longer defeats tree termination.** `ProcessHandle::wait` (and `try_wait`,
  `wait_timeout`) reap the leader, which retires group signalling, so a monitor thread that learned of the exit
  that way left a TERM-resistant grandchild that held the leader's pipes alive: the owner never escalated to
  KILL and a reader join blocked until the grandchild ended on its own. The new `ProcessHandle::wait_exited`
  and `wait_exited_timeout` observe the exit **without reaping**; the exited leader stays a zombie that pins the
  group id, the owner kills the group (`wait_or_kill`, `terminate_tree*`), and only then reaps. On hosts with
  no non-reaping probe (Unix other than Linux, Android, macOS and iOS) they reap exactly like `wait` and
  `wait_timeout`, so the gap stays open there. `rightkit-media`'s runners use them and keep the deadline and
  cancel live while the pipes drain (a pipe that stays held past the stop is abandoned after 2 s, not joined
  forever); `rightkit-sandbox::wait_with_output` reaps only after the drain.
- **Waits cannot follow a recycled pid.** `ProcessHandle::wait` (and `wait_exited`) used to read the shared
  state, release the lock and then block in `waitid(pid)`; a pause between the two let another reader reap, the
  kernel recycle the number, and the waiter block on an unrelated child. Waiters now look under the lock,
  release it, sleep and look again, so no wait system call names the pid outside the lock. (An unreleased
  intermediate did this with an exit-event-driven reap; that was removed, see "Unreleased": the waits are
  non-blocking looks, 5 ms apart where no wake-up hint is available, as in 0.3.3.)
- **`StderrTail` redaction and byte cap.** A line longer than four times `max_bytes` was cut and each piece
  handed to the line-based `map` as if it were a line, so a secret spanning the cut passed through unredacted,
  and a single retained line could exceed `max_bytes`. Such a line now never reaches `map`: it is read to its
  newline and discarded, and one marker line, `[stderr line over N bytes dropped]`, is forwarded and retained
  in its place. A retained line longer than the budget is cut to its last bytes (at a character boundary), so
  `snapshot()` is never longer than `max_bytes`; `max_bytes == 0` retains nothing.
- Test only: the sampling test no longer runs on Unix targets where sampling returns `Unsupported`, and a
  test asserts that error there.

Breaking (Unix, public items):
- `OwnedChild::child()` returns `MutexGuard<UnixChild>` instead of `MutexGuard<std::process::Child>`. The new
  public type `UnixChild` has the stdio fields `stdin`, `stdout`, `stderr` and the methods `id`, `try_wait`, `wait`
  and `kill`, mirroring `WindowsChild`. Code that named `std::process::Child`, or used any other `Child` member
  through the accessor, no longer compiles. The std `Child` is no longer reachable, because a reap through it
  could not be seen by the crate. (`PlatformChild`, the alias behind the accessor, follows.)
- Strictly this is a minor-version break (0.4.0); the version stays 0.3.4 only because every sibling crate in the
  repository pins `rightkit-process` at 0.3.x and that bump is a coordinated release step outside this crate.

Fixed (found by CutRight): with zero kill grace, a deadline kill that raced the child's own exit could fail.
A group signal answered `EPERM` (macOS, only zombies left) was an error unless the leader was still visibly
exited at the moment of the check; it is now "already gone" whenever the leader is no longer running, including
when a handle clone reaped it in between. `rightkit-media`'s runner additionally reports `TimedOut` or `Cancelled`
whenever the deadline or cancel caused the stop, whatever the kill returned. Repeated-run tests (250 and 200
rounds) cover both crates.

Added:
- `ProcessHandle::wait_exited()` and `ProcessHandle::wait_exited_timeout(Duration) -> io::Result<bool>`: block until
  the leader has exited without reaping it (see "Fixed", second read). Windows: they wait on the process
  handle; nothing is reaped there. Additive.
- `OwnedCommand::kill_on_parent_exit(bool)`, off by default; Linux only (`PR_SET_PDEATHSIG(SIGTERM)` on the
  direct child in `pre_exec`, then `getppid()` is checked so the spawn fails if the supervisor already died;
  direct child only, one catchable `SIGTERM`, keyed to the forking thread, no group kill and no `SIGKILL`
  escalation). Other Unix hosts, macOS included, fail the spawn with `ErrorKind::Unsupported` before anything
  starts rather than run untied (an unreleased macOS helper was removed, see "Unreleased"). Windows ignores
  it because kill-on-close job objects already cover parent death. Combining the option with
  `spawn_uncontained_detached` returns `InvalidInput`.
- `process_usage`, `observe_idle`, `ProcessUsage`, `UsageRates`, `IdleObservation` and `BudgetLabels`: resource
  usage of the current process (macOS, Windows, Linux/Android).
- Tests: `tests/tree_identity.rs`, `tests/parent_death.rs` (Linux), and unit tests that record every
  signal and reap in order, including forced-id-reuse and clone-interleaving cases.
- Crate metadata now includes `CHANGELOG.md`.

## 0.3.3 — 2026-10-09

Changed:
- Unix builds call `libc` directly in place of `nix`, and the `nix` dependency is removed (`21099448`). Public API is unchanged.

Fixed:
- `process_is_running` retries on `EINTR`. Before, the signal-0 probe returned `EINTR` as an error (`21099448`).

## 0.3.2 — 2026-10-09

Added:
- `windows_job` module (Windows): `WindowsJob`, a kill-on-close job object for children the caller spawned. `WindowsJob::new(Option<u32>)` sets an optional active-process cap; `assign_child`, `assign_process_id`, and `terminate` attach or stop the job. Dropping the job kills every process in it. `DEFAULT_ACTIVE_PROCESS_LIMIT` is 64. Both items are re-exported at the crate root. `rightkit-sandbox` 0.3.2 uses `WindowsJob` (`aef8cd6f`).

Changed:
- The Windows `windows` dependency moves from 0.61 to 0.62 (`a3c74d90`).
- The ownership declaration is revalidated (`7acf96a8`). README gains Windows sections (`653f488d`, `30e300e4`).

Fixed:
- Test only: the exec-failure test writes a non-executable file. On macOS `execvp` re-ran an invalid executable through `/bin/sh`, so the spawn succeeded (`ef139b7d`).
- Test only: argv-only Windows unit tests are annotated as windowless (`4cab4a66`).

## 0.3.1 — 2026-10-08

Breaking:
- `OwnedChild::child()` returns `MutexGuard<PlatformChild>` instead of `MutexGuard<std::process::Child>` (`41c517b0`). On Unix, `PlatformChild` is still `std::process::Child`, so nothing changes there. On Windows, `PlatformChild` is the new `WindowsChild`. Code that names `std::process::Child`, or calls a `std::process::Child` member that `WindowsChild` does not have, no longer compiles on Windows. `WindowsChild` provides `stdin`, `stdout`, `stderr`, `id`, `try_wait`, `wait`, and `kill`. The commit message does not mention this change.

Added:
- `OwnedCommand::inherit_handles_only(handles)` and the `RawHandleOrFd` alias (`41c517b0`). On Windows the child is created with `CreateProcessW` and `PROC_THREAD_ATTRIBUTE_HANDLE_LIST` and stays suspended until job assignment. On Unix, `pre_exec` closes every descriptor at or above 3 that is not listed. Standard streams are always included. Listed handles stay caller-owned.
- `OwnedCommand::windows_spawn_config(WindowsSpawnConfig)` (Windows), with the `WindowsSpawnConfig`, `WindowsStdio`, and `WindowsChild` types (`41c517b0`). A command built with `from_command` or `command_mut` needs an explicit config before an allowlisted spawn. `OwnedCommand::new` supplies a default.
- `JobAssignmentFailure::raw_os_error()` (`41c517b0`).

Changed:
- `wait()` and `wait_timeout()` no longer poll on Windows. Windows blocks on the process handle with `WaitForSingleObject`. On Linux, macOS, and the BSDs, `wait()` uses `waitid` with `WNOWAIT`, so std remains the reap owner. Other Unix hosts use std's blocking `wait`. Unix `wait_timeout()` still polls every 5 ms (`41c517b0`).
- On Windows, `command_mut()` drops an automatically generated spawn config, because a mutable `Command` can change settings that have no getter (`41c517b0`).

Fixed:
- Windows job-assignment and other job errors keep their Win32 code. `HRESULT_FROM_WIN32` values map back to the raw OS error (`41c517b0`).
- Windows children no longer inherit every inheritable handle. The allowlist fixes a case where Membrane's tray daemon held pipes open and blocked EOF (`41c517b0`).
- macOS: `kill(-pgid)` returns `EPERM`, not `ESRCH`, when the group's remaining members are zombies. Once the leader has exited, that now counts as gone (`b345a796`). This fixes the `rightkit-sandbox` test `process_tree_kill_kills_grandchildren_including_group_escapers` on macOS.

## 0.3.0 — 2026-10-08

Public signatures changed only by addition. No public item was removed or re-signed compared with `2e63502b`. The minor bump is the crate's cascade marker for dependents (`ee6ec860`).

Added:
- `TerminationOptions` (`grace`, `windows_exit_code`), with `OwnedChild::terminate_tree_with_options` and `OwnedChild::terminate_tree_bounded_with_options` (`ee6ec860`).
- `JobAssignmentMode` (default `Strict`; `BestEffort` keeps every failure), `OwnedCommand::job_assignment_mode`, `JobAssignmentFailure`, and `OwnedChild::job_assignment_failures` (`ee6ec860`).
- `UnixContainment` (default `ProcessGroup`; `Session`), set with `OwnedCommand::unix_containment` (`ee6ec860`).
- `OwnedCommand::partial_spawn_cleanup_timeout`. Cleanup after a failed spawn is bounded by this timeout, and a child that does not exit in time goes to a background reaper. The default is unbounded, as before (`ee6ec860`).
- `OwnedCommand::spawn_uncontained_detached`: a launch with no owner job and no terminate-on-drop. Unix uses `setsid`; Windows uses breakaway. Combining it with `windows_job` returns `InvalidInput` (`ee6ec860`).
- `ProcessHandle`, an independent exit reader with `try_clone`, `try_wait`, `wait`, `wait_timeout`, and `creation_time`. Windows also has `creation_time_ticks`. Holding one does not keep the tree alive. Reach it through `OwnedChild::process_handle()` (`ee6ec860`).
- `OwnedChild::child()`, `creation_time()`, and (Windows) `creation_time_ticks()` are public (`ee6ec860`).

Changed:
- The `process-wrap` dependency is removed. Spawn, wait, and tree termination are implemented in the crate, in `owned.rs`, `process_handle.rs`, and `process_windows.rs` (`ee6ec860`).
- Unix spawn sets the process group directly with `pre_exec` `setpgid(0, 0)`, or `setsid` for session and detached launches. Tree termination signals the group: TERM, then KILL after the grace period (`ee6ec860`).
- Windows children start suspended and resume after job assignment (`ee6ec860`).
- The Windows `windows` dependency becomes a caret requirement, `0.61` (`ee6ec860`).

Fixed:
- Windows: when `TerminateProcess` returns `ACCESS_DENIED` for a process that is already exiting, the call succeeds if the process exits within 2 s of the error. Job termination is asynchronous, so the direct child can still be exiting (`ee6ec860`, `process_windows::terminate`).

## 0.2.1 — 2026-10-07

Added:
- `OwnedCommand::windows_job(BorrowedHandle)` (Windows). The child joins the caller's job object before RightKit's own kill-on-close job, so closing the caller's job kills the child and its tree (`d579cc1b`).

Changed:
- On Windows, `OwnedCommand` children are created with `CREATE_NO_WINDOW` by default. `windows_hide()` is kept as a no-op (`59abbe4e`).
- On Windows, a child that cannot be bound to the caller's job or to RightKit's job is killed and reaped before the spawn returns an error. Before, the spawn error was returned without that cleanup (`d579cc1b`).

Fixed:
- Test file: the supervision tests build again on macOS after a Windows `clippy --fix` (`b9e709d4`).

Publication: `2e63502b` records gate evidence for crates published from `0faf9aa9`, including process 0.2.0. Git holds no publication record for 0.2.1.

## 0.2.0 — 2026-10-07

Breaking:
- Minimum supported Rust version is raised from 1.81 to 1.98.0 (`343654bf`).

Added:
- `OwnedCommand::env_allowlist` clears the environment and copies only named variables. `OwnedCommand::env_strip` removes named variables. `DEFAULT_ENV_ALLOWLIST` is a starting list (`8230a302`).
- `OwnedChild::terminate_tree_bounded` and `ReapOutcome`. The tree is killed, and the wait is bounded by a timeout (`8230a302`).
- Stall watchdog module: `StallWatchdog`, `StallConfig`, `StallEvent`, `Ack`, and `Cooldown`. Each stall episode is reported once, and recovery re-arms the report (`8230a302`).
- `StderrTail`: bounded capture of child stderr, with an optional line filter and forwarding callback (`8230a302`).
- `RestartPolicy` gains accessors (`mode`, `max_restarts`, `window`, `base_backoff`, `max_backoff`) and a `Default` (automatic, three restarts per 60 s window, backoff from 250 ms to 5 s) (`8230a302`).
- `RestartTracker::restarts_in_window` and `RestartTracker::reset_budget` (`8230a302`).
- `LICENSE-MIT` and `LICENSE-APACHE` are bundled and listed in `include` (`60672efa`).

Changed:
- The Windows `windows` dependency gains the `Win32_Security` and `Win32_System_JobObjects` features (`d3655cbd`).

Fixed:
- Restart permits: the epoch advances on each scheduled restart, so a permit issued before a restart cannot authorize a duplicate child start (`60672efa`).
- Windows: each child is assigned to a second kill-on-close job. process-wrap's job never set `JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE`, so a host that dies without destructors (crash, `TerminateProcess`) left its tree running. The second job closes with the host and kills the tree (`d3655cbd`).
- Tests: the Unix process-group suite (`tests/unix_process_group.rs`) and a portable partial-spawn cleanup test cover macOS (`b2aa935d`).

## 0.1.0 — 2026-07-14

Added:
- Initial crate (`2a0becf1`). `OwnedCommand` and `OwnedChild` provide child-tree ownership with `wait_or_kill`, `terminate_tree`, and stdio takers. `AdoptedProcess` observes an existing process without owning it. `RestartTracker`, `RestartPolicy`, and `RestartPermit` manage bounded restarts. `HealthTracker`, `HealthPolicy`, and `HealthProbe` track health.
