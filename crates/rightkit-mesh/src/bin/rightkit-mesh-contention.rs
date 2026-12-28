//! Contention run: echo round trips on one mesh stream, first alone and then while a permitted bulk
//! Send runs between the same two endpoints. Loopback only, no relay, made-up bytes. Prints a JSON
//! receipt and exits 1 when the loaded p95 is over twice the unloaded p95.
//!
//! Arguments: `[echo samples per phase, default 500] [MiB per bulk send, default 32]`.

use std::io::{Read, Write};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::time::{Duration, Instant};

use rightkit_mesh::caps::{Kind, Refusal};
use rightkit_mesh::circle::Introduction;
use rightkit_mesh::endpoint::{BlockingStream, StreamService, SyncMesh};
use rightkit_mesh::{
    BulkReceiver, BulkSink, IntroOutcome, MemoryKeyStore, MeshError, MeshInit, MeshSettings, Offer,
    PeerInfo, PeerTrust, public_key_for_seed,
};
use tokio::io::AsyncReadExt;

const ECHO: &[u8] = b"bench/echo/1";
const PAYLOAD: usize = 64;
const BAR: f64 = 2.0;
const WAIT: Duration = Duration::from_secs(20);

#[derive(Debug)]
struct Only(PeerInfo);

impl PeerTrust for Only {
    fn peer(&self, endpoint: &[u8; 32]) -> Result<Option<PeerInfo>, MeshError> {
        Ok((*endpoint == self.0.endpoint).then(|| self.0.clone()))
    }
    fn peer_by_device(&self, device_id: &str) -> Result<Option<PeerInfo>, MeshError> {
        Ok((device_id == self.0.device_id).then(|| self.0.clone()))
    }
    fn members(&self) -> Result<Vec<PeerInfo>, MeshError> {
        Ok(vec![self.0.clone()])
    }
    fn is_revoked(&self, _endpoint: &[u8; 32]) -> Result<bool, MeshError> {
        Ok(false)
    }
    fn apply_introduction(
        &self,
        _from: &PeerInfo,
        _introduction: &Introduction,
    ) -> Result<IntroOutcome, MeshError> {
        Ok(IntroOutcome::AlreadyMember)
    }
    fn apply_revoke(&self, _from: &PeerInfo, _target: &str, _now_ms: u64) -> Result<(), MeshError> {
        Ok(())
    }
}

struct Echo;

impl StreamService for Echo {
    fn serve(&self, _peer: [u8; 32], mut stream: BlockingStream) {
        let mut buffer = [0u8; PAYLOAD];
        while stream.read_exact(&mut buffer).is_ok() {
            if stream.write_all(&buffer).is_err() || stream.flush().is_err() {
                break;
            }
        }
    }
}

#[derive(Debug)]
struct Discard(Arc<AtomicU64>);

struct Counter(Arc<AtomicU64>);

impl BulkSink for Counter {
    fn write(&mut self, chunk: &[u8]) -> Result<(), MeshError> {
        self.0.fetch_add(chunk.len() as u64, Ordering::Relaxed);
        Ok(())
    }
    fn finish(self: Box<Self>) -> Result<(), MeshError> {
        Ok(())
    }
    fn abort(self: Box<Self>) {}
}

impl BulkReceiver for Discard {
    fn begin(&self, _from: &PeerInfo, _offer: &Offer) -> Result<Box<dyn BulkSink>, Refusal> {
        Ok(Box::new(Counter(self.0.clone())))
    }
}

fn start(
    seed: u8,
    other: u8,
    received: Arc<AtomicU64>,
    scratch: &std::path::Path,
) -> Result<SyncMesh, MeshError> {
    let peer = PeerInfo {
        endpoint: public_key_for_seed(&[other; 32]),
        device_id: format!("dev_{other}"),
        platform: "linux".to_string(),
        display_name: None,
        guest: false,
    };
    SyncMesh::start_loopback_only(MeshInit {
        seed: [seed; 32],
        settings: MeshSettings {
            enabled: true,
            use_relay: false,
            local_discovery: false,
            accept_connections: true,
            ..MeshSettings::default()
        },
        trust: Arc::new(Only(peer)),
        keys: Arc::new(MemoryKeyStore::new()),
        budget_path: scratch.join(format!("budget-{seed}.json")),
        records: None,
        bulk: Some(Arc::new(Discard(received))),
        services: vec![(ECHO, Arc::new(Echo))],
        open_alpns: Vec::new(),
        guest_alpns: Vec::new(),
    })
}

fn percentile(samples: &[f64], p: f64) -> f64 {
    let mut sorted = samples.to_vec();
    sorted.sort_by(f64::total_cmp);
    let at = (sorted.len().saturating_sub(1) as f64 * p).round() as usize;
    sorted.get(at).copied().unwrap_or(0.0)
}

fn echoes(stream: &mut BlockingStream, samples: usize) -> (Vec<f64>, usize) {
    let mut times = Vec::with_capacity(samples);
    let mut failures = 0;
    let out = [7u8; PAYLOAD];
    let mut back = [0u8; PAYLOAD];
    for _ in 0..samples {
        let started = Instant::now();
        let answered = stream.write_all(&out).is_ok()
            && stream.flush().is_ok()
            && stream.read_exact(&mut back).is_ok();
        if answered && back == out {
            times.push(started.elapsed().as_secs_f64() * 1000.0);
        } else {
            failures += 1;
        }
        std::thread::sleep(Duration::from_millis(5));
    }
    (times, failures)
}

fn run(samples: usize, mib: u64) -> Result<bool, String> {
    let scratch = std::env::temp_dir().join(format!("mesh-contention-{}", std::process::id()));
    std::fs::create_dir_all(&scratch).map_err(|e| e.to_string())?;
    let received = Arc::new(AtomicU64::new(0));
    let failed = |e: MeshError| e.to_string();
    let near = start(1, 2, Arc::new(AtomicU64::new(0)), &scratch).map_err(failed)?;
    let far = start(2, 1, received.clone(), &scratch).map_err(failed)?;
    let peer = far.id();
    let addresses = far
        .mesh()
        .endpoint()
        .bound_sockets()
        .into_iter()
        .filter(std::net::SocketAddr::is_ipv4)
        .map(|a| std::net::SocketAddr::from(([127, 0, 0, 1], a.port())))
        .collect();
    near.note_addrs(&peer, addresses);
    let mut stream = near.open_stream(&peer, ECHO, WAIT).map_err(failed)?;
    echoes(&mut stream, 20);
    let (unloaded, unloaded_failures) = echoes(&mut stream, samples);

    let stop = AtomicBool::new(false);
    let size = mib * 1024 * 1024;
    let (loaded, loaded_failures, sends, send_error, moved, window) = std::thread::scope(|scope| {
        let sender = scope.spawn(|| {
            let mut sends = 0u32;
            while !stop.load(Ordering::Relaxed) {
                let offer = Offer {
                    id: format!("{:032x}", sends + 1),
                    kind: Kind::File,
                    name: "made-up.bin".to_string(),
                    size,
                    mime: None,
                };
                let data = tokio::io::repeat(0).take(size);
                let sent = near.block_on(near.mesh().send_bulk_until(&peer, offer, data, &stop));
                match sent {
                    Ok(_) => sends += 1,
                    Err(MeshError::Cancelled) => break,
                    Err(e) => return (sends, Some(e.to_string())),
                }
            }
            (sends, None)
        });
        let waiting = Instant::now();
        while received.load(Ordering::Relaxed) == 0 && waiting.elapsed() < WAIT {
            std::thread::sleep(Duration::from_millis(5));
        }
        let before = received.load(Ordering::Relaxed);
        let started = Instant::now();
        let (loaded, failures) = echoes(&mut stream, samples);
        let window = started.elapsed().as_secs_f64();
        let moved = received.load(Ordering::Relaxed) - before;
        stop.store(true, Ordering::Relaxed);
        let (sends, error) = sender
            .join()
            .unwrap_or_else(|_| (0, Some("the sender panicked".to_string())));
        (loaded, failures, sends, error, moved, window)
    });
    drop(stream);
    near.shutdown();
    far.shutdown();
    let _ = std::fs::remove_dir_all(&scratch);

    let base = percentile(&unloaded, 0.95);
    let busy = percentile(&loaded, 0.95);
    let ratio = if base > 0.0 { busy / base } else { 0.0 };
    let pass = moved > 0
        && send_error.is_none()
        && unloaded_failures + loaded_failures == 0
        && ratio <= BAR;
    println!(
        "{}",
        serde_json::json!({
            "bench": "mesh-contention",
            "scope": "two endpoints in one process over loopback, no relay, synthetic bytes",
            "echoSamples": samples,
            "echoPayloadBytes": PAYLOAD,
            "unloadedMs": { "p50": percentile(&unloaded, 0.5), "p95": base },
            "loadedMs": { "p50": percentile(&loaded, 0.5), "p95": busy },
            "p95Ratio": ratio,
            "bar": BAR,
            "bulkMiBPerSecondWhileEchoing": moved as f64 / 1048576.0 / window.max(0.001),
            "bulkSendsCompleted": sends,
            "bulkError": send_error,
            "echoFailures": unloaded_failures + loaded_failures,
            "pass": pass,
        })
    );
    Ok(pass)
}

fn main() -> std::process::ExitCode {
    let mut args = std::env::args().skip(1);
    let samples = args.next().and_then(|v| v.parse().ok()).unwrap_or(500);
    let mib = args.next().and_then(|v| v.parse().ok()).unwrap_or(32);
    match run(samples.max(30), mib.max(1)) {
        Ok(true) => std::process::ExitCode::SUCCESS,
        Ok(false) => std::process::ExitCode::from(1),
        Err(error) => {
            eprintln!("mesh-contention: {error}");
            std::process::ExitCode::from(2)
        }
    }
}
