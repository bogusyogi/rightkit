# Changelog

## 0.7.4

- Linux, strict seccomp on x86_64: a deny-list mode that refuses the network, other processes, mounts and kernel settings and lets ordinary programs run, with `socketpair` allowed for `AF_UNIX`.
- Linux: an option that also allows what a compiler driver needs to start its tools (`local_build_calls`), off by default.
- Carried from CodeRight's harness comparison (branch `ooga` of bogusyogi/coderight). Not compiled.

## 0.7.3

- Fixed (Windows): a sandboxed command, git writes included, failed for a user without administrator rights when the folder was under `C:\Users` (`AppContainer ancestor access failed`, error 5). A folder above the granted ones whose permissions the user may not change is now skipped, as the browser launch already did; the command gets no access it did not have.
- Fixed (Windows): `run_git_write` failed for a user with a `.gitconfig`, which the sandboxed git could see and not read. That file is no longer looked for inside; the settings that decide what is written are read outside and passed in, as before.
- Windows, without the `pty` feature: the pseudoconsole launch is not built, so it no longer fails a build that denies dead code. Not compiled.
- Windows: writing with git in the sandbox works on the system drive; on another drive it may be refused, and then nothing is written. On such a machine the sandboxed git cannot resolve a folder there (rightkit#2960). The published 0.7.1 does the same. A repair (a one-time grant on the drive's root, or another way for such drives) is open for the next version, after an experiment on Windows; the sandbox is not weakened for it. Not compiled.
- On Windows, a git listing that fails because the sandboxed git cannot resolve the folder's drive says so beside git's own words. Not compiled.

## 0.7.2

- **Security (macOS): a write-confined command could run code outside its sandbox** with the user's full rights: `open` on a `.command` file or an app it had written, an Apple event to another app, or `launchctl submit`. The write-only profile (`write_only_profile`, `write_only_profile_with`, `ConfinementMode::WriteOnly`, `run_git_write`) now denies `lsopen`, `appleevent-send` and `job-creation`. A command that needs one of these, such as a tool that opens a browser, is now refused; the host must do it with the user's approval. Other system services stay reachable. Not compiled.

## 0.7.1

- **Fixed (Windows): `run_git_write` wrote files unfiltered and reported success** when the repository used a git filter: git runs filters through a shell that cannot start in an app container. It now refuses such a repository (`Unsupported`, naming the filter), and marks every other configured filter required. Not compiled.
- **Security:** `run_git_write` could be given write access to the repository above the project, through a `.git` file, worktree data and `core.worktree` an agent wrote. The repository must now be the one whose `.git` is nearest above the folder. Not compiled.
- **Security (Linux, macOS):** a repository folder swapped for a link after `run_git_write` had checked it took the write access with it. The access is now for the checked name only. Not compiled.
- **Security:** under `run_git_write` a program the config names could reach local sockets (D-Bus, Docker) and, on Linux, signal other processes. Both are now closed; on macOS launch services stay reachable. Not compiled.
- Fixed (Linux): `run_git_write` failed for a user whose git config includes another file. The files the user's and the system's config include are now readable; a file only the repository's config includes is not. Not compiled.
- **Security (Linux): a folder that is swapped for a link while the Landlock rules are made is not granted.** The rule was made for whatever the name led to at that moment. Not compiled.
- **Fixed (feature `execution`): a process that a command leaves running in its process group is stopped when the command exits.** `LocalEffectPerformer` saw the exit first and then signalled nothing, so the leftover kept running and the caller got `Internal` for a command that had succeeded. The result now carries the command's own status with `cleanup_attempted`.
- **Fixed (macOS): a secret under `deny_read` could be read after moving a folder above it.** The rules name paths, so renaming a parent took the secret out of the rule. Those folders can no longer be renamed or removed by the child; files beside the secret still can. For a glob this covers its literal folders and every folder pattern below them, after `**` too. A folder that only `**` (alone or with one `*`) matches can still be renamed, because it still matches anywhere under the glob's literal folders. Below a name that sits between two `**` (`**/secrets/**/key`) no folder can be renamed. What remains: such a freely renamed folder moved into another writable root outside the literal folders, and a `**` inside a longer name (`a**b`).
- **Fixed (Linux): `deny_read` wins over a root granted inside it, and holds in the system roots.** Both got a full grant before.
- **Fixed: `process_tree::kill_tree` checks who a process is before each signal.** It remembered numbers across its waits, so a number given to another process in between could be signalled.

## 0.7.0

- Linux: `deny_read` and `deny_read_glob` are enforced by splitting granted roots; opt-in `SandboxPolicy::signal_scope(SignalScope::Own)` scopes signals under Landlock ABI 6; `Sandbox::spawn_pty_stream` returns a lossless async PTY (`StreamedPty`) on macOS, Linux and Windows; `ResourceAuthority::unlimited()` and `ResourceProfile::Unlimited` added. Minor bump: a new `ResourceProfile` variant and enforced Linux `deny_read` change behaviour.
- Windows: a confined pseudoconsole child is started with invalid standard handles, so it writes to the pseudoconsole and not to the launcher's redirected stdout (seen under a test harness and CI). Linux: the seccomp allowlist adds `setpgid` and `rt_sigsuspend`, which a confined shell needs for its own process group and for `wait`.

## 0.6.6

- Feature `execution`: `WorkspaceLayout::with_state_dir(name)` builds the default layout under a host state folder; `default()` is unchanged (`.rightkit/workspaces/{workspaceId}`).

## 0.6.5
- Feature `execution`: add `PLUGIN_SANDBOX_PROFILE` and `CommandLaunchSpec::starts_from_empty_env` (plugin children start from an empty environment), following CodeRight.
- Docs: intra-doc links rustdoc could not resolve (feature-only, private or out-of-scope items) are plain code, so the doc build (`-D warnings`) passes.
- Fixed: `process_tree_quiescent` ended its Unix block with a `return` clippy rejects (`needless_return`); same result.

## 0.6.4 (unpublished)

- Removed (Windows, Adrian, 2026-11-03: no test-only code in product crates; e2e only): the doc-hidden `appcontainer_profile_name_for_test`, `appcontainer_profile_exists_for_test` and `delete_appcontainer_profile_for_test`, the CI-or-opt-in gate in `tests/common`, and the profile cleanup in `tests/sandbox_exec.rs`. The remaining Windows test runs the real `rightkit-sandbox-exec` binary and registers the real per-user AppContainer profile like any spawn; `remove_unused_appcontainer_profiles` is the maintenance call.
All additions are opt-in; every default is unchanged, so a 0.6.3 policy builds the same profile and ruleset. Decision (Adrian's standing rule that a patch never changes a default behind a consumer, and PTY children and interactive tools need the terminal nodes): the narrowing is a switch each consumer sets, and CodeRight and Legion set it. Struct-update construction (`SandboxPolicy { .., ..Default::default() }`) keeps compiling.

- **`SandboxPolicy::system_roots(SystemRoots::{Default, Minimal(Vec<PathBuf>), None})` (#703).** Linux Landlock grants read and execute only beneath the roots the tier names, so `/proc/<pid>/environ` of the launching daemon, `/etc` and `/sys` are not readable unless listed. `system_roots_enforced()` is `true` on Linux only; macOS (`bsd.sb`) and Windows ignore it.
- **macOS Strict profile switches (#711).** `allow_tty(false)` removes write and ioctl on `/dev/tty` and `/dev/ttys*`; `allow_global_metadata(false)` scopes `file-read-metadata` to the system locations, the granted roots and their ancestors, and drops the blanket reads of `/Applications` and `/etc`. Both default to `true`.
- **`deny_exec_path` and `deny_exec_glob` (#943).** macOS: `(deny process-exec* ...)` after every allow, winning over `exec_any`. Linux: enforced by the absence of an exec grant; a denied path that overlaps `exec_any`, an implicit system root, `exec_paths` or `write_paths` is refused with `Unsupported` (Landlock cannot carve), never run unenforced. Windows: refused with `Unsupported`. `deny_exec_enforced()` reports the platform. The Legion `deny_read_glob` stopgap is replaced by this.
- **`SandboxPolicy::unix_sockets(UnixSocketPolicy::{Local, Deny, Allow(Vec<PathBuf>)})` (#943).** For a network-denied policy: `Local` is today's behaviour; `Deny` drops the macOS unix-socket allow and, on Linux, denies `AF_UNIX` `socket`/`socketpair` in the network-only seccomp filter (the allowlist already omits them). `Allow` lists exact socket paths on macOS (`path-literal`); on Linux it is refused with `Unsupported` because seccomp cannot filter `connect` by path. Linux uses seccomp rather than `LANDLOCK_SCOPE_ABSTRACT_UNIX_SOCKET` because it covers pathname and abstract sockets on every kernel ABI. `seatbelt::write_only_profile_with` is the `write_only_profile` variant that takes the socket policy.
- Fix: `linux.rs` used `CString` without importing it.
- **`PtySession` rebuilt on `rightkit-pty` 0.1.0 (#557).** The PTY code (`portable-pty`, the reader thread, the hand-rolled tree kill) is gone; the terminal, the owned process tree (session leader on Unix, Job Object on Windows) and the staged kill (`kill_tree` is `PtyChild::cancel`: SIGTERM to the group, 200 ms grace, SIGKILL, then the rest of the session) live in one place. `PtySession` stays synchronous and keeps its lease-epoch fencing, 1 MiB output ring, `wait_for_output` and `Sandbox::spawn_pty` signature; a private one-worker tokio runtime per session drives the terminal, so no caller runtime is needed. Changes: `PtySession::wait_exit` returns `std::process::ExitStatus` (was `portable_pty::ExitStatus`); `PtySession::write_input` blocks until the terminal accepted every byte in 8 KiB chunks; the `pty` feature now depends on `rightkit-pty` and `tokio` instead of `portable-pty`; Linux `spawn_pty` with a policy now works, applying Landlock and seccomp through `PtyCommand::pre_exec_last` (it was refused as `Unsupported`); macOS still wraps the argv in Seatbelt through `PtyCommand::from_argv`; Windows with a policy stays `Unsupported`. Fix: `pty.rs` used `PathBuf` without importing it. Needs a device run (macOS, Linux and Windows PTY sessions, see the ledger).

## 0.6.3 (unpublished)

- Unit tests and debug-assertion switches removed (Adrian, 2026-11-03: end-to-end tests only; no debug assertions). Release behaviour unchanged.

## 0.6.2 (unreleased)

- Feature `execution`: agent execution backends registry, local effect performer and denial reports (moved from CodeRight `coderight-execution`).

## 0.6.1 (unpublished staging)

- **macOS browser fixture profile: Chrome for Testing 156 starts under the profile.** 156.0.8078.47 exits 0 at startup, before its mach rendezvous server exists, when it cannot look up the Core Animation render service; its children then abort "No rendezvous client" and the rightkit-browser fixture failed 3 of 7 proofs with `ConfinementUnavailable` (155 tolerated the denial). `fixture_profile_for` adds exactly `(allow mach-lookup (global-name "com.apple.CARenderServer"))`: one exact name, no prefix, regex or wildcard, no file, network or IOKit authority. `com.apple.windowserver.active` also sufficed alone but is the broader WindowServer connection and is not granted. Verified 7/7 fixture proofs on Chrome for Testing 156.0.8078.47 and 155.0.8059.39; Oracle reviewed. Residual (owner-fixes/sandbox-macos-fixture.md): a Core Animation connection lets the confined tree use TCC grants (Screen Recording, Accessibility) held by the responsible launcher; data can still leave only through the profile directory and the loopback proxy.

## 0.6.0 — 2026-10-23

Breaking: `AppContainerProfile::with_grant` returns `WithGrantError` (it was `SandboxError`), and Windows refuses every `deny_read` policy. Includes the unpublished 0.5.1 changes below.

- **Windows: `deny_read` now fails closed (issue [#887](https://github.com/bogusyogi/rightkit/issues/887), security).** A lowbox token is checked in a second pass that honours only allow entries for its container SID, its capability SIDs and ALL APPLICATION PACKAGES, so the DENY ACE this crate wrote was inert and confined code could read a denied path inherited from a granted root. Deny-read is **unsupported on Windows**; this release contains the gap by refusal (it does not enforce a deny) instead of silently leaking. A policy with ANY `deny_read` entry (a path, a glob, a missing path, a path outside every grant) is refused with `SandboxError::Unsupported` before any profile, lease or ACE exists, at every entry point: `Sandbox::spawn`, pipe-pair spawns, `AppContainerProfile::for_policy`, `with_grant`, `prepare_container(_from)` and reusable profiles. `AppContainerProfile::for_workspace` refuses whenever its policy has denies; that is correct fail-closed behaviour until the full design lands.
- **Windows: no DENY ACE is ever written.** The deny lease path (`LeaseKind::Deny`, `lease_deny`, `DENY_PERMISSIONS`) is removed. Older versions may have left DENY ACEs on denied paths after a crash; they are inert for a lowbox token and are not swept by this release (documented in the README; cleanup is part of #887).
- **`deny_read_enforced()` is now `true` on macOS only** (it was `true` on Windows). It reports whether a deny is carved out of a grant; on Windows every deny is refused. Documented on the function and in the README; callers should check it before building a policy with denies.
- **Windows: ordering and `with_grant`.** The deny refusal is the first step of `Sandbox::spawn(_piped)`, `spawn_with_pipe_pair(_stdio_file)` and `spawn_inner`: before validation, the resource reservation and the executable lookup (a policy with a deny and a missing executable returns `Unsupported`). `AppContainerProfile::with_grant` now returns `Result<Self, WithGrantError>`: every refusal is checked against `&self` first, and on any failure the original profile comes back in `WithGrantError::profile` with its leases and ACEs untouched (it used to be dropped, revoking them). A path with a protected secret inside it is refused as `Unsupported`.
- **Tests.** `confined_grandchildren_die_with_the_child` no longer depends on PowerShell: a self-hosted blocking helper in the test binary signals readiness through a file, its identity is verified (descendant of the confined child, executable path equal to the test binary, verbatim prefix stripped), it is asserted still running, then confirmed gone after the child is dropped; a negative control proves the harness is not vacuous. The deny e2e tests assert the typed refusal, that the secret is untouched, and that no profile was created, with an unsandboxed read as positive control. Unit tests cover every entry point, the ordering, and a refused `with_grant` keeping the profile and its ACEs. A test-only mutation log (`note_mutation`, compiled out of release builds) records every profile, profile-mutex, DACL, named-pipe and stdio-file creation on the calling thread; `a_deny_is_refused_before_validation_reservation_and_any_mutation` (a Strict authority and invalid commands and policies make any reordering change the error type) and `a_refused_deny_leaves_every_resource_permit_available` (permit counts before and after, and with the pool exhausted) prove the refusal precedes all of them, and `a_rejected_with_grant_changes_no_profile_grant_or_lease` compares name, SID, grants, denies, leases and ACEs before and after a rejected `with_grant`. Scratch roots are unique per run. `a_deny_ace_is_added_and_revoked_on_a_scratch_folder`, `allow_and_deny_leases_never_share_a_registry_key` and `best_effort_still_fails_when_a_deny_carve_out_cannot_be_leased` are removed with the deny lease. Not compiled or run.

## 0.5.1 (unpublished staging)

- **Windows: pipe-pair launches take ancestor traverse leases best effort.** `Sandbox::spawn_with_pipe_pair` and `spawn_with_pipe_pair_stdio_file` (the browser fixture) failed for a standard user with `AncestorAccess` Win32 error 5 on `C:\Users`, which the user cannot re-ACL. They now use `AncestorLeasePolicy::BestEffort`, as `AppContainerProfile` does: an ancestor whose DACL write is denied and that does not already allow the container is skipped (the token reaches the grants through bypass-traverse). The skip happens only when the write is denied (permission denied) AND the readable DACL still lacks the access; an unreadable DACL or any other error still fails the launch. The grants, deny carve-outs and image lease stay strict, and `Sandbox::spawn` stays `Strict`. Tests added; not compiled or run.

- **Windows: deny-read globs keep the verbatim prefix literal.** A deny glob that starts with `\\?\` (the prefix `canonicalize` adds) had its `?` read as a wildcard, so expansion walked the drive root and hit the entry cap. The prefix is now literal and rebuilt with backslash separators (`src/deny_read.rs`).

## 0.5.0 (2026-10-17)

CodeRight port (issues #558, #559, #560, #561, #562, #564, #566). New API and opt-in policy knobs, except the Linux
hardening in the first entry, which applies to every Linux spawn (a behaviour change by design: ABI 2/3
rights on newer kernels and the seccomp architecture check). Nothing here was compiled or run for this entry.

- **Linux: `confine_command(&mut Command, &SandboxPolicy)`** confines a command the caller owns (a
  `tokio::process::Command` through `as_std_mut()`), with `is_landlock_available()` and
  `landlock_abi_version()`. Landlock now probes its ABI: ABI 2 adds `REFER` (renaming or linking across
  directories outside the granted trees is denied) and ABI 3 adds `TRUNCATE`; read and exec roots never carry
  them. A rule on a file (not a directory) drops the directory rights, where it used to fail with `EINVAL`.
  Every seccomp program now starts with an architecture check (`AUDIT_ARCH_X86_64`; a foreign architecture, such
  as i386 `int 0x80`, is killed) and the allowlist denies the x32 alias of every number, closing the compat-syscall
  bypass. New knobs: `SandboxPolicy::seccomp(SeccompMode::NetworkOnly)` is a default-allow filter that denies
  `socket`/`socketpair` for every domain except `AF_UNIX` and `io_uring_*` (x86_64 and aarch64);
  `SandboxPolicy::landlock(LandlockMode::SkipWhenNoPaths)` applies no Landlock ruleset when no path is listed (opt-in,
  the only documented way to run on Linux without one; a listed path turns it back on and Landlock must then be
  available). `exec_any` adds Landlock `EXECUTE` on `/`.
- **macOS: `ConfinementMode::WriteOnly`** (`SandboxPolicy::mode`) is a default-allow Seatbelt profile that denies
  every write except `write_paths`, the temporary locations and a few `/dev` nodes; reads and execution stay open
  (`seatbelt::write_only_profile(write_paths, network)` builds it). `SandboxPolicy::exec_any(true)` emits
  `(allow process*)` for vendor CLIs that exec helpers from arbitrary install roots; it grants execution, not
  reading. `seatbelt::Prepared::from_profile(String)` applies a caller-built profile, so a private `sandbox_init`
  copy can go. `try_profile_for` and `try_wrap_argv` return the error when a profile cannot be built. Linux and
  Windows refuse `WriteOnly` (fail closed). **Not verified on a Mac**: `exec_any` against real vendor drivers.
- **`SandboxPolicy::deny_read` / `deny_read_glob`** keep paths and globs unreadable (and unwritable) inside a granted
  root. macOS: `(deny file-read* file-write*)` after every allow (a glob becomes an anchored regex that also covers
  children). Windows: an explicit DENY ACE for the container, held with the child; globs expand against the
  files that exist at spawn (bounded; a huge tree fails the spawn), a missing path has no object and is skipped,
  and the deny set is part of the profile name. **Linux: not enforced** (Landlock only adds allowances); check
  `deny_read_enforced()`. New planner API: `plan_deny_read_paths` (lexical and canonical spellings; refuses
  relative paths, `..` and filesystem roots, including an alias that resolves to one), `secret_roots`,
  `secret_roots_under`, `secret_paths_within`, `path_is_protected_secret`, `path_is_within` (`..` resolved first),
  `user_profile_root`, `USERPROFILE_SECRET_FOLDERS`, `glob_matches`.
- **`report_denial` and `DenialReport`** (`category`, `denied_path`, `protected_secret`, `requested_grant: Grant`,
  `message`) are built from command output, command text and `ConfinementInfo`: quoted-path and `tool: /path:
  Permission denied` extraction, PowerShell and curl network-block phrasing, a write-versus-read guess for the
  grant. Output is untrusted, so a protected secret, a filesystem root or a `..` path never gets a requested grant.
- **`Sandbox::spawn_piped`** is `spawn` with a stdin pipe (`SandboxedChild::take_stdin`); on Windows the pipe is an
  ACL-bound named pipe, on Unix a plain pipe. **Not done (needs a dependency change, see issue #562):** the
  tokio `AsyncWrite`/`AsyncRead` wrappers (`ConfinedPipedChild`), which need an optional `tokio` dependency with
  features `rt` and `time` and a `tokio` crate feature. Windows `resolve_program(&str)` is exported.
- **Windows: `AppContainerProfile`** (`for_workspace`, `for_policy`, `with_network`, `with_loopback`,
  `lease_grant`/`with_grant`, `name`, `sid_string`, `folder_path`, `git_ceilings`) is a reusable container
  spawned into with `Sandbox::spawn_in_profile` / `spawn_piped_in_profile`. Its allow and deny leases are
  reference counted, shared with every child and revoked with the last holder; `for_workspace` denies the
  protected secret folders inside the workspace; `lease_grant` refuses protected locations, roots and a path that
  resolves into a secret. Its ancestor leases are best effort: an ancestor the user cannot re-ACL is skipped and
  the deepest one is exported as `GIT_CEILING_DIRECTORIES` (unless the caller sets it). `SandboxPolicy::loopback(
  LoopbackPolicy::Exempt)` adds the container to the machine's loopback-exempt list for a network-enabled
  child, reference counted per container and resolved from `FirewallAPI.dll` at run time; it needs an elevated
  process (otherwise the container stays loopback-blocked, never wider; `SandboxedChild::loopback_exempt()`
  reports it) and a crashed holder leaves the exemption until the next holder for that container ends.
  The profile key now includes deny entries and the loopback choice; with neither, names are unchanged.
- **`Sandbox::pin_read_roots(&[PathBuf]) -> PinHandle`**, `PinHandle::release_all()`, `read_root_is_too_broad`,
  `is_interpreter_dir`, `default_user_dirs`: interpreter install directories shared as read and execute roots with
  a user count per root. A root must be an existing directory that holds a known interpreter (python, node,
  ruby, ...) and must not be, or contain, a filesystem root, the user profile, a user data folder or a protected
  secret. Windows: an ALL APPLICATION PACKAGES read/execute ACE (so readable by every AppContainer app on the
  machine), added once and removed with the last handle unless the DACL already allowed it. Elsewhere the roots
  join the read and execute roots of each confined spawn.

## 0.4.0

- Republished on the renamed dependencies: `rightkit-child-process` (was `rightkit-process`). The 0.3.5 on crates.io was packaged before the renames and still named the old crates.
- **Breaking (0.x minor):** `SandboxedChild::terminate_tree_bounded` returns `rightkit_child_process::ReapOutcome`.
## 0.3.5

- **Windows: the ancestor-ACE sweep sees leases held in another logon session.** The lease mutex was in the
  session-local object namespace, so a sweep run in a second logon session of the same user (fast user switching,
  Remote Desktop) found no mutex for a lease held in the first, called its ancestor entry stale and removed it while
  the confined child ran; the child then lost traverse access to those folders. Access was never widened. The mutex
  is now `Global\rightkit-ancestor-lease-<hash>`, with no user in the name: the AppContainer SID follows from the
  grant set, so two users with the same grants share one entry on a shared folder and must see each other's lease.
  Every authenticated user may open it for `SYNCHRONIZE`. An entry whose lease cannot be read is kept and logged,
  where the sweep used to fail. The old name `Local\rightkit-ancestor-lease-<hash>` is kept for compatibility: a
  lease is created under both names and the sweep counts either as live, so a process on 0.3.3 or earlier and a
  process on this version see each other inside one logon session (across sessions an old process is still not
  seen). The old name can go once no supported application ships rightkit-sandbox 0.3.3 or earlier. Limit: a local
  user who creates the global name first with a closed security descriptor makes spawns that need that lease fail;
  nothing is removed in that case. Not run on a machine yet.
- **Windows: `remove_unused_appcontainer_profiles()` removes AppContainer profiles nothing is using.** A spawn creates or
  adopts one `rightkit.sandbox.<hash>` profile per distinct grant set and nothing deleted them, so they accumulated for
  the user. The new call deletes those no process holds and reports what it removed and what it kept and why
  (`ProfileSweepReport`, `ProfileKept`). To make "in use" provable, every spawn now marks its profile in use (a named
  kernel object held with the child's leases) inside a per-profile lock, before it creates or adopts the profile; the
  call takes the same lock for its check and deletion. A foreign-named profile is never touched. **Until an application
  calls it, profiles still accumulate.** Behaviour change for spawns: one named mutex is taken briefly per spawn, and a
  spawn fails with a timeout if another process holds a profile's lock for 30 s, or with an error if the lock or mark
  cannot be created. The lock and mark are in the machine-wide object namespace and carry the user's SID, so another
  logon session of the same user is seen; a profile whose lock or mark cannot be created or read is kept
  (`ProfileKept::CouldNotProveUnused`). Run the ancestor-ACE sweep before this call; the other order is harmless but
  cannot clean a deleted profile's leftovers. Tests (CI or opt-in only): a held profile survives and an unused one
  goes, a foreign name is untouched, two processes sweeping at once both succeed, the wrong order is harmless. Not
  run on a machine yet.
- Tests (Windows): the seven tests that spawn a confined process (`tests/e2e.rs` `windows` module, `tests/sandbox_exec.rs`)
  register an AppContainer profile for the real user, so they run only on CI (`GITHUB_ACTIONS=true`) or with
  `RIGHTKIT_TEST_REAL_USER_STORES=1`, and otherwise print why and pass. Each deletes the profile it registered when it
  ends, through two doc-hidden test-support functions (`appcontainer_profile_name_for_test`,
  `delete_appcontainer_profile_for_test`; the second accepts only a `rightkit.sandbox.<16 hex digits>` name).
  Known product gap, not changed here: a spawn creates or adopts one profile per distinct set of grants and nothing in
  the crate ever deletes one, so profiles accumulate for the user. A maintenance call that removes unused ones follows.
- Fixed (Unix): `SandboxedChild::terminate_tree` sweeps descendants only while the leader is proven to still be the spawned child (`OwnedChild::while_unreaped`); a reaped leader's pid is never signalled. Requires the `rightkit-process` release that adds `OwnedChild::while_unreaped`.
- `wait_with_output` ends the process tree before its final reap. When the leader exited and the
  pipes closed on their own, it now kills the group while the leader is still unreaped (and
  terminates a confined Windows child's job), instead of a bare `wait`. A descendant that
  redirected its output and kept running no longer outlives a successful run.

## 0.3.4

(0.3.3 was already on crates.io; the entries below ship as 0.3.4.)

- New default-on `pty` feature gates `Sandbox::spawn_pty`, `PtySession`, `PtySize`, `PtyError`,
  `PtyLeaseSnapshot`, `UnacknowledgedInputDecision` and the `portable-pty` dependency. Default
  builds are unchanged; `default-features = false` drops `portable-pty`.
- `wait_with_output` no longer reaps the child before its pipes are drained. It observes the exit with
  `ProcessHandle::wait_exited_timeout` and reaps after the drain. An unreaped leader keeps pinning its
  process-group id, so a descendant that outlives it and holds stdout or stderr is still killed with the
  group at the deadline and the capture is complete. Before, `rightkit-process` 0.3.4 (which stops signalling
  a group once its leader is reaped) left such a descendant running and `truncated` was set. Requires
  `rightkit-process` 0.3.4 (the manifest requirement is still `0.3.3` and must be raised at release).

## 0.3.0 — staged, unpublished

- **Breaking:** `SandboxOutput` gains `truncated: bool`. Struct literals of `SandboxOutput`
  must add the field.
- **Bounded capture.** `wait_with_output` keeps at most `DEFAULT_OUTPUT_CAP` (16 MiB) per stream;
  bytes past the cap are read and discarded, so the child never blocks on a full pipe and
  `truncated` is set. `wait_with_output_capped(timeout, cap)` sets the cap per call.
- **Deadline covers the tree and its pipes.** The timeout bounds the whole run, including
  descendants that inherit stdout/stderr. If a descendant still holds a pipe at the deadline,
  the tree is killed (process group on Unix, Job Object on Windows), readers get a 500 ms
  grace to reach end-of-pipe, and the result is `timed_out` with whatever was captured.
  Previously a background grandchild could hold `wait_with_output` for as long as it lived.
- Normal runs (child and pipes finish before the deadline) return the same output as before.

## 0.2.4

- Prior release; see git history.
