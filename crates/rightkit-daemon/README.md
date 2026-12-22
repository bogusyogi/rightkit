# rightkit-daemon

Local service discovery and authentication for Right Suite apps. It owns the convention for `service.json` discovery, a current-user-only transport (Unix socket on macOS and Unix, named pipe on Windows), per-app request allowlists, rank-based takeover, and the framed request, response, and event protocol built on `rightkit-sidecar`.

**Use it** when two or more local processes must share one resident service on a machine, or when a local service must accept calls only from known apps running as the current user.

**Do not use it** for network services. The default transport is local only: no TCP, no tokens. The one exception is the separate, off-by-default `remote-loopback` feature (below): plain HTTP on `127.0.0.1` with a bearer token, for an app whose existing clients speak that.

## Features

`local` (default, the local transport described below), `remote-loopback` (loopback-only HTTP host with a bearer token, see below) and `lan-discovery` (off by default: multicast DNS announce and browse, see below). The remote HTTPS host, the device link client and the blind relay (the former `remote`, `link` and `relay` features) are the `rightkit-daemon-remote` crate since 0.7.0.


## Platform support

- macOS and the BSDs: socket in a 0700 directory, mode 0600, peer uid checked with `getpeereid` on every accept and by every client.
- Linux and Android: same, with `SO_PEERCRED` (generic ABI; the mips, powerpc and sparc families report `Unsupported` rather than guess).
- Other Unix: the peer check reports `PeerError::Unsupported`, so the host refuses every peer. It never assumes the peer is you.
- Windows: named pipe with a DACL that allows only the current user SID, remote clients rejected, first-instance flag set, at most `HostOptions::max_pipe_instances` instances, client token SID checked on every accept, `SECURITY_IDENTIFICATION` clients that check the server SID.
- Verifying the host (`Client::connect_expecting`): macOS, Linux and Windows. Other Unix refuses with the typed `HostIdentityReason::Unverified` until implemented; it never connects unverified. See "Verifying the host".
- Platform gates: `cfg(windows)`, `cfg(unix)`, `cfg(target_os = "macos")`, and `cfg(target_os = "linux")` in `src/discovery.rs`, `src/host_identity.rs`, `src/record.rs`, `src/suite.rs`, and `src/transport.rs`.

Published version: see `INDEX.md` at the repository root. Release notes: see `CHANGELOG.md`.

## Example

The compiled examples live in `examples/` (`svc_host.rs`, `svc_call.rs`, `svc_claim.rs`, `svc_mute.rs`, `svc_race.rs`, `svc_fakehost.rs`, `svc_verify_client.rs`). Run them through `rustright cargo run -p rightkit-daemon --example <name>`.

## Convention

The one discovery and authentication convention for local Right Suite services: the shared speech service, the in-app `rightkit-qa-driver` server, `right-ctl`, and any future one.

| Concern | Convention |
|---|---|
| Discovery | `<suite>/runtime/<service>/service.json` (atomic, owner-only). Stale when its endpoint does not answer. Only a missing file means no service: a record or `takeover.json` that cannot be read (a permission error, a sharing violation while another process replaces it) is "unknown, try again". `Client::connect` reports it as the retryable `service_unavailable` (`could not read service.json`), host election does not replace the record, and the takeover monitor reads the request again on its next pass. The `try_read_*`, `try_adopt_or_spawn` and `try_plan_host` functions return the distinction as an `io::Error`; the older infallible readers still answer "absent" for it. |
| Transport | macOS/Unix: socket in a 0700 dir, mode 0600, peer uid checked (`getpeereid`). Windows: named pipe, DACL = current user SID only, remote clients rejected, first-instance flag. No TCP, no tokens. |
| Frames | `rightkit-sidecar` JSON lines: `hello`, `request`, `event`, `response`; errors carry `retryable`. |
| Allowlist | Per calling app: which methods it may call. Unknown app rejected at `hello`. `ping` always allowed. |
| Ranking | Lower rank wins. A higher-ranked host writes `takeover.json`; the incumbent stops admitting work, lets in-flight requests reach a boundary (they return the retryable `host_handoff`), releases, and the requester binds. Clients re-read discovery and resubmit (`Client::call_retrying`). The incumbent looks for a request from another process once a second (a stat of `takeover.json`, no faster polling), so a takeover starts up to about a second after the request is written; a request written in the incumbent's own process wakes it at once. |
| Roots | `Suite::resolve()` fails closed when no absolute app-data root exists; `Suite::per_run_temp()` is the explicit alternative. Never the working directory. Default `<app data>/Orthic Labs/shared` (the root HeardRight, ScrapeRight and CutRight already use); `RIGHTKIT_SUITE_ROOT`, `RIGHT_SUITE_DIR`, `ORTHIC_SHARED_DIR` override. Those variables and `HOME` are chosen by whoever launches the process: release builds use `Suite::per_user_default()` / `ClientConfig::ignore_env_overrides(true)` instead (see "Verifying the host"). |
| Host identity | `Client::connect` checks that the host runs as you, not which program it is. `Client::connect_expecting` also requires the host's executable to be one you name, before any byte is written. |

Why a crate of its own and not a module of `rightkit-sidecar`: the sidecar crate is a published, dependency-light, `unsafe`-free framing library. The service needs OS FFI (`getpeereid`, named pipes, SDDL), threads and a filesystem convention. Keeping them apart lets stdio-only consumers stay minimal; the service depends on the sidecar for its frames.

Tests are end-to-end: real host processes, real clients over the real socket. The `examples/` directory has `svc_host.rs` (host), `svc_fakehost.rs`, `svc_call.rs` and `svc_claim.rs` (clients), `svc_verify_client.rs`, `svc_mute.rs`, and `svc_race.rs`. `RIGHTKIT_SUITE_ROOT` (aliases `RIGHT_SUITE_DIR`, `ORTHIC_SHARED_DIR`) isolates a run from the user's installed apps.

## Verifying the host

The transport proves the program that answered runs as you. It does not prove which program it is. A client that reads discovery from a file and a path that any same-user program can write, and that sends its `hello` and requests (and any secret in them, such as a pairing key) to whatever answers, can be pointed at an impostor.

### How discovery works, and who can influence each input

`Client::connect(suite, service, app)`:

1. `suite` is whatever the caller built. `Suite::resolve()` is `Suite::per_user_default()` (0.5.3): the account database, never the environment.
2. It reads `<suite>/runtime/<service>/service.json` with no owner, mode or liveness check, and rejects a different `protocol_major`.
3. It connects to the record's `endpoint` exactly as written (a Unix socket path, a pipe name). It does not recompute it.
4. After the connect, and before any byte: Unix compares the peer's uid with its own (`getpeereid`/`SO_PEERCRED`); Windows compares the pipe server process's token SID with its own.
5. It writes `hello`, then requests.

| Input | Who controls it |
|---|---|
| `RIGHTKIT_SUITE_ROOT`, `RIGHT_SUITE_DIR`, `ORTHIC_SHARED_DIR`, `HOME`, `XDG_DATA_HOME`, `LOCALAPPDATA` | whoever launches the client |
| `service.json` (so the `endpoint`, and a `pid` nobody reads) | any process of the same user (0600 in a 0700 directory keeps other users out, not the same user) |
| the socket path, when no host holds it | any process of the same user can bind it |
| `TMPDIR`, `USERNAME` | feed endpoint naming (`try_endpoint_for`, and the name-based `endpoint_candidates`/`find_live_endpoint`); `Client` connects to the recorded endpoint, so they do not steer it |

Step 4 is the only check, and it says "same user". A same-user impostor at the end of a redirected root, a forged record or a squatted socket passes it and receives the hello.

### The API

```rust
use rightkit_daemon::{Client, ClientConfig, ConnectError, HostExpectation};

// An engine shipped inside the app (MailRight.app/Contents/Resources/bin/engine) names its
// app without a hard-coded path: <bundle>/Contents/MacOS/mailright.
let expect = HostExpectation::bundle_executable("mailright").expect("inside the app bundle");
let config = ClientConfig::new("mailright-control", "engine")
    .ignore_env_overrides(!cfg!(feature = "qa")); // release builds refuse environment redirection
match Client::connect_expecting(&config, &expect) {
    Ok(client) => { /* only now send the pairing key */ }
    Err(ConnectError::HostIdentity(e)) => { /* e.found_pid, e.found_executable, e.expected, e.reason */ }
    Err(ConnectError::Service(e)) => { /* no record, unreachable, timeout, hello refused; e.retryable */ }
    Err(_) => {}
}
```

* `HostExpectation::executable(path)`, `any_of(paths)`, `or_executable(path)`: named paths. An expectation with no path matches nothing.
* `sibling_executable(name)` (next to the running executable), `bundle_executable(name)` (`<App>.app/Contents/MacOS/<name>` of the bundle that contains the running executable), `relative_to_current_exe(levels_up, path)`: derive the host path from where the running executable lives. These fail with an `io::Error` when the layout does not fit; they never guess.
* `with_verifier(|host: &HostProcess| ...)`: an extra check that runs after the executable matched, before any byte is written; `Err(reason)` refuses the host as `HostIdentityReason::Refused`.
* `Client::verified_host()`: the `HostProcess` (pid, uid, executable, macOS audit token) a verified client was connected to. `None` for `Client::connect`.
* `Client::call_retrying_expecting`, `open_stream_expecting`: the retrying and raw-stream entry points with the same check.
* `Client::connect`, `connect_with`, `call_retrying`, `open_stream` are unchanged and remain unauthenticated-host. Their documentation says so.

A refusal is `ConnectError::HostIdentity(HostIdentityError { expected, found_pid, found_executable, reason })`, distinct from `ConnectError::Service`. It is not retryable. Collapsed with `into_service_error()` it is `ServiceError` code `host_identity`.

### Order: nothing is sent before the check

`connect_expecting` resolves the suite, reads the record, calls `connect()` on the socket, asks the kernel who is on the other end, and only then wraps the stream and writes `hello`. The kernel-level `connect` is the only thing that has happened on the wire when a host is refused: the impostor sees a connection that closes without a byte, and the client's stream is dropped on every error path. The tests assert it with a real impostor process that counts the bytes it receives (zero).

### What each platform verifies

| | Process | Executable | The pid is proven to name one process |
|---|---|---|---|
| macOS | uid by `getpeereid`; pid by `LOCAL_PEERPID` (the process that last owned the accepted socket, normally the acceptor) | `proc_pidpath(pid)` | start time (`proc_pidinfo` `PROC_PIDTBSDINFO`) and the `LOCAL_PEERTOKEN` audit token (it carries a pid version) read before and after the path, and the pid re-read from the socket: all equal |
| Linux | uid and pid by `SO_PEERCRED` (the process that called `listen()`) | `readlink /proc/<pid>/exe`; file identity from `stat /proc/<pid>/exe` | `/proc/<pid>/stat` start time before and after the path, and the pid re-read from the socket |
| Windows | user SID of the pipe's server process (`GetNamedPipeServerProcessId`, process token) | `QueryFullProcessImageNameW` on a process handle; file identity from `GetFileInformationByHandle` (volume serial and file index) | the process handle is held throughout (the pid cannot be reused while it is open); creation time (`GetProcessTimes`) before and after the path, still running (`WaitForSingleObject`), and the pid re-read from the pipe |
| other Unix | not implemented: `Unverified` | | |

The executable matches when the canonicalised found path equals a canonicalised expected path, or when both name the same file (device and inode). The second rule is needed on macOS: volumes are case-insensitive and `realpath` keeps the spelling it was given, so `/applications/x` and `/Applications/x` differ as strings and are one file. A hard link to the genuine binary is the genuine binary. An expected path that does not exist matches nothing.

No Security.framework call is made by this crate. The macOS code-signature team identifier check is the caller's: `with_verifier` receives `HostProcess::audit_token`, the race-free handle for `SecCodeCopyGuestWithAttributes` with `kSecGuestAttributeAudit`, then `SecCodeCopySigningInformation` for `kSecCodeInfoTeamIdentifier`, compared with the client's own (`SecCodeCopySelf`).

### Environment hardening

`ClientConfig::ignore_env_overrides(true)` makes the suite root come only from `Suite::per_user_default()`: the home directory from the account database (`getpwuid_r(geteuid())`), never `HOME`, and none of `RIGHTKIT_SUITE_ROOT`, `RIGHT_SUITE_DIR`, `ORTHIC_SHARED_DIR`, `XDG_DATA_HOME`, `LOCALAPPDATA`. A suite handed in from `Suite::resolve()` (see `Suite::env_derived()`) is refused under the switch, so the switch cannot be defeated by passing the environment in. On Windows the root is `<local app data>\Orthic Labs\shared` with the folder from `SHGetKnownFolderPath(FOLDERID_LocalAppData)`, which reads the profile's registry, never `%LOCALAPPDATA%`.

* Release builds of an app and of its command-line engine set `ignore_env_overrides(true)`. Since 0.5.3 the switch changes nothing: no build reads `RIGHTKIT_SUITE_ROOT` or any other override.
* Hosts read no environment variable themselves: `host()` takes the `Suite` the app built. The same switch for a host is `Suite::resolve_ignoring_env_overrides(true)` (or `Suite::per_user_default()`), and a host and its hardened clients must resolve the same way. On Linux that means a user who moved `XDG_DATA_HOME` is hosted at `~/.local/share` by a hardened host, not at their `XDG_DATA_HOME`.
* The switch and the expectation are independent. With the switch off, a redirected client still refuses the impostor it is redirected to, because it is not the app.

### What this closes, and what it does not

**Closes:** redirection of a client by the environment (the switch); impersonation of the host by another program, through a redirected root, a forged `service.json`, a socket bound at the recorded path, a stale record whose socket another program now holds, or a copy of the app binary in another directory (the expectation).

**Does not close:**

* A same-user attacker who can replace the app binary, or write anything in its install directory, or attach a debugger or inject code into the real host or into the client. The attacker is then the host, or the client. On macOS a signed hardened-runtime app resists injection; an unsigned build does not. The team-identifier hook narrows binary replacement for signed apps.
* The sibling and bundle helpers inherit the trust of the running client's location. An attacker who can start a copy of the client from a directory they control also controls the "sibling" it names, and can capture what that client sends. A client that sends secrets should name an absolute install path or add a signature check with `with_verifier`.
* Identity is checked once, at connect. A host that later hands its connected socket to another process is not noticed.
* Root or Administrator.
* A host that is not the process that created or accepted the socket (a forking host): macOS reports the acceptor and Linux the process that called `listen()`. The identity may then be a parent or worker, and an accept landing between the two pid reads on macOS refuses the host as `HostChanged`.
* A host that replaced its binary on disk while running (an update): on Linux `/proc/<pid>/exe` then names `... (deleted)`, which does not match the new path, so the old host is refused until it restarts. On macOS the old inode is not reachable by path. The refusal is typed, never an accept.
* A Linux host that is non-dumpable (setuid, or `prctl(PR_SET_DUMPABLE, 0)`): `/proc/<pid>/exe` is unreadable to its own user and the host is refused as `Unreadable`. A pid namespace that hides the host's pid is refused as `PidUnavailable`.

### Windows notes

`HostProcess::sid` is the host's user SID and `uid` is `None`. Paths are compared after canonicalisation without regard to case; `HostProcess::executable` and `HostIdentityError::found_executable` are given without the `\\?\` prefix. A code-signature check is not built in: do it in `HostExpectation::with_verifier` (for example `WinVerifyTrust` on `HostProcess::executable`), which runs while the process handle is still held. A host running elevated, or as a protected process, may refuse `OpenProcess` to a non-elevated client and is then refused as `Unreadable`.

## Gating a method on the caller's program

`CallContext::verify_peer_executable(&HostExpectation)` is `Client::connect_expecting` turned around: the server asks the kernel which program is on the other end of this connection and refuses anyone else, so an app gates an owner-only method with this crate instead of its own process inspection.

```rust,ignore
let owner = HostExpectation::executable(app_exe).with_verifier(|p| check_signature(&p.executable));
if cx.verify_peer_executable(&owner).is_err() {
    return Err(ServiceError::new(ERROR_FORBIDDEN, "owner only"));
}
```

It fails closed (`Err`) for a device caller (no OS peer), a peer with no pid, uid or user SID, a process that exited or whose start time differs from the one recorded when the connection was accepted (a reused pid), an unreadable executable, an expectation naming no executable, a platform that cannot read a process's executable, a connection that has closed, and a refusing verifier. Nothing the client sent is consulted: the `hello` app label is never an input. Call it per request; do not cache the answer past the connection.

The executable is compared the way the client side does it (canonical path, or the same file by identity). Code signing is the caller's verifier: this crate links no signing API. On Windows run `WinVerifyTrust` on `HostProcess::executable` and compare the signer; on macOS build a `SecCode` from `HostProcess::audit_token` (the token the kernel captured at connect time) and check a `SecRequirement`. An unsigned-path match alone is only as strong as the file's location: anyone who can overwrite the expected executable passes.

## Private per-run child service (`private`)

For an app that runs its own engine as a child that only it may call (MailRight's core, issue #269). The parent makes a per-run suite (`Suite::per_run_temp`) and starts the child with `PrivateChild::spawn(OwnedCommand)`, which pipes stdin and writes a fresh 256-bit `PrivateSecret` to it as the first line (never an argument or environment variable). The child reads it with `PrivateSecret::read_from_stdin()`, hosts with `ServiceConfig::private_secret(secret)`, and calls `exit_when_stdin_closes(code)` (or `watch_stdin_eof`) so it ends when the parent does, however the parent ended. The parent connects with `ClientConfig::secret(..)` (use `connect_expecting` too: a secret goes to whatever answered). The `hello` and every `request` frame carry a top-level `secret`; the host compares it in constant time over a fixed-length buffer before any handler runs, and a missing or wrong one is answered `unauthenticated` and the connection closed. The secret adds to the same-user transport check; it does not replace it, and code running as the user that can read the child's stdin or memory is out of scope. `subtle` and `getrandom` are now unconditional dependencies (both small, already in the tree).

The handshake can carry a second line: `PrivateChild::spawn_with_extra(command, secret, Some(line))` writes the secret line and then `line` before it returns, and `PrivateChild::write_line` sends a line later. A line may not contain a newline.

Failed secrets are limited (`src/fail_limit.rs`, ported from MailRight): five failures from one connection in 60 s block that connection for 60 s, and 30 failures from all connections in 60 s block every connection for 60 s. A blocked hello or request is answered `rate_limited` before its secret is compared.

## Supervising a daemon-pipe child (`supervisor`)

`supervisor::supervise` watches a `PrivateChild` (an engine the app started and talks to over the daemon pipe) on one thread: it polls for exit, probes with a closure you give it (`ping_probe` connects with the child's own secret, verifies the host and calls `ping`), feeds the `rightkit-child-process` `HealthTracker`, stops an unhealthy or never-ready child (stdin closed, then the tree killed after a grace) and lets `RestartTracker` decide: relaunch after its backoff, wait for `SupervisorHandle::restart_now`, or give up (`Exhausted`). See the module docs for the choices that are easy to get wrong.

**A busy host must still answer the probe.** On Unix the host refuses every connection past `HostOptions::max_connections` (default 64), which used to include the supervisor's own health probe: a table full of clients that connected and went quiet made a healthy engine look dead, and it was killed. Two options keep that from happening. `HostOptions::reserved_slots` (default 2) admits that many connections beyond the cap, only for the supervising owner: a peer whose kernel-reported pid equals `HostOptions::supervisor_pid` (default the host's parent process, read when the host starts, which is the supervisor of a child it spawned; `None` lets nobody use them). The pid chooses who may use the spare capacity; `hello`, the allowlist and the private secret still gate every connection. `HostOptions::handshake_timeout` (default 5 s, `None` for no deadline, Unix and Windows) closes a connection that has not completed `hello` in time and records `ServiceEvent::ConnectionRejected` with an empty app and the reason `handshake deadline <n> ms passed`. When the table fills, the first refusal of that fill records one `ServiceEvent::TableFull` with the limit, the reserved count, how many admitted connections are still before `hello` and how many are attached, and the refused peer's pid (counts and a pid, never content); it is recorded again only after the table has dropped below the limit and refilled. `reserved_slots` and `supervisor_pid` are ignored on Windows, where the pipe-instance cap bounds the table; the handshake deadline applies on both platforms.

## Client lifecycle: owned and attached hosts (`lifecycle`)

`DaemonLifecycle` is the client side of a resident service that outlives one window of one app, with typed provenance. **`Provenance::Owned`**: this process launched the host through a `Launcher`, recorded the launched process's identity (`AdoptedIdentity`: pid plus start time) and waited for that same pid to publish itself; only an owned host may be stopped. **`Provenance::Attached`**: another process started it; the lifecycle verifies the endpoint (the OS names the process on the socket and its executable must be the `HostExpectation`'s, and it must be the pid `service.json` names) and its generation, and never signals it. An arbitrary discovered pid is never owned.

`DaemonLifecycle::attach_or_launch` (or `attach_or_launch_local` for the `service.json` transport) attaches to a live host or, with a launcher, starts one under the cross-process spawn claim (two shells starting together launch one). `acquire_session` revalidates the host before it hands out a `Session`, and relaunches an owned host that exited only within the `RestartPolicy` budget (`restart_exhausted` once it is spent, until `reset_restart_budget`). `Session::call` confirms the host generation (endpoint, pid, process start time, publication time) before the request is written and again before the reply is returned; a reply from a host that is no longer current is `stale_generation`, never a success, and is not replayed (the request may have run on the old host). `GenerationFence` is the same rule for a transport that multiplexes requests. `release_session` closes that client's connection and never signals the host, owned or attached. `shutdown_owned` sends the app's graceful request (only to a host still confirmed to be the launched generation), waits the grace, then kills the launched process tree while the recorded identity still names it; on an attached host it is `not_owned` and nothing is sent or signalled. `supervisor::supervise_adopted` stays the way to run a private child.

`stop_incumbent` replaces a hung host given its `ServiceRecord` and treats its death as success. `stop_identity` does the same from an `AdoptedIdentity`: `StopOptions::expected_exe` pins the executable (re-read before the ask and before each signal; a mismatch is `ExecutableMismatch` and nothing is signalled) and the caller's `released()` closure decides success (a dead process that did not release is `NotReleased`).

## LAN discovery (`lan-discovery` feature)

`lan_discovery` announces a service on the local network and browses for one, over multicast DNS and DNS-SD (the optional `mdns-sd` dependency, which runs one background thread per announcement). It is product-neutral: the host passes the service type (`_name._tcp.local.`), the instance and host names and the TXT properties.

- `lan_ip()` is the address other machines reach this one on (the default route's source address; no packet is sent), or `None`.
- `advertise(service_type, instance_name, host_name, ip, port, properties)` registers the service and returns an `Advertisement`; the service stays announced while that value lives, so the host keeps it (for example in a `static` `OnceLock`).
- `browse(service_type, wait)` collects the instances that resolve to an address within `wait`, once each by full name, as `Resolved` rows (full name, host name, sorted addresses, port, TXT properties with lower-cased keys), and shuts its daemon down before it returns.

It opens no listener: the host binds its own port.

## Loopback HTTP host (`remote-loopback` feature)

CodeRight's current wire is HTTP/1.1 on `127.0.0.1` with a per-launch bearer token, a discovery file and a client-presence refcount. `loopback::Loopback` lets a shared owner provide that listener, parser and authentication instead of each app hand-rolling them. It is not the remote host (`rightkit-daemon-remote`, feature `remote`, a crate of its own since 0.7.0): no TLS, no device signatures, no tokio, axum, hyper or rustls (std threads), and it does not depend on that crate. `releaseSwitches.remoteHost` stays false for desktop apps, and the release scanner's refusal of a desktop build with the remote host is unchanged; the scanner (outside this crate) gets its own rule for `remote-loopback`.

Every request goes through, before the app's `LoopbackApp::handle` runs: the token bucket of the caller's class (one bucket for requests that present the owner token, one shared by every other caller: guest bearers, capability callers and unauthenticated callers; `LoopbackConfig::rate_limit(Some((per_second, burst)))`, default 200 and 400 each and ON, `None` turns it off; a refused request is 429 with the text `rate limited` and no `Retry-After` header, as CodeRight answers today; a flood of unauthenticated or guest requests drains only the shared bucket and never the owner's); a bounded parser (head, header-count, request-line and body limits, head and body timeouts, only `HTTP/1.1`, no `Transfer-Encoding`, no `Expect`, no repeated `Host`/`Authorization`/`Content-Length`, no dot or encoded-separator path); the `Host` rule (a loopback name on any port, so a rebound foreign name is refused with 421); the `Origin` rule (only origins the owner listed, or the host's own; `null` and anything else is 403; a cross-site state-changing request is refused even without `Origin`); the CORS preflight; `GET /health` (no credentials); credentials by route class; and the JSON guard (a state-changing body must be `application/json`, nested and sized within the crate's other limits). Credentials: bearer by default (`Authorization: Bearer`, the owner's legacy headers such as `X-CodeRight-Token`, and `?access_token=` only on routes declared `RouteSpec::bearer_query_token`, for event streams); `RouteSpec::public` for exact-match routes whose handler verifies its own signature; `RouteSpec::capability` for a capability in a header, path segment or cookie, verified by the owner's `CapabilityVerifier` (a cookie capability needs an allowed `Origin` to change state). A failed credential is counted by the failed-authentication limiter; a correct one is never refused by it. `LoopbackRecord` is the `daemon.port` line in CodeRight's PascalCase shape; `PresenceConfig` turns on `/clients` (attach, heartbeat, detach, list) with CodeRight's single live app, expiry and exit rule.

Guest links. `LoopbackConfig::bearer_grants(true)` (needs `capability_verifier`) offers a bearer that is not the owner token, on a bearer route, to the `CapabilityVerifier`; a verified one reaches the handler as `Authenticated::Capability(grant)` and the handler must apply the grant's scopes. The owner token is checked first; public and capability routes never take it. The host binds 127.0.0.1 only: a LAN listener is the app's own.

Replay streams. `run_replay_stream` is loopback-only plain TCP. For a client that streams over its own transport (https, async, many sessions) the rules are pure types: `EpochCursor` (admit with an optional epoch: an epoch change resets the cursor and is admitted; a number at or below the cursor is a duplicate; `advance` for events paged out of band), `CursorHandle` (a shared cursor), `ReconnectBackoff` (initial delay, doubling to a cap, reset by a pass that delivered a frame) and `ReplayWire::classify` (SSE `id` or a JSON field as the sequence, an optional epoch field, an SSE event name or a JSON kind field as the resync marker; a resync never moves a cursor). `run_replay_stream_with` takes a `ReplayWire` and a `CursorHandle` and re-reads the cursor before each connect.

**What the loopback host does not defend against.** Unlike the pipe or socket transport it has no OS peer check: any local user or process can open the port, and the token (held in the owner-only discovery file) is the whole credential, so a process that can read that file is the owner. The traffic is plaintext on loopback; a remote client reaches it only through a tunnel the owner sets up. A browser page cannot use it (Host, Origin and body-type rules), a native process that holds the token can. The `Caller` type has no bearer variant (adding one would break exhaustive matches on the published 0.3.0 enum), so a loopback request reaches the handler as an `Authenticated` value, not through `MethodTable`.

## Messages above one frame (`chunk`)

The 16 MiB frame limit stays the cap on every frame. `Client::call_large` sends a larger request in pieces through the reserved `rk.upload` method, which the host assembles under a separate `HostOptions::max_message` bound. Chunking is off by default (`max_message` 0; the host refuses `rk.upload`): a service that takes large calls opts in with a size, for example `HostOptions::new().max_message(chunk::SUGGESTED_MAX_MESSAGE)` (64 MiB). The first piece is authorised before anything is buffered, a connection holds one assembly, and the assembled text is bounded in nesting and value count before it is parsed. On Unix `HostOptions::max_connections` (default 64) caps concurrent connections (see "Supervising a daemon-pipe child" for the slots kept beyond it and the handshake deadline). A client that calls through `call_large` gets an oversized result back in pieces (`rk.fetch`) instead of `response_too_large`. A plain `Client::call` is unchanged. Events keep the frame limit. A shared-file handoff is not built; see the 0.2.7 changelog.

## Stop, ticker and heartbeat (`stop`, `ticker`)

`stop::StopSource` is the one trigger for a host's stop: `stop_on_signals` (SIGINT and SIGTERM on Unix, the console control handler on Windows; a 50 ms watcher thread turns the signal into a trigger) and `stop_on_stdin_close` both feed it, and `StopToken` is what the host's threads wait on. `ticker::spawn_ticker` runs a closure every interval until the stop, and `ticker::spawn_heartbeat` writes a `{pid, updated_ms, state}` record atomically to a path on the same schedule.

## Event subscriptions (`subscription`)

A host publishes to one `EventHub<T>`; each subscribe call serves one subscriber; the client keeps that call open.

```rust,ignore
// Host
let hub = Arc::new(EventHub::new(Overflow::Unbounded).with_snapshot(|| Event::Invalidated));
hub.publish(Event::Changed);
// inside Handler::call for the subscribe method
serve_subscription(cx, emit, &stop, hub.subscribe(), || pending_events(), |item| match item {
    Received::Event(event) => encode(&event),
    Received::Lagged { .. } => None,
})

// Client
let subscription = Subscription::spawn(
    SubscriptionConfig::new("subscribe"),
    move || Client::connect_expecting(&config, &expect),
    |update| match update {
        SubscriptionUpdate::Event(frame) => deliver(frame),
        SubscriptionUpdate::Refused(error) => report(error),
    },
)?;
subscription.stop();
```

- `Overflow::Unbounded` keeps every event. `Overflow::Bounded { capacity, required }` drops queued events that are not required once `capacity` of them are waiting; the subscriber then receives the events that were kept, `Received::Lagged`, a fresh snapshot, and (from `serve_subscription`) the initial events again. The snapshot closure must not take a lock that a caller may hold while it publishes or subscribes. Required events are never dropped.
- Events can repeat after lost events or a reconnect, so treat them as idempotent.
- A subscriber in the publisher's process uses `EventReceiver::forward`.
- `serve_subscription` returns when the caller hangs up, a handoff is requested, the stop token is triggered or the hub is dropped. An idle subscription checks these every 100 ms.
- `Subscription` retries any failure or ended call, waiting 250 ms doubling to 2 s (`SubscriptionConfig::backoff`), and ends for good only on a refused host identity. Dropping the handle does not stop it.
- A host whose frames carry a cursor (for example `rightkit-engine-host`'s `EventBroadcaster::stream`) is resumed with `SubscriptionConfig::resume("next", "after")`: each reconnect asks for what came after the last frame seen.

## Listener (`transport`)

`Listener::bind`, `accept` (returning `Accepted::Conn(Conn)`, `Accepted::Rejected` or `Accepted::Vanished`), `wake` and `cleanup` are public. Each accepted peer is checked for the current user before any byte is read.

## Roots, run mode, app roots and root cutover (`rightkit-roots`)

`mode`, `Suite`, `AppRoot` (with `AppRoot::migrate_from`) and `RootCutover` moved to the `rightkit-roots` crate in 0.8.0. They are still exported here under their old paths (`rightkit_daemon::mode`, `rightkit_daemon::{Suite, AppRoot, RootCutover, ...}`) for one release, so existing callers compile unchanged; they are the same types, so a `Suite` built from either path is accepted by `host`, `Client` and the rest of this crate. New code that only needs paths depends on `rightkit-roots` and not on this crate. The rules (no test mode, fail-closed roots, migration and cutover) are in that crate's README.

## Approvals (moved)

The `approval` module (`ApprovalCoordinator`) was removed in 0.8.0. Approvals are the one core in `rightkit-approvals`: claim and settle with an unknown outcome after a crash (`rules::claim`, `rules::settle`, `rules::recover`), revoke (`rules::revoke`, `rules::revoke_where`) and audit before effect (`Audited`) are there.

## Service registration (`Registration`)

`Service::builder().register(&suite, Registration::new(identity).method(descriptor, handler)?, HostOptions::new())?.start()?` hosts a service from one declaration: identity, method descriptors and a closure per method. It uses the local transport only (current-user-only socket or pipe); a `TransportProfile::Local` registration refuses remote-reachable methods. Signed devices reach the same method table and handler through `rightkit-daemon-remote` (`Daemon::with_calls(DeviceCalls::new(table, handler))`); `ServiceBuilder::remote` left with that crate in 0.7.0.

## Threat model

**Defended against:** another local user (or a service running as one) connecting to the endpoint to call the service; another local user squatting on the endpoint name or path so a client sends its `hello` and requests to an impostor; a remote client (Windows pipes reject remote clients); a server that tries to impersonate the calling user through the pipe (clients open with `SECURITY_IDENTIFICATION`); connection floods growing the host without bound (Windows: `max_pipe_instances`; Unix: `max_connections`), and quiet connections holding slots (`handshake_timeout`).

**Layers.** (1) Filesystem or DACL: 0700 directory and 0600 socket on Unix, a protected DACL granting only the current user SID on Windows (`owner_only_security_attributes`, also for mutexes and events). (2) Independent kernel identity check of the peer on every accept and every connect: `verify_peer_is_current_user` (Unix) or `verify_pipe_peer_is_current_user` / `verify_pipe_server_is_current_user` (Windows). The check runs before any byte is read or written, fails closed (an unidentifiable peer is rejected, an unsupported platform rejects everyone), and a rejection is reported to the host as `ServiceEvent::PeerRejected`.

**Not defended against:** a client that uses `Client::connect` talking to a same-user impostor (see "Verifying the host" for `Client::connect_expecting`); code already running as the current user. It passes every check by definition; the per-app allowlist is a key for routing, not a boundary against it. Root or Administrator. A process that hijacks the pid between the kernel recording it and the token lookup on Windows (the pipe DACL is the primary boundary there and the SID check is defense in depth). Local denial of service by the same user. A Unix peer is identified by effective uid; a setuid binary a different user runs appears as its owner.

**Platform note.** Cross-user behaviour needs a second account and is not exercised by this crate's tests; the unit and integration tests were removed (end-to-end tests only, 2026-11-03).

## Compatibility

Compatibility with HeardRight's speech service (see `rightkit-speech-client`): `service.json`/`takeover.json` tolerate peers that publish only `role` (rank via `ServiceConfig::known_roles`; an unresolvable rank is never displaced and never obliges a handoff), `engine_version` mirrors `version`, `ServiceConfig::endpoint` accepts a legacy endpoint name, `open_stream` gives raw line streams over the same user-only transport, and `pid_alive` is hardened (no process-group signals, Windows exit-code check).

## Runtime budget

Generated from `runtime-budget.json`; edit that file, then run `node packages/release/runtime-budgets.mjs sync <crate-dir>`.

- Resident memory ceiling: 22.0 MiB.
- CPU ceiling (idle, steady state): 1%.
- Wake-ups ceiling: 2 per second.
- Disk operations ceiling: 1 operations per second.
- Required scale: 64 connections or more.
- Required hosts: macOS and Windows.
- Status exposure: `Hosted::status()` in `src/server.rs`; exposes resident memory, idle CPU, wake-ups, disk operations.
- Measured: not yet measured.
