//! Native AppContainer egress proof for the pipe-pair launch path.
//!
//! AppContainers have a separate loopback exemption mechanism, so same-host non-loopback is only
//! a narrow listener/no-hit control. It needs no network beyond this host.
#![cfg(windows)]

#[path = "common/mod.rs"]
mod common;

use rightkit_sandbox::{
    EnvPolicy, NetworkPolicy, ResourceAuthority, ResourceProfile, Sandbox, SandboxCommand,
    SandboxPolicy,
};
use std::collections::BTreeSet;
use std::fs;
use std::net::{Ipv4Addr, TcpListener};
use std::path::{Path, PathBuf};
use std::process::Command as ProcessCommand;
use std::sync::{
    atomic::{AtomicBool, AtomicUsize, Ordering},
    Arc,
};
use std::thread::{self, JoinHandle};
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

/// A confined PowerShell cold start took 26-31 s on a hosted runner; the proof is the exit code,
/// not the time.
const CHILD_DEADLINE: Duration = Duration::from_secs(90);
const LOCAL_BLACKHOLE_DEADLINE: Duration = Duration::from_secs(2);
const LOCAL_BLACKHOLE_EXIT: i32 = 18;
const ACCEPT_SETTLE: Duration = Duration::from_millis(300);
const DENIED_EXIT: i32 = 17;

struct ScratchDir(PathBuf);

impl ScratchDir {
    fn new(name: &str) -> Self {
        let nonce = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .expect("system clock after Unix epoch")
            .as_nanos();
        let path =
            std::env::temp_dir().join(format!("rk-sandbox-{name}-{}-{nonce}", std::process::id()));
        fs::create_dir_all(&path).expect("create scratch directory");
        let canonical = fs::canonicalize(&path).expect("canonicalize scratch directory");
        let rendered = canonical.to_string_lossy();
        let plain = rendered
            .strip_prefix(r"\\?\")
            .unwrap_or(&rendered)
            .to_string();
        Self(PathBuf::from(plain))
    }

    fn path(&self) -> &Path {
        &self.0
    }
}

impl Drop for ScratchDir {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}

struct ListenerProbe {
    port: u16,
    accepted: Arc<AtomicUsize>,
    stop: Arc<AtomicBool>,
    worker: Option<JoinHandle<()>>,
}

impl ListenerProbe {
    fn start() -> Self {
        let listener = TcpListener::bind((Ipv4Addr::UNSPECIFIED, 0))
            .expect("bind host listener on every IPv4 interface");
        listener
            .set_nonblocking(true)
            .expect("make host listener nonblocking");
        let port = listener
            .local_addr()
            .expect("read host listener address")
            .port();
        let accepted = Arc::new(AtomicUsize::new(0));
        let stop = Arc::new(AtomicBool::new(false));
        let worker_accepted = accepted.clone();
        let worker_stop = stop.clone();
        let worker = thread::spawn(move || {
            while !worker_stop.load(Ordering::Acquire) {
                match listener.accept() {
                    Ok((_stream, _peer)) => {
                        worker_accepted.fetch_add(1, Ordering::AcqRel);
                    }
                    Err(error) if error.kind() == std::io::ErrorKind::WouldBlock => {
                        thread::sleep(Duration::from_millis(5));
                    }
                    Err(_) => break,
                }
            }
        });
        Self {
            port,
            accepted,
            stop,
            worker: Some(worker),
        }
    }

    fn accepted(&self) -> usize {
        self.accepted.load(Ordering::Acquire)
    }

    fn wait_for_next_accept(&self, previous: usize) -> bool {
        let deadline = Instant::now() + ACCEPT_SETTLE;
        while Instant::now() < deadline {
            if self.accepted() > previous {
                return true;
            }
            thread::sleep(Duration::from_millis(5));
        }
        self.accepted() > previous
    }

    fn finish(mut self) {
        self.stop.store(true, Ordering::Release);
        if let Some(worker) = self.worker.take() {
            worker.join().expect("listener worker must join");
        }
    }
}

impl Drop for ListenerProbe {
    fn drop(&mut self) {
        self.stop.store(true, Ordering::Release);
        if let Some(worker) = self.worker.take() {
            let _ = worker.join();
        }
    }
}

fn non_loopback_ipv4_addresses() -> Vec<Ipv4Addr> {
    let output = ProcessCommand::new("ipconfig.exe")
        .output()
        .expect("run ipconfig to enumerate host IPv4 interfaces");
    assert!(
        output.status.success(),
        "ipconfig failed: {:?}",
        output.status
    );

    let mut addresses = BTreeSet::new();
    for token in String::from_utf8_lossy(&output.stdout).split_whitespace() {
        let token = token.trim_matches(|byte: char| !byte.is_ascii_digit() && byte != '.');
        let Ok(address) = token.parse::<Ipv4Addr>() else {
            continue;
        };
        // `ipconfig` also prints masks and gateways. A port-zero bind succeeds only for an
        // address assigned to this host; the temporary listener drops immediately.
        let local_interface = TcpListener::bind((address, 0)).is_ok();
        if local_interface
            && !address.is_loopback()
            && !address.is_unspecified()
            && !address.is_multicast()
        {
            addresses.insert(address);
        }
    }
    assert!(
        !addresses.is_empty(),
        "Windows host exposed no non-loopback IPv4 address; narrow local listener control cannot use loopback"
    );
    addresses.into_iter().collect()
}

fn tcp_probe_script(root: &Path) -> PathBuf {
    let script = root.join("tcp-probe.ps1");
    fs::write(
        &script,
        r#"$status = 19
Write-Output ("probe start " + [DateTime]::UtcNow.ToString("o"))
$client = [System.Net.Sockets.TcpClient]::new()
try {
    $timeoutMs = [int]$env:RIGHTKIT_SANDBOX_OUTBOUND_TIMEOUT_MS
    if ($timeoutMs -gt 0) {
        $connect = $client.ConnectAsync($env:RIGHTKIT_SANDBOX_OUTBOUND_HOST, [int]$env:RIGHTKIT_SANDBOX_OUTBOUND_PORT)
        if ($connect.Wait($timeoutMs)) {
            $connect.GetAwaiter().GetResult()
            $status = 0
        } else {
            $status = 18
        }
    } else {
        $client.Connect($env:RIGHTKIT_SANDBOX_OUTBOUND_HOST, [int]$env:RIGHTKIT_SANDBOX_OUTBOUND_PORT)
        $status = 0
    }
} catch {
    $exception = $_.Exception
    for ($depth = 0; $depth -lt 8 -and $null -ne $exception; $depth++) {
        if ($exception -is [System.Net.Sockets.SocketException] -and $exception.NativeErrorCode -eq 10013) {
            $status = 17
            break
        }
        $exception = $exception.InnerException
    }
} finally {
    $client.Dispose()
}
Write-Output ("probe connect-phase done status=" + $status + " " + [DateTime]::UtcNow.ToString("o"))
exit $status
"#,
    )
    .expect("write TCP probe script");
    script
}

fn tcp_probe_command(
    script: &Path,
    host: Ipv4Addr,
    port: u16,
    connect_timeout: Option<Duration>,
) -> SandboxCommand {
    SandboxCommand::new("powershell.exe")
        .args(["-NoProfile", "-NonInteractive", "-File"])
        .arg(script.as_os_str())
        .env("RIGHTKIT_SANDBOX_OUTBOUND_HOST", host.to_string())
        .env("RIGHTKIT_SANDBOX_OUTBOUND_PORT", port.to_string())
        .env(
            "RIGHTKIT_SANDBOX_OUTBOUND_TIMEOUT_MS",
            connect_timeout
                .map(|timeout| timeout.as_millis().to_string())
                .unwrap_or_default(),
        )
}

fn output_completed(output: &rightkit_sandbox::SandboxOutput, label: &str) {
    assert!(!output.timed_out, "{label} exceeded bounded deadline");
    assert!(!output.truncated, "{label} output was truncated");
}

fn supervised_probe_env() -> EnvPolicy {
    EnvPolicy {
        inherit: true,
        ..EnvPolicy::default()
    }
}

#[test]
fn pipe_pair_appcontainer_without_internet_client_cannot_reach_host_non_loopback_listener() {
    if !common::real_user_stores_allowed(
        "pipe_pair_appcontainer_without_internet_client_cannot_reach_host_non_loopback_listener",
    ) {
        return;
    }

    let scratch = ScratchDir::new("windows-outbound-denial");
    let script = tcp_probe_script(scratch.path());
    let listener = ListenerProbe::start();
    let sandbox = Sandbox::new(ResourceAuthority::new(ResourceProfile::Expanded));

    let (host, positive_before) = non_loopback_ipv4_addresses()
        .into_iter()
        .find_map(|host| {
            let before = listener.accepted();
            let output = sandbox
                .spawn_supervised(
                    tcp_probe_command(&script, host, listener.port, None),
                    &supervised_probe_env(),
                )
                .expect("spawn unsandboxed TCP positive control")
                .wait_with_output(CHILD_DEADLINE)
                .expect("wait for unsandboxed TCP positive control");
            output_completed(&output, "unsandboxed TCP positive control");
            if output.status.is_some_and(|status| status.success())
                && listener.wait_for_next_accept(before)
            {
                Some((host, before))
            } else {
                None
            }
        })
        .expect("no host non-loopback interface reached its own listener unsandboxed");
    assert!(
        listener.accepted() > positive_before,
        "unsandboxed control did not reach selected host listener"
    );

    let policy = SandboxPolicy::new()
        .allow_read(scratch.path())
        .network(NetworkPolicy::Deny);
    let _profile = common::ProfileCleanup::of(&policy);
    let denied_before = listener.accepted();
    let pipe_spawn = sandbox
        .spawn_with_pipe_pair(
            &policy,
            tcp_probe_command(&script, host, listener.port, Some(LOCAL_BLACKHOLE_DEADLINE)),
            "--remote-debugging-io-pipes",
        )
        .expect("spawn network-denied AppContainer through pipe-pair path");
    let rightkit_sandbox::WindowsPipeSpawn { child, io } = pipe_spawn;
    let output = child
        .wait_with_output(CHILD_DEADLINE)
        .expect("wait for network-denied AppContainer");
    drop(io);
    output_completed(&output, "network-denied AppContainer");
    let local_exit = output.status.and_then(|status| status.code());
    assert!(
        matches!(local_exit, Some(DENIED_EXIT | LOCAL_BLACKHOLE_EXIT)),
        "host-non-loopback control must return access-denied or explicit bounded-blackhole exit: {local_exit:?}"
    );
    assert!(
        !listener.wait_for_next_accept(denied_before),
        "network-denied AppContainer reached host listener"
    );
    listener.finish();
}
