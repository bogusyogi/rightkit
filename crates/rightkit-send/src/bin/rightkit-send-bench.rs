//! Send benchmark: a real receiving `Service` in a second process and the real send path, over
//! loopback with made-up bytes. Prints a JSON receipt with no paths, names or fingerprints.
//!
//! Arguments: `[runs, default 30] [file MiB, default 16]`.
//! Multicast and Bonjour discovery do not run on loopback; `probeMs` is the `/info` answer time.

use std::io::{BufRead, BufReader, Read};
use std::net::{IpAddr, Ipv4Addr, TcpStream};
use std::path::{Path, PathBuf};
use std::process::{Command, ExitCode, Stdio};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, PoisonError};
use std::time::{Duration, Instant};

use rightkit_child_process::{process_usage, process_usage_of};
use rightkit_send::proto::{self, DeviceInfo};
use rightkit_send::send::{self, Outcome, Peer, SendItem};
use rightkit_send::{Config, Identity, Policy, Service, TrustState, net};

const LIMIT: Duration = Duration::from_secs(10);

fn serve(root: &Path, sender: &str) -> Result<(), String> {
    let config = Config {
        product_name: "Bench".into(),
        alias: "receiver".into(),
        port: 0,
        device_type: "headless".into(),
        device_model: String::new(),
        save_dir: root.join("save"),
        trust_path: root.join("trust.json"),
        user_agent: "Bench/1".into(),
        quarantine_agent: "Bench".into(),
        temp_suffix: ".bench-part".into(),
        log_prefix: "bench:".into(),
        policy: Policy::default(),
    };
    std::fs::create_dir_all(&config.save_dir).map_err(|e| e.to_string())?;
    let identity = Identity::generate("Bench receiver").map_err(|e| e.to_string())?;
    let service = Service::start_loopback(config, identity, Arc::new(|_| {}))
        .map_err(|e| format!("{e:?}"))?;
    service
        .set_trust(sender, TrustState::Allow)
        .map_err(|e| format!("{e:?}"))?;
    println!("{} {}", service.bound_port(), service.fingerprint());
    let _ = std::io::stdin().read_to_end(&mut Vec::new());
    service.stop();
    Ok(())
}

fn files(dir: &Path) -> Vec<(PathBuf, u64)> {
    let Ok(entries) = std::fs::read_dir(dir) else {
        return Vec::new();
    };
    let mut found = Vec::new();
    for entry in entries.flatten() {
        match entry.metadata() {
            Ok(meta) if meta.is_dir() => found.extend(files(&entry.path())),
            Ok(meta) => found.push((entry.path(), meta.len())),
            Err(_) => {}
        }
    }
    found
}

fn clear(dir: &Path) {
    for (path, _) in files(dir) {
        let _ = std::fs::remove_file(path);
    }
}

#[derive(Default)]
struct Sent {
    accepted_ms: Option<f64>,
    first_byte_ms: Option<f64>,
    cancelled_at: Option<Instant>,
    total_ms: f64,
    outcome: Option<Outcome>,
}

fn ms(since: Instant) -> f64 {
    since.elapsed().as_secs_f64() * 1000.0
}

fn send_once(me: &DeviceInfo, peer: &Peer, entries: &[send::Entry], cancel_midway: bool) -> Sent {
    let mut sent = Sent::default();
    let cancel = AtomicBool::new(false);
    let socket: Mutex<Option<TcpStream>> = Mutex::new(None);
    let started = Instant::now();
    let register = |stream: Option<TcpStream>| {
        *socket.lock().unwrap_or_else(PoisonError::into_inner) = stream;
    };
    let outcome = send::deliver(me, peer, entries, false, &cancel, &register, &mut |p| {
        if p.accepted && sent.accepted_ms.is_none() {
            sent.accepted_ms = Some(ms(started));
        }
        if p.done > 0 && sent.first_byte_ms.is_none() {
            sent.first_byte_ms = Some(ms(started));
            if cancel_midway {
                sent.cancelled_at = Some(Instant::now());
                cancel.store(true, Ordering::Relaxed);
                if let Some(s) = socket
                    .lock()
                    .unwrap_or_else(PoisonError::into_inner)
                    .as_ref()
                {
                    let _ = s.shutdown(std::net::Shutdown::Both);
                }
            }
        }
    });
    sent.total_ms = ms(started);
    sent.outcome = outcome.ok();
    sent
}

fn percentile(samples: &[f64], p: f64) -> Option<f64> {
    let mut sorted = samples.to_vec();
    sorted.sort_by(f64::total_cmp);
    let at = (sorted.len().checked_sub(1)? as f64 * p).round() as usize;
    sorted.get(at).copied()
}

fn summary(samples: &[f64]) -> serde_json::Value {
    serde_json::json!({
        "n": samples.len(),
        "p50": percentile(samples, 0.5),
        "p95": percentile(samples, 0.95),
    })
}

fn bench(runs: usize, mib: u64, root: &Path) -> Result<bool, String> {
    let identity = Identity::generate("Bench sender").map_err(|e| e.to_string())?;
    let exe = std::env::current_exe().map_err(|e| e.to_string())?;
    let mut child = Command::new(exe)
        .arg("serve")
        .arg(root)
        .arg(&identity.fingerprint)
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .spawn()
        .map_err(|e| e.to_string())?;
    let report = measure(runs, mib, root, &identity, &mut child);
    drop(child.stdin.take());
    let _ = child.wait();
    report
}

fn measure(
    runs: usize,
    mib: u64,
    root: &Path,
    identity: &Identity,
    child: &mut std::process::Child,
) -> Result<bool, String> {
    let mut line = String::new();
    let out = child.stdout.take().ok_or("no receiver output")?;
    BufReader::new(out)
        .read_line(&mut line)
        .map_err(|e| e.to_string())?;
    let (port, fingerprint) = line
        .trim()
        .split_once(' ')
        .ok_or("receiver did not start")?;
    let port: u16 = port.parse().map_err(|_| "bad port")?;
    net::set_client_identity(identity);
    let localhost = IpAddr::V4(Ipv4Addr::LOCALHOST);
    let peer = Peer {
        ip: localhost,
        port,
        https: true,
        fingerprint: fingerprint.to_string(),
        alias: "receiver".into(),
    };
    let wrong = Peer {
        fingerprint: identity.fingerprint.clone(),
        ..peer.clone()
    };
    let me = DeviceInfo {
        alias: "sender".into(),
        version: proto::VERSION.to_string(),
        device_model: None,
        device_type: Some("headless".into()),
        fingerprint: identity.fingerprint.clone(),
        port: 0,
        protocol: "https".into(),
        download: false,
        announce: None,
    };
    let size = mib * 1024 * 1024;
    let source = root.join("made-up.bin");
    std::fs::write(&source, vec![0x5a_u8; size as usize]).map_err(|e| e.to_string())?;
    let entries = send::expand(&[SendItem::Path(source)]).map_err(|e| format!("{e:?}"))?;
    let save = root.join("save");

    let (mut probe, mut accepted, mut first, mut complete) =
        (Vec::new(), Vec::new(), Vec::new(), Vec::new());
    let (mut goodput, mut clean) = (Vec::new(), Vec::new());
    let (mut send_failures, mut cancel_failures, mut wrong_delivered) = (0, 0, 0);
    for _ in 0..runs {
        let endpoint = net::Endpoint {
            ip: localhost,
            port,
            https: true,
            fingerprint,
        };
        let started = Instant::now();
        let info = format!("{}/info", proto::API);
        if net::request_json(endpoint, "GET", &info, None, LIMIT).is_ok_and(|r| r.status == 200) {
            probe.push(ms(started));
        }

        let sent = send_once(&me, &peer, &entries, false);
        let arrived = files(&save).iter().any(|(_, len)| *len == size);
        if sent.outcome == Some(Outcome::Done) && arrived {
            accepted.extend(sent.accepted_ms);
            first.extend(sent.first_byte_ms);
            complete.push(sent.total_ms);
            goodput.push(mib as f64 / (sent.total_ms / 1000.0));
        } else {
            send_failures += 1;
        }
        clear(&save);

        let cancelled = send_once(&me, &peer, &entries, true);
        match (cancelled.outcome, cancelled.cancelled_at) {
            (Some(Outcome::Cancelled), Some(at)) => {
                while !files(&save).is_empty() && at.elapsed() < LIMIT {
                    std::thread::sleep(Duration::from_millis(1));
                }
                if files(&save).is_empty() {
                    clean.push(ms(at));
                } else {
                    cancel_failures += 1;
                }
            }
            _ => cancel_failures += 1,
        }
        clear(&save);

        let misdirected = send_once(&me, &wrong, &entries, false);
        if misdirected.outcome == Some(Outcome::Done) || !files(&save).is_empty() {
            wrong_delivered += 1;
        }
        clear(&save);
    }

    let mib_of = |bytes: u64| bytes as f64 / 1_048_576.0;
    let own = process_usage().map_err(|e| e.to_string())?;
    let other = std::num::NonZeroU32::new(child.id())
        .and_then(|pid| process_usage_of(pid).ok())
        .map(|u| u.usage);
    let pass = send_failures + cancel_failures + wrong_delivered == 0 && probe.len() == runs;
    println!(
        "{}",
        serde_json::json!({
            "bench": "send-loopback",
            "version": env!("CARGO_PKG_VERSION"),
            "scope": "two processes over loopback, synthetic file; multicast and Bonjour discovery not measured",
            "runs": runs,
            "fileMiB": mib,
            "probeMs": summary(&probe),
            "acceptedMs": summary(&accepted),
            "firstByteSentMs": summary(&first),
            "completionMs": summary(&complete),
            "goodputMiBPerSecond": summary(&goodput),
            "cancelToCleanMs": summary(&clean),
            "sendFailures": send_failures,
            "cancelFailures": cancel_failures,
            "wrongTargetAttempts": runs,
            "wrongTargetDelivered": wrong_delivered,
            "sender": { "cpuSeconds": own.cpu_seconds, "residentMiB": mib_of(own.resident_bytes) },
            "receiver": other.map(|u| serde_json::json!({
                "cpuSeconds": u.cpu_seconds,
                "residentMiB": mib_of(u.resident_bytes),
            })),
            "pass": pass,
        })
    );
    Ok(pass)
}

fn main() -> ExitCode {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let result = if let [mode, root, sender] = args.as_slice()
        && mode == "serve"
    {
        serve(Path::new(root), sender).map(|()| true)
    } else {
        let runs = args.first().and_then(|v| v.parse().ok()).unwrap_or(30);
        let mib = args.get(1).and_then(|v| v.parse().ok()).unwrap_or(16);
        let root = std::env::temp_dir().join(format!("send-bench-{}", proto::random_hex(4)));
        let result = std::fs::create_dir_all(&root)
            .map_err(|e| e.to_string())
            .and_then(|()| bench(usize::max(runs, 1), u64::max(mib, 1), &root));
        let _ = std::fs::remove_dir_all(&root);
        result
    };
    match result {
        Ok(true) => ExitCode::SUCCESS,
        Ok(false) => ExitCode::from(1),
        Err(error) => {
            eprintln!("send-bench: {error}");
            ExitCode::from(2)
        }
    }
}
