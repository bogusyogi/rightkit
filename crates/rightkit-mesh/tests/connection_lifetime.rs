//! Two real endpoints on loopback: what a network change keeps and what a revoke ends.
use std::io::{Read, Write};
use std::net::{Ipv4Addr, SocketAddr};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use rightkit_mesh::{
    BlockingStream, IntroOutcome, Introduction, MemoryKeyStore, MeshError, MeshInit, MeshSettings,
    PeerInfo, PeerTrust, StreamService, SyncMesh, public_key_for_seed,
};

const ALPN: &[u8] = b"test/echo/1";
const WAIT: Duration = Duration::from_secs(10);

#[derive(Debug)]
struct Paired(Mutex<Vec<[u8; 32]>>);

impl Paired {
    fn revoke(&self, peer: &[u8; 32]) {
        self.0.lock().expect("trust").retain(|p| p != peer);
    }
}

impl PeerTrust for Paired {
    fn peer(&self, endpoint: &[u8; 32]) -> Result<Option<PeerInfo>, MeshError> {
        let known = self.0.lock().expect("trust").contains(endpoint);
        Ok(known.then(|| PeerInfo {
            endpoint: *endpoint,
            device_id: "dev_test".to_string(),
            platform: "linux".to_string(),
            display_name: None,
            guest: false,
        }))
    }
    fn peer_by_device(&self, _: &str) -> Result<Option<PeerInfo>, MeshError> {
        Ok(None)
    }
    fn members(&self) -> Result<Vec<PeerInfo>, MeshError> {
        Ok(Vec::new())
    }
    fn is_revoked(&self, _: &[u8; 32]) -> Result<bool, MeshError> {
        Ok(false)
    }
    fn apply_introduction(
        &self,
        _: &PeerInfo,
        _: &Introduction,
    ) -> Result<IntroOutcome, MeshError> {
        Ok(IntroOutcome::Revoked)
    }
    fn apply_revoke(&self, _: &PeerInfo, _: &str, _: u64) -> Result<(), MeshError> {
        Ok(())
    }
}

struct Echo;

impl StreamService for Echo {
    fn serve(&self, _: [u8; 32], mut stream: BlockingStream) {
        let mut byte = [0u8; 1];
        while stream.read_exact(&mut byte).is_ok() && stream.write_all(&byte).is_ok() {}
    }
}

struct Device {
    mesh: SyncMesh,
    trust: Arc<Paired>,
}

fn device(seed: u8, peer_seed: u8, dir: &std::path::Path) -> Device {
    let trust = Arc::new(Paired(Mutex::new(vec![public_key_for_seed(
        &[peer_seed; 32],
    )])));
    let mesh = SyncMesh::start_loopback_only(MeshInit {
        seed: [seed; 32],
        settings: MeshSettings::for_device_link(None, true, false),
        trust: trust.clone(),
        keys: Arc::new(MemoryKeyStore::new()),
        budget_path: dir.join(format!("budget-{seed}.json")),
        records: None,
        bulk: None,
        services: vec![(ALPN, Arc::new(Echo))],
        open_alpns: Vec::new(),
        guest_alpns: Vec::new(),
    })
    .expect("a mesh");
    let bound = mesh.mesh().endpoint().bound_sockets();
    assert!(
        !bound.is_empty() && bound.iter().all(|s| s.ip().is_loopback()),
        "bound beyond loopback: {bound:?}"
    );
    Device { mesh, trust }
}

fn pair(dir: &std::path::Path) -> (Device, Device) {
    let (a, b) = (device(1, 2, dir), device(2, 1, dir));
    let port = b
        .mesh
        .mesh()
        .endpoint()
        .bound_sockets()
        .iter()
        .find(|s| s.is_ipv4())
        .expect("an IPv4 socket")
        .port();
    a.mesh.note_addrs(
        &b.mesh.id(),
        vec![SocketAddr::from((Ipv4Addr::LOCALHOST, port))],
    );
    (a, b)
}

fn echoes(stream: &mut BlockingStream) -> bool {
    let mut back = [0u8; 1];
    stream.write_all(b"x").is_ok() && stream.read_exact(&mut back).is_ok() && back == *b"x"
}

#[test]
fn a_stream_survives_a_network_change_and_ends_at_the_dialers_revoke() {
    let dir = tempfile::tempdir().expect("a folder");
    let (a, b) = pair(dir.path());
    let peer = b.mesh.id();
    let mut stream = a.mesh.open_stream(&peer, ALPN, WAIT).expect("a stream");
    assert!(echoes(&mut stream));
    a.mesh.network_change();
    b.mesh.network_change();
    assert!(echoes(&mut stream), "the network change ended the stream");
    a.trust.revoke(&peer);
    a.mesh.close_peer(&peer);
    assert!(!echoes(&mut stream), "the revoke left the stream open");
}

#[test]
fn the_accepting_side_revokes_a_stream_it_serves() {
    let dir = tempfile::tempdir().expect("a folder");
    let (a, b) = pair(dir.path());
    let mut stream = a
        .mesh
        .open_stream(&b.mesh.id(), ALPN, WAIT)
        .expect("a stream");
    assert!(echoes(&mut stream));
    b.mesh.network_change();
    b.trust.revoke(&a.mesh.id());
    b.mesh.close_peer(&a.mesh.id());
    assert!(!echoes(&mut stream), "the revoke left the stream open");
}

#[test]
fn a_revoke_ends_an_uncached_connection_that_only_its_stream_holds() {
    let dir = tempfile::tempdir().expect("a folder");
    let (a, b) = pair(dir.path());
    let peer = b.mesh.id();
    let (mut send, mut recv) = a.mesh.block_on(async {
        let connection = a.mesh.mesh().connect(&peer, ALPN).await.expect("a dial");
        let (mut send, mut recv) = connection.open_bi().await.expect("a stream");
        send.write_all(b"\0x").await.expect("a write");
        let mut back = [0u8; 1];
        recv.read_exact(&mut back).await.expect("an echo");
        (send, recv)
    });
    a.mesh.network_change();
    a.trust.revoke(&peer);
    a.mesh.close_peer(&peer);
    let alive = a.mesh.block_on(async {
        let mut back = [0u8; 1];
        send.write_all(b"y").await.is_ok() && recv.read_exact(&mut back).await.is_ok()
    });
    assert!(!alive, "the revoke left the stream open");
}
