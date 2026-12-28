//! A phone's SSH tunnel between two real endpoints on loopback: refused without the `terminal`
//! scope, and ended at both ends when the scope goes off and the host closes the phone's
//! connections.
use std::io::{Read, Write};
use std::net::{Ipv4Addr, SocketAddr, TcpListener};
use std::sync::Arc;
use std::time::Duration;

use rightkit_mesh::devicelink::phone_policy::PolicyStore;
use rightkit_mesh::tcp_tunnel::{self, FarRefusal, TunnelLimits};
use rightkit_mesh::{
    BlockingStream, IntroOutcome, Introduction, MemoryKeyStore, MeshError, MeshInit, MeshSettings,
    PeerInfo, PeerTrust, StreamService, SyncMesh, public_key_for_seed,
};

const ALPN: &[u8] = b"test/ssh/1";
const WAIT: Duration = Duration::from_secs(10);
const LIMITS: TunnelLimits = TunnelLimits {
    local_connect: WAIT,
    status: WAIT,
    client: WAIT,
    read: WAIT,
    write: WAIT,
    buffer_bytes: 1024,
    thread_name: "test-tunnel-up",
};

#[derive(Debug)]
struct Paired([u8; 32]);

impl PeerTrust for Paired {
    fn peer(&self, endpoint: &[u8; 32]) -> Result<Option<PeerInfo>, MeshError> {
        Ok((*endpoint == self.0).then(|| PeerInfo {
            endpoint: *endpoint,
            device_id: "dev_test".to_string(),
            platform: "ios".to_string(),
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

struct Tunnel {
    policy: Arc<PolicyStore>,
    port: u16,
}

impl StreamService for Tunnel {
    fn serve(&self, _: [u8; 32], stream: BlockingStream) {
        let allowed = self.policy.terminal_allowed("dev_test", "p1");
        tcp_tunnel::serve(stream, allowed, self.port, LIMITS, drop, drop);
    }
}

fn mesh(
    seed: u8,
    peer_seed: u8,
    dir: &std::path::Path,
    services: Vec<(&'static [u8], Arc<dyn StreamService>)>,
) -> SyncMesh {
    let mesh = SyncMesh::start_loopback_only(MeshInit {
        seed: [seed; 32],
        settings: MeshSettings::for_device_link(None, true, false),
        trust: Arc::new(Paired(public_key_for_seed(&[peer_seed; 32]))),
        keys: Arc::new(MemoryKeyStore::new()),
        budget_path: dir.join(format!("budget-{seed}.json")),
        records: None,
        bulk: None,
        services,
        open_alpns: Vec::new(),
        guest_alpns: Vec::new(),
    })
    .expect("a mesh");
    let bound = mesh.mesh().endpoint().bound_sockets();
    assert!(
        !bound.is_empty() && bound.iter().all(|s| s.ip().is_loopback()),
        "bound beyond loopback: {bound:?}"
    );
    mesh
}

#[test]
fn a_phone_tunnel_needs_the_terminal_scope_and_ends_when_it_goes_off() {
    let dir = std::env::temp_dir().join(format!("rk-terminal-tunnel-{}", std::process::id()));
    std::fs::create_dir_all(&dir).expect("a folder");
    let policy = Arc::new(PolicyStore::new(dir.join("phone-access.json")));
    let ssh = TcpListener::bind((Ipv4Addr::LOCALHOST, 0)).expect("a local server");
    let port = ssh.local_addr().expect("its address").port();

    let tunnel = Tunnel {
        policy: policy.clone(),
        port,
    };
    let computer = mesh(2, 1, &dir, vec![(ALPN, Arc::new(tunnel))]);
    let phone = mesh(1, 2, &dir, Vec::new());
    let direct = computer
        .mesh()
        .endpoint()
        .bound_sockets()
        .iter()
        .find(|s| s.is_ipv4())
        .expect("an IPv4 socket")
        .port();
    phone.mesh().note_addrs(
        &computer.id(),
        vec![SocketAddr::from((Ipv4Addr::LOCALHOST, direct))],
    );
    let open = || {
        phone
            .open_stream(&computer.id(), ALPN, WAIT)
            .expect("a stream")
    };

    let mut refused = open();
    assert_eq!(
        tcp_tunnel::read_status(&mut refused, LIMITS),
        Err(FarRefusal::NotOwner)
    );

    policy.set_terminal("dev_test", "p1", true).expect("on");
    let mut stream = open();
    assert_eq!(tcp_tunnel::read_status(&mut stream, LIMITS), Ok(()));
    let (mut served, _) = ssh.accept().expect("the tunnel dials the server");
    served.set_read_timeout(Some(WAIT)).expect("a timeout");
    stream.write_all(b"x").expect("a write");
    let mut byte = [0u8; 1];
    served.read_exact(&mut byte).expect("carried to the server");

    policy.set_terminal("dev_test", "p1", false).expect("off");
    computer.close_peer(&phone.id());
    assert_eq!(served.read(&mut byte).expect("the server's end closes"), 0);
    assert!(stream.read_exact(&mut byte).is_err());

    std::fs::remove_dir_all(&dir).expect("cleanup");
}
