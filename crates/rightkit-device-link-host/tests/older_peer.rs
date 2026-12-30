//! A Send from this build to an older one, between real endpoints on loopback (bogusyogi/prana#562):
//! a peer with no hello protocol, a peer whose hello lacks the file list, and a current peer.
//! The sender side maps the mesh as `share_link.rs` does.
use std::io::Read;
use std::net::{Ipv4Addr, SocketAddr};
use std::path::{Path, PathBuf};
use std::sync::atomic::AtomicBool;
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use iroh::endpoint::{Connection, RelayMode, presets};
use iroh::protocol::{AcceptError, ProtocolHandler, Router};
use iroh::{Endpoint, SecretKey};
use rightkit_mesh::pump::send_blocking;
use rightkit_mesh::small_item::{self, SmallHost};
use rightkit_mesh::{
    BlockingStream, BulkReceiver, BulkSink, Delivery, IntroOutcome, Introduction, Kind,
    MemoryKeyStore, MeshError, MeshInit, MeshSettings, Offer, PeerHello, PeerInfo, PeerTrust,
    Refusal, StreamService, SyncMesh, public_key_for_seed,
};
use rightkit_send::SendItem;
use rightkit_send::batch::{self, Batch, BatchEnd, BatchFile, BatchHost, BatchNote, BatchWaits};
use rightkit_send::peer_gate::PeerHello as GateHello;
use rightkit_send::resend::SendPlan;
use rightkit_send::transport::{FileDelivery, FileFailure, SmallFailure, SmallStage};

const SMALL: &[u8] = b"test/small/1";
const WAIT: Duration = Duration::from_secs(10);
const MAX: usize = 1 << 20;
const SENDER: u8 = 1;
const PEER: u8 = 2;
const OLD_BUILD: &str = "0.1.0+old";

#[derive(Debug)]
struct Paired([u8; 32]);

impl PeerTrust for Paired {
    fn peer(&self, endpoint: &[u8; 32]) -> Result<Option<PeerInfo>, MeshError> {
        Ok((*endpoint == self.0).then(|| PeerInfo {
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

/// What a peer received: small items and saved files.
#[derive(Debug)]
struct Received {
    folder: PathBuf,
    items: Mutex<usize>,
    offers: Mutex<usize>,
}

impl Received {
    fn new(folder: PathBuf) -> Arc<Self> {
        std::fs::create_dir_all(&folder).expect("a folder");
        Arc::new(Self {
            folder,
            items: Mutex::new(0),
            offers: Mutex::new(0),
        })
    }
    fn files(&self) -> Vec<PathBuf> {
        let mut found = Vec::new();
        let mut folders = vec![self.folder.clone()];
        while let Some(folder) = folders.pop() {
            for entry in std::fs::read_dir(folder).expect("listing") {
                let path = entry.expect("entry").path();
                if path.is_dir() {
                    folders.push(path);
                } else {
                    found.push(path);
                }
            }
        }
        found
    }
}

struct Small(Arc<Received>, u8);

impl SmallHost for Small {
    fn take(&self, _: &[u8]) -> u8 {
        *self.0.items.lock().expect("items") += 1;
        self.1
    }
    fn frame_failed(&self, _: &str, _: Option<String>) {}
    fn peer_gone(&self, _: std::io::Result<()>) {}
}

impl StreamService for Small {
    fn serve(&self, _: [u8; 32], mut stream: BlockingStream) {
        small_item::serve(self, &mut stream, MAX, WAIT);
    }
}

struct Sink(std::fs::File, PathBuf, PathBuf);

impl BulkSink for Sink {
    fn write(&mut self, chunk: &[u8]) -> Result<(), MeshError> {
        std::io::Write::write_all(&mut self.0, chunk).map_err(|e| MeshError::Stream(e.to_string()))
    }
    fn finish(self: Box<Self>) -> Result<(), MeshError> {
        std::fs::rename(&self.1, &self.2).map_err(|e| MeshError::Stream(e.to_string()))
    }
    fn abort(self: Box<Self>) {
        let _ = std::fs::remove_file(&self.1);
    }
}

#[derive(Debug)]
struct Files(Arc<Received>);

impl BulkReceiver for Files {
    fn begin(&self, _: &PeerInfo, offer: &Offer) -> Result<Box<dyn BulkSink>, Refusal> {
        *self.0.offers.lock().expect("offers") += 1;
        let name = Path::new(&offer.name).file_name().expect("a name");
        let done = self.0.folder.join(name);
        let part = done.with_extension("part");
        let file = std::fs::File::create(&part).expect("a part file");
        Ok(Box::new(Sink(file, part, done)))
    }
}

/// A running endpoint and the port it listens on.
fn mesh(seed: u8, other: u8, dir: &Path, init: impl FnOnce(&mut MeshInit)) -> (SyncMesh, u16) {
    let mut settings = MeshSettings::for_device_link(None, true, false);
    settings.hello_build = "0.2.0+new".to_string();
    let mut start = MeshInit {
        seed: [seed; 32],
        settings,
        trust: Arc::new(Paired(public_key_for_seed(&[other; 32]))),
        keys: Arc::new(MemoryKeyStore::new()),
        budget_path: dir.join(format!("budget-{seed}.json")),
        records: None,
        bulk: None,
        services: Vec::new(),
        open_alpns: Vec::new(),
        guest_alpns: Vec::new(),
    };
    init(&mut start);
    let mesh = SyncMesh::start_loopback_only(start).expect("a mesh");
    let port = mesh
        .mesh()
        .endpoint()
        .bound_sockets()
        .iter()
        .find(|s| s.is_ipv4())
        .expect("an IPv4 socket")
        .port();
    (mesh, port)
}

/// A current Pulse: the hello with the file list, the small items and the files.
fn current(received: &Arc<Received>, dir: &Path) -> (SyncMesh, u16) {
    mesh(PEER, SENDER, dir, |init| {
        init.settings.hello_caps = vec!["send-manifest".to_string()];
        init.services = vec![(
            SMALL,
            Arc::new(Small(received.clone(), small_item::HANDLED)),
        )];
        init.bulk = Some(Arc::new(Files(received.clone())));
    })
}

/// A Pulse with the hello but without the file list: it drops an item it cannot read.
fn without_the_capability(received: &Arc<Received>, dir: &Path) -> (SyncMesh, u16) {
    mesh(PEER, SENDER, dir, |init| {
        init.settings.hello_build = OLD_BUILD.to_string();
        init.services = vec![(
            SMALL,
            Arc::new(Small(received.clone(), small_item::DROPPED)),
        )];
        init.bulk = Some(Arc::new(Files(received.clone())));
    })
}

/// A Pulse from before the hello: only the small-item protocol, which drops what it cannot read.
#[derive(Debug, Clone)]
struct BeforeHello(Arc<Received>);

impl ProtocolHandler for BeforeHello {
    async fn accept(&self, connection: Connection) -> Result<(), AcceptError> {
        while let Ok((mut send, mut recv)) = connection.accept_bi().await {
            let mut head = [0u8; 5];
            if recv.read_exact(&mut head).await.is_err() {
                continue;
            }
            let length = u32::from_be_bytes([head[1], head[2], head[3], head[4]]) as usize;
            let mut body = vec![0u8; length.min(MAX)];
            if recv.read_exact(&mut body).await.is_err() {
                continue;
            }
            *self.0.items.lock().expect("items") += 1;
            if send.write_all(&[small_item::DROPPED]).await.is_err() || send.finish().is_err() {
                continue;
            }
        }
        Ok(())
    }
}

fn before_hello(sender: &SyncMesh, received: &Arc<Received>) -> (Router, u16) {
    sender.block_on(async {
        let endpoint = Endpoint::builder(presets::Minimal)
            .secret_key(SecretKey::from_bytes(&[PEER; 32]))
            .relay_mode(RelayMode::Disabled)
            .clear_ip_transports()
            .bind_addr((Ipv4Addr::LOCALHOST, 0))
            .expect("an address")
            .bind()
            .await
            .expect("an endpoint");
        let port = endpoint
            .bound_sockets()
            .iter()
            .find(|s| s.is_ipv4())
            .expect("an IPv4 socket")
            .port();
        let router = Router::builder(endpoint)
            .accept(SMALL, BeforeHello(received.clone()))
            .spawn();
        (router, port)
    })
}

struct Sender {
    mesh: Arc<SyncMesh>,
    peer: [u8; 32],
}

impl Sender {
    fn new(dir: &Path) -> Self {
        let (mesh, _) = mesh(SENDER, PEER, dir, |_| {});
        Self {
            mesh: Arc::new(mesh),
            peer: public_key_for_seed(&[PEER; 32]),
        }
    }
    fn dials(&self, port: u16) {
        self.mesh.note_addrs(
            &self.peer,
            vec![SocketAddr::from((Ipv4Addr::LOCALHOST, port))],
        );
    }
    /// Wait until the hello asked for by a send has answered.
    fn heard(&self) -> PeerHello {
        let until = Instant::now() + WAIT;
        loop {
            let hello = self.mesh.peer_hello(&self.peer);
            if hello != PeerHello::Unknown || Instant::now() >= until {
                return hello;
            }
            std::thread::sleep(Duration::from_millis(50));
        }
    }
    fn send(self: &Arc<Self>, path: &Path) -> Result<(), BatchEnd> {
        let entries =
            rightkit_send::send::expand(&[SendItem::Path(path.to_path_buf())]).expect("the files");
        let plan: SendPlan<()> = SendPlan::new(entries.len(), None, false);
        batch::run(
            self,
            Batch {
                plan: &plan,
                entries,
                clipboard: false,
                extra: None,
                waits: BatchWaits {
                    start: WAIT,
                    stall: WAIT,
                    confirm: |_| WAIT,
                    abort_grace: WAIT,
                },
                thread: "test-send-file",
            },
            &AtomicBool::new(false),
        )
    }
}

fn view(hello: PeerHello) -> GateHello {
    match hello {
        PeerHello::Known { build, caps } => GateHello::Known { build, caps },
        PeerHello::Legacy => GateHello::Legacy,
        PeerHello::Unknown => GateHello::Unknown,
    }
}

impl BatchHost for Sender {
    fn hello(&self) -> GateHello {
        view(self.mesh.peer_hello(&self.peer))
    }
    fn hello_again(&self) -> GateHello {
        view(self.mesh.peer_hello_now(&self.peer))
    }
    fn send_live(&self, _: SmallStage, item: &[u8]) -> Result<(), SmallFailure> {
        let plan = small_item::SendPlan {
            alpn: SMALL,
            max: MAX,
            dial_wait: WAIT,
            answer_wait: WAIT,
        };
        match small_item::send(
            &self.mesh,
            &self.peer,
            item,
            &plan,
            |_, _, _| {},
            std::thread::sleep,
        ) {
            Ok(small_item::HANDLED) => Ok(()),
            Ok(small_item::DROPPED) => Err(SmallFailure::Declined),
            Ok(_) => Err(SmallFailure::Unsupported),
            Err(_) => Err(SmallFailure::NoAnswer),
        }
    }
    fn send_file(
        &self,
        file: &BatchFile,
        data: &mut (dyn Read + Send),
        progress: &(dyn Fn(u64) + Sync),
        cancel: &AtomicBool,
    ) -> Result<FileDelivery, FileFailure> {
        let offer = Offer {
            id: file.id.clone(),
            kind: Kind::File,
            name: file.name.clone(),
            size: file.size,
            mime: Some(file.mime.clone()),
        };
        match send_blocking(&self.mesh, &self.peer, offer, data, progress, cancel) {
            Ok(Delivery::Saved) => Ok(FileDelivery::Saved),
            Ok(Delivery::AlreadyCommitted) => Ok(FileDelivery::AlreadyCommitted),
            Ok(Delivery::SavedNoReceipt) => Ok(FileDelivery::SavedNoReceipt),
            Err(_) => Err(FileFailure::Lost),
        }
    }
    fn route(&self) -> Option<&'static str> {
        None
    }
    fn note(&self, _: BatchNote<'_>) {}
    fn result_unread(&self) {}
    fn worker_ended(&self, joined: std::thread::Result<()>) {
        joined.expect("the file worker");
    }
}

struct Case {
    dir: PathBuf,
    file: PathBuf,
    bytes: Vec<u8>,
}

impl Case {
    fn new(name: &str) -> Self {
        let dir = std::env::temp_dir().join(format!("rk-older-peer-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).expect("a folder");
        let file = dir.join("report.bin");
        let bytes: Vec<u8> = (0..200_000u32).map(|n| (n % 251) as u8).collect();
        std::fs::write(&file, &bytes).expect("a file to send");
        Self { dir, file, bytes }
    }

    fn arrives(&self, sender: &Arc<Sender>, received: &Received) {
        sender.send(&self.file).expect("a current peer takes it");
        let files = received.files();
        assert_eq!(files.len(), 1, "{files:?}");
        assert_eq!(std::fs::read(&files[0]).expect("the copy"), self.bytes);
    }

    /// Nothing was taken or left behind over there, and the file here is untouched.
    fn nothing_moved(&self, received: &Received) {
        assert_eq!(*received.offers.lock().expect("offers"), 0);
        assert!(received.files().is_empty(), "{:?}", received.files());
        assert_eq!(std::fs::read(&self.file).expect("the file"), self.bytes);
    }
}

#[test]
fn a_current_peer_takes_the_files() {
    let case = Case::new("current");
    let received = Received::new(case.dir.join("peer"));
    let (_peer, port) = current(&received, &case.dir);
    let sender = Arc::new(Sender::new(&case.dir));
    sender.dials(port);
    case.arrives(&sender, &received);
}

#[test]
fn a_peer_from_before_the_hello_gets_nothing_until_it_is_updated() {
    let case = Case::new("before-hello");
    let received = Received::new(case.dir.join("peer"));
    let sender = Arc::new(Sender::new(&case.dir));
    let (old, port) = before_hello(&sender.mesh, &received);
    sender.dials(port);

    // Before its hello is in, the file list goes out and is dropped: not a success.
    let first = sender.send(&case.file);
    assert!(
        matches!(
            first,
            Err(BatchEnd::Item {
                failure: SmallFailure::Declined,
                stage: SmallStage::Manifest
            } | BatchEnd::Older { build: None })
        ),
        "{first:?}"
    );
    assert_eq!(sender.heard(), PeerHello::Legacy);
    let second = sender.send(&case.file);
    assert!(
        matches!(second, Err(BatchEnd::Older { build: None })),
        "{second:?}"
    );
    case.nothing_moved(&received);

    sender
        .mesh
        .block_on(old.shutdown())
        .expect("the old Pulse quits");
    let (_new, port) = current(&received, &case.dir);
    sender.dials(port);
    case.arrives(&sender, &received);
}

#[test]
fn a_peer_without_the_file_list_gets_nothing_until_it_is_updated() {
    let case = Case::new("no-capability");
    let received = Received::new(case.dir.join("peer"));
    let sender = Arc::new(Sender::new(&case.dir));
    let (old, port) = without_the_capability(&received, &case.dir);
    sender.dials(port);

    let first = sender.send(&case.file);
    assert!(
        matches!(
            first,
            Err(BatchEnd::Item {
                failure: SmallFailure::Declined,
                stage: SmallStage::Manifest
            } | BatchEnd::Older { .. })
        ),
        "{first:?}"
    );
    assert!(matches!(sender.heard(), PeerHello::Known { .. }));
    let second = sender.send(&case.file);
    assert!(
        matches!(&second, Err(BatchEnd::Older { build: Some(b) }) if b == OLD_BUILD),
        "{second:?}"
    );
    case.nothing_moved(&received);

    old.shutdown();
    drop(old);
    let (_new, port) = current(&received, &case.dir);
    sender.dials(port);
    case.arrives(&sender, &received);
}
