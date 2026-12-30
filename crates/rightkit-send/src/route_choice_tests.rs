//! Which route a send takes when the local network fails it (bogusyogi/prana#564).
//!
//! Two computers, A and B. The local-network route is two real `Service`s over TLS on the
//! loopback address. The device-link route is A's and B's real routers (`Mesh`), with real trust
//! files, cards and received files, over two real device-link endpoints on the loopback address;
//! the `MeshLink` maps to them as the device-link host does. A's `LanSide` and event handling
//! repeat what the supervisor does with its service. One test at a time: a process presents one
//! identity.

use std::io::{self, Read, Write};
use std::net::{IpAddr, Ipv4Addr, Shutdown, SocketAddr, TcpListener, TcpStream};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicU32, AtomicUsize, Ordering};
use std::sync::{Arc, Mutex, OnceLock};
use std::time::{Duration, Instant};

use rightkit_mesh::pump::{BulkFailure, send_blocking};
use rightkit_mesh::small_item::{self, NoVerdict, SmallHost};
use rightkit_mesh::{
    BlockingStream, BulkReceiver, BulkSink, Delivery, IntroOutcome, Introduction, Kind,
    MemoryKeyStore, MeshError, MeshInit, MeshSettings, Offer, PeerHello, PeerInfo, PeerTrust,
    Refusal, RefusalCode, StreamService, SyncMesh, public_key_for_seed,
};
use serde_json::{Value, json};

use crate::headless::HeadlessKind;
use crate::mesh::{
    AgentTag, LinkSendFailure, Mesh, MeshBegin, MeshDelivery, MeshDevice, MeshEvents, MeshHost,
    MeshLink, MeshOffer, MeshRules, MeshSwitches, SmallVerdict, Words,
};
use crate::mesh::{MeshKind, MeshSink};
use crate::mesh_host::{HostBase, LanSide};
use crate::mesh_state::{StateDevice, StateSources};
use crate::mesh_table::{TableHost, TableRules, TransferTable};
use crate::mesh_trust::{MeshTrust, TrustHost, TrustNames};
use crate::peer_gate::PeerHello as HelloView;
use crate::transport::{FileDelivery, SmallFailure};
use crate::{
    Config, Device, Error, Event, FailurePhase, Identity, Policy, Seen, Service, Transfer,
    TrustState, lock, now_ms,
};

/// How long to watch for something that must not happen.
const QUIET: Duration = Duration::from_millis(1500);

pub(crate) struct Scratch(pub(crate) PathBuf);

impl Scratch {
    pub(crate) fn new() -> Scratch {
        static NEXT: AtomicU32 = AtomicU32::new(0);
        let root = std::env::temp_dir().join(format!(
            "rightkit-send-routes-{}-{}",
            std::process::id(),
            NEXT.fetch_add(1, Ordering::Relaxed)
        ));
        std::fs::create_dir_all(&root).expect("create scratch");
        Scratch(root)
    }
}

impl Drop for Scratch {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

pub(crate) fn config(root: &Path, policy: Policy) -> Config {
    let save_dir = root.join("lan-save");
    std::fs::create_dir_all(&save_dir).expect("create save dir");
    Config {
        product_name: "routes".into(),
        alias: "routes".into(),
        port: 0,
        device_type: "headless".into(),
        device_model: String::new(),
        save_dir,
        trust_path: root.join("lan-trust.json"),
        user_agent: "routes".into(),
        quarantine_agent: "routes".into(),
        temp_suffix: ".part".into(),
        log_prefix: "routes:".into(),
        policy,
    }
}

pub(crate) fn files_under(folder: &Path, found: &mut Vec<PathBuf>) {
    for entry in std::fs::read_dir(folder).into_iter().flatten().flatten() {
        let path = entry.path();
        if path.is_dir() {
            files_under(&path, found);
        } else {
            found.push(path);
        }
    }
}

pub(crate) fn wait_for(what: &str, mut done: impl FnMut() -> bool) {
    let until = Instant::now() + Duration::from_secs(60);
    while !done() {
        assert!(Instant::now() < until, "timed out waiting for {what}");
        std::thread::sleep(Duration::from_millis(20));
    }
}

/// The names of the files under a folder, once per look.
type Looked = Arc<Mutex<Vec<Vec<String>>>>;

fn look(looked: &Looked, folder: &Path) {
    let mut found = Vec::new();
    files_under(folder, &mut found);
    let names = found
        .iter()
        .filter_map(|p| p.file_name())
        .map(|n| n.to_string_lossy().into_owned())
        .collect();
    lock(looked).push(names);
}

// ---- the wire cutter -------------------------------------------------------

/// Forwards to B's local-network service until it is cut.
#[derive(Clone)]
struct Proxy {
    port: u16,
    open: Arc<Mutex<Vec<TcpStream>>>,
}

/// `slowly` holds back every piece a little, so that a large file is under way for seconds however fast the computer
/// is. Progress is reported by time: over a full-speed loopback a file can be there before its first report.
fn pump(mut from: TcpStream, mut to: TcpStream, slowly: bool) {
    std::thread::spawn(move || {
        if slowly {
            let mut piece = vec![0; 64 * 1024];
            while let Ok(read @ 1..) = from.read(&mut piece) {
                std::thread::sleep(Duration::from_millis(2));
                if to.write_all(&piece[..read]).is_err() {
                    break;
                }
            }
        }
        let _ = io::copy(&mut from, &mut to);
        let _ = to.shutdown(Shutdown::Write);
        let _ = to.flush();
    });
}

impl Proxy {
    fn to(target: u16, slowly: bool) -> Proxy {
        let listener = TcpListener::bind("127.0.0.1:0").expect("proxy");
        let port = listener.local_addr().expect("address").port();
        let open: Arc<Mutex<Vec<TcpStream>>> = Arc::default();
        let held = open.clone();
        std::thread::spawn(move || {
            for client in listener.incoming().flatten() {
                let Ok(server) = TcpStream::connect(("127.0.0.1", target)) else {
                    continue;
                };
                lock(&held).extend([
                    client.try_clone().expect("clone"),
                    server.try_clone().expect("clone"),
                ]);
                pump(
                    client.try_clone().expect("clone"),
                    server.try_clone().expect("clone"),
                    slowly,
                );
                pump(server, client, false);
            }
        });
        Proxy { port, open }
    }

    fn cut(&self) {
        for stream in lock(&self.open).drain(..) {
            let _ = stream.shutdown(Shutdown::Both);
        }
    }
}

// ---- the routers -----------------------------------------------------------

/// What the sender's router sees of its own local-network service.
struct LanOfA {
    service: OnceLock<Arc<Service>>,
    receiver: OnceLock<Arc<Service>>,
    /// Stop B's service between the probe and the send.
    stop_receiver_at_send: AtomicBool,
}

impl LanOfA {
    fn service(&self) -> &Arc<Service> {
        self.service.get().expect("A's service")
    }
}

impl LanSide for LanOfA {
    fn lan_set_trust(&self, fingerprint: &str, state: TrustState) -> bool {
        self.service().set_trust(fingerprint, state).is_ok()
    }
    fn lan_forget_trust(&self, fingerprint: &str) -> bool {
        self.service().forget(fingerprint).is_ok()
    }
    fn lan_trust_record(&self, _: &str) -> Option<TrustState> {
        None
    }
    fn lan_transfer(&self, id: &str) -> Option<Transfer> {
        self.service()
            .snapshot()
            .transfers
            .into_iter()
            .find(|t| t.id == id)
    }
    fn lan_failure_phase(&self, id: &str) -> Option<Option<FailurePhase>> {
        Some(self.service().failure_phase(id))
    }
    fn lan_probe(&self, fingerprint: &str) -> bool {
        self.service()
            .devices()
            .into_iter()
            .find(|d| d.fingerprint == fingerprint)
            .is_some_and(|d| d.answers())
    }
    fn lan_send(
        &self,
        fingerprint: &str,
        paths: Vec<String>,
        text: Option<String>,
        clipboard: bool,
    ) -> Result<String, Error> {
        if self.stop_receiver_at_send.load(Ordering::SeqCst) {
            self.receiver.get().expect("B's service").stop();
        }
        let items = crate::commands::send_items(paths, text).ok_or(Error::NothingToSend)?;
        self.service().send(fingerprint, items, clipboard)
    }
    fn lan_dismiss(&self, id: &str) {
        self.service().dismiss(id);
    }
    fn repoint_send_request(&self, _: &str, _: &str) {}
    fn mesh_changed(&self, _: &str, _: Value) {}
    fn notice(&self, _: String) {}
}

/// B's side of its router. Nothing is asked of it: see the device-link decline test.
pub(crate) struct LanOfB;

impl LanSide for LanOfB {
    fn lan_set_trust(&self, _: &str, _: TrustState) -> bool {
        false
    }
    fn lan_forget_trust(&self, _: &str) -> bool {
        false
    }
    fn lan_trust_record(&self, _: &str) -> Option<TrustState> {
        None
    }
    fn lan_transfer(&self, _: &str) -> Option<Transfer> {
        None
    }
    fn lan_failure_phase(&self, _: &str) -> Option<Option<FailurePhase>> {
        None
    }
    fn lan_probe(&self, _: &str) -> bool {
        false
    }
    fn lan_send(
        &self,
        _: &str,
        _: Vec<String>,
        _: Option<String>,
        _: bool,
    ) -> Result<String, Error> {
        Err(Error::NotListed)
    }
    fn lan_dismiss(&self, _: &str) {}
    fn repoint_send_request(&self, _: &str, _: &str) {}
    fn mesh_changed(&self, _: &str, _: Value) {}
    fn notice(&self, _: String) {}
}

#[derive(Clone)]
pub(crate) struct Computer {
    home: PathBuf,
    lan: &'static (dyn LanSide + Sync),
    log: Arc<Mutex<Vec<(String, Value)>>>,
}

impl HostBase for Computer {
    fn lan(&self) -> &'static dyn LanSide {
        self.lan
    }
    fn state_dir(&self) -> PathBuf {
        self.home.join("state")
    }
    fn log(&self, _: bool, event: &str, fields: Value) {
        lock(&self.log).push((event.to_string(), fields));
    }
    fn removed(&self, _: &str, _: io::Result<()>) {}
    fn failed(&self, _: &str, _: String) {}
}

impl TrustHost for Computer {
    fn wrote(&self, _: &str, _: io::Result<()>) {}
}

impl TableHost for Computer {
    fn changed(&self, _: Value) {}
    fn record(&self, _: &Transfer) {}
    fn expired(&self, _: bool) -> String {
        "expired".into()
    }
}

pub(crate) struct Host {
    computer: Computer,
    trust: &'static MeshTrust<Computer>,
    table: &'static TransferTable<Computer, Option<AgentTag>>,
}

impl HostBase for Host {
    fn lan(&self) -> &'static dyn LanSide {
        self.computer.lan
    }
    fn state_dir(&self) -> PathBuf {
        self.computer.state_dir()
    }
    fn log(&self, warn: bool, event: &str, fields: Value) {
        self.computer.log(warn, event, fields);
    }
    fn removed(&self, _: &str, _: io::Result<()>) {}
    fn failed(&self, _: &str, _: String) {}
}

impl MeshHost for Host {
    type Trust = Computer;
    type Table = Computer;

    fn trust(&self) -> &'static MeshTrust<Computer> {
        self.trust
    }
    fn table(&self) -> &'static TransferTable<Computer, Option<AgentTag>> {
        self.table
    }
    fn words(&self, words: Words<'_>) -> String {
        match words {
            Words::Small { failure, .. } => failure.code().into(),
            _ => "failed".into(),
        }
    }
    fn platform_label(&self, platform: &str) -> String {
        platform.into()
    }
    fn security(&self, _: &str, _: Value) {}
    fn switches(&self) -> MeshSwitches {
        MeshSwitches {
            send: true,
            nearby: true,
        }
    }
    fn phone_receive_on(&self) -> bool {
        false
    }
    fn phone_ttl_minutes(&self) -> Option<u64> {
        None
    }
    fn auto_accept_files(&self) -> bool {
        false
    }
    fn save_dir(&self) -> PathBuf {
        self.computer.home.join("mesh-save")
    }
    fn capacity(&self, _: &str) -> Option<(u64, u64)> {
        Some((1 << 40, 1 << 40))
    }
    fn spawn(&self, _: &str, job: Box<dyn FnOnce() + Send>) -> bool {
        std::thread::spawn(job);
        true
    }
    fn result_unread(&self) {}
    fn worker_ended(&self, _: std::thread::Result<()>) {}
}

pub(crate) type Log = Arc<Mutex<Vec<(String, Value)>>>;

pub(crate) fn router(
    home: PathBuf,
    lan: &'static (dyn LanSide + Sync),
) -> (&'static Mesh<Host>, Log) {
    let log: Arc<Mutex<Vec<(String, Value)>>> = Arc::default();
    let computer = Computer {
        home,
        lan,
        log: log.clone(),
    };
    std::fs::create_dir_all(computer.state_dir()).expect("state");
    let minute = Duration::from_secs(60);
    let host = Host {
        trust: Box::leak(Box::new(MeshTrust::new(
            computer.clone(),
            TrustNames {
                trust: "trust.json",
                diverged: "diverged.json",
                twins: "twins.json",
                fresh_ms: 600_000,
            },
        ))),
        table: Box::leak(Box::new(TransferTable::new(
            computer.clone(),
            TableRules {
                kept: 8,
                remembered: 8,
                start_wait: minute,
                stall_wait: minute,
            },
        ))),
        computer,
    };
    let rules = MeshRules {
        answer_wait: Duration::from_secs(5),
        send_start_wait: minute,
        send_stall_wait: minute,
        send_confirm_wait: |_| Duration::from_secs(60),
        send_abort_grace: Duration::from_secs(1),
        lan_first_life: minute,
        hash_budget: 1 << 30,
        mail_kept_ms: 60_000,
        receipt_life: minute,
        record_failed: |_| {},
        older_peer_code: "older",
        files_capability: "files",
        attempts_dir: "attempts",
        receipts_dir: "receipts",
        arrivals_dir: "arrivals",
        agent_files_max: 8,
        agent_bytes_max: 1 << 30,
        hour_sends: 8,
        hour_bytes: 1 << 30,
        agent_reserve_min: 0,
        agent_record_life: minute,
        inbox_dir: "/nonexistent/inbox",
        split_user_config: "/nonexistent/split",
        events: MeshEvents {
            devices: "devices",
            incoming: "incoming",
            incoming_resolved: "incoming-resolved",
            progress: "progress",
        },
    };
    (Box::leak(Box::new(Mesh::new(host, rules))), log)
}

fn device(id: &str, name: &str) -> MeshDevice {
    MeshDevice {
        device_id: id.into(),
        name: name.into(),
        platform: "linux".into(),
    }
}

// ---- the wire ---------------------------------------------------------------

const SMALL: &[u8] = b"routes/small/1";
const WAIT: Duration = Duration::from_secs(10);
const MAX: usize = 1 << 20;
const SENDER: u8 = 1;
const PEER: u8 = 2;

#[derive(Default)]
struct Calls {
    files: AtomicUsize,
    smalls: AtomicUsize,
    /// Everything reaches B, but no verdict comes back.
    lose_verdicts: AtomicBool,
}

/// Each endpoint trusts the one other endpoint, as the paired device named here.
#[derive(Debug)]
struct Paired {
    endpoint: [u8; 32],
    device_id: &'static str,
}

impl PeerTrust for Paired {
    fn peer(&self, endpoint: &[u8; 32]) -> Result<Option<PeerInfo>, MeshError> {
        Ok((*endpoint == self.endpoint).then(|| PeerInfo {
            endpoint: *endpoint,
            device_id: self.device_id.to_string(),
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

/// B's endpoint, stopped from inside a receive when the sender must get no verdict.
struct Received {
    mesh: &'static Mesh<Host>,
    calls: Arc<Calls>,
    endpoint: OnceLock<Arc<SyncMesh>>,
    /// Set to look into the device-link save folder while a file arrives.
    folder: OnceLock<PathBuf>,
    looked: Looked,
    /// The names offered to B, and one whose first write fails.
    offered: Mutex<Vec<String>>,
    fail_once: Mutex<Option<&'static str>>,
}

impl Received {
    fn lose_the_verdict(&self) {
        if self.calls.lose_verdicts.load(Ordering::SeqCst) {
            let endpoint = self.endpoint.get().expect("B's endpoint").clone();
            std::thread::spawn(move || endpoint.shutdown());
            // The endpoint closes while this call still holds the answer.
            std::thread::sleep(Duration::from_secs(1));
        }
    }
}

struct SmallDoor(Arc<Received>);

struct SmallFrom<'a> {
    received: &'a Received,
    from: MeshDevice,
}

impl SmallHost for SmallFrom<'_> {
    fn take(&self, body: &[u8]) -> u8 {
        let answer = self.received.mesh.receive_small(&self.from, body);
        let verdict = match answer {
            SmallVerdict::Handled => small_item::HANDLED,
            SmallVerdict::Held => small_item::HELD,
            SmallVerdict::Headless(HeadlessKind::NoScreen, _) => small_item::NO_SCREEN,
            _ => small_item::DROPPED,
        };
        if serde_json::from_slice::<Value>(body).is_ok_and(|v| v["t"] == "text") {
            self.received.lose_the_verdict();
        }
        verdict
    }
    fn frame_failed(&self, _: &str, _: Option<String>) {}
    fn peer_gone(&self, _: io::Result<()>) {}
}

impl StreamService for SmallDoor {
    fn serve(&self, _: [u8; 32], mut stream: BlockingStream) {
        let from = SmallFrom {
            received: &self.0,
            from: device("dev_a", "A"),
        };
        small_item::serve(&from, &mut stream, MAX, WAIT);
    }
}

struct Sink(Box<dyn MeshSink>, Arc<Received>, String);

impl BulkSink for Sink {
    fn write(&mut self, chunk: &[u8]) -> Result<(), MeshError> {
        let mut failing = lock(&self.1.fail_once);
        if failing.is_some_and(|name| self.2.ends_with(name)) {
            failing.take();
            return Err(MeshError::Store("the disk stopped answering".into()));
        }
        drop(failing);
        self.0.write(chunk).map_err(MeshError::Store)?;
        if let Some(folder) = self.1.folder.get() {
            look(&self.1.looked, folder);
        }
        Ok(())
    }
    fn finish(self: Box<Self>) -> Result<(), MeshError> {
        self.0.finish().map_err(MeshError::Store)?;
        self.1.lose_the_verdict();
        Ok(())
    }
    fn abort(self: Box<Self>) {
        self.0.abort();
    }
}

struct Files(Arc<Received>);

impl std::fmt::Debug for Files {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("Files")
    }
}

impl BulkReceiver for Files {
    fn begin(&self, from: &PeerInfo, offer: &Offer) -> Result<Box<dyn BulkSink>, Refusal> {
        let declined = || Refusal {
            code: RefusalCode::Declined,
            message: "refused".to_string(),
        };
        let kind = match offer.kind {
            Kind::ClipboardImage => MeshKind::ClipboardImage,
            _ => MeshKind::File,
        };
        let offer = MeshOffer {
            id: offer.id.clone(),
            kind,
            name: offer.name.clone(),
            size: offer.size,
            mime: offer.mime.clone(),
        };
        let from = device(&from.device_id, "A");
        lock(&self.0.offered).push(offer.name.clone());
        match self.0.mesh.receive_begin(&from, &offer) {
            Ok(MeshBegin::Sink(sink)) => {
                Ok(Box::new(Sink(sink, self.0.clone(), offer.name.clone())))
            }
            _ => Err(declined()),
        }
    }
}

/// A running endpoint on the loopback address, and the port it listens on.
fn endpoint(
    seed: u8,
    paired: Paired,
    dir: &Path,
    init: impl FnOnce(&mut MeshInit),
) -> (Arc<SyncMesh>, u16) {
    let mut settings = MeshSettings::for_device_link(None, true, false);
    settings.hello_build = "0.2.0".to_string();
    settings.hello_caps = vec!["send-manifest".to_string()];
    let mut start = MeshInit {
        seed: [seed; 32],
        settings,
        trust: Arc::new(paired),
        keys: Arc::new(MemoryKeyStore::new()),
        budget_path: dir.join(format!("budget-{seed}.json")),
        records: None,
        bulk: None,
        services: Vec::new(),
        open_alpns: Vec::new(),
        guest_alpns: Vec::new(),
    };
    init(&mut start);
    let mesh = SyncMesh::start_loopback_only(start).expect("an endpoint");
    let port = mesh
        .mesh()
        .endpoint()
        .bound_sockets()
        .iter()
        .find(|s| s.is_ipv4())
        .expect("an IPv4 socket")
        .port();
    (Arc::new(mesh), port)
}

/// A's side of the device link: the mapping the device-link host makes, over A's real endpoint.
struct Link {
    peer: MeshDevice,
    key: [u8; 32],
    endpoint: Arc<SyncMesh>,
    calls: Arc<Calls>,
}

fn hello_view(hello: PeerHello) -> HelloView {
    match hello {
        PeerHello::Known { build, caps } => HelloView::Known { build, caps },
        PeerHello::Legacy => HelloView::Legacy,
        PeerHello::Unknown => HelloView::Unknown,
    }
}

impl MeshLink for Link {
    fn devices(&self) -> Vec<MeshDevice> {
        vec![self.peer.clone()]
    }

    fn peer_lan_ip(&self, _: &str) -> Option<IpAddr> {
        Some(IpAddr::from([127, 0, 0, 1]))
    }

    fn peer_hello(&self, _: &str) -> HelloView {
        hello_view(self.endpoint.peer_hello(&self.key))
    }

    fn peer_hello_now(&self, _: &str) -> HelloView {
        hello_view(self.endpoint.peer_hello_now(&self.key))
    }

    fn send_file(
        &self,
        _: &str,
        offer: &MeshOffer,
        data: &mut (dyn Read + Send),
        progress: &(dyn Fn(u64) + Sync),
        cancel: &AtomicBool,
    ) -> Result<FileDelivery, LinkSendFailure> {
        self.calls.files.fetch_add(1, Ordering::SeqCst);
        let wire = Offer {
            id: offer.id.clone(),
            kind: match offer.kind {
                MeshKind::File => Kind::File,
                MeshKind::ClipboardImage => Kind::ClipboardImage,
            },
            name: offer.name.clone(),
            size: offer.size,
            mime: offer.mime.clone(),
        };
        match send_blocking(&self.endpoint, &self.key, wire, data, progress, cancel) {
            Ok(Delivery::Saved) => Ok(FileDelivery::Saved),
            Ok(Delivery::AlreadyCommitted) => Ok(FileDelivery::AlreadyCommitted),
            Ok(Delivery::SavedNoReceipt) => Ok(FileDelivery::SavedNoReceipt),
            Err(BulkFailure { error, .. }) => match error {
                MeshError::Cancelled => Err(LinkSendFailure::Cancelled),
                MeshError::Refused(_) => Err(LinkSendFailure::Failed("refused".into())),
                _ => Err(LinkSendFailure::Lost),
            },
        }
    }

    fn send_small(&self, _: &str, bytes: &[u8], _: bool) -> Result<MeshDelivery, SmallFailure> {
        if serde_json::from_slice::<Value>(bytes).is_ok_and(|v| v["t"] == "text") {
            self.calls.smalls.fetch_add(1, Ordering::SeqCst);
        }
        let plan = small_item::SendPlan {
            alpn: SMALL,
            max: MAX,
            dial_wait: WAIT,
            answer_wait: WAIT,
        };
        match small_item::send(
            &self.endpoint,
            &self.key,
            bytes,
            &plan,
            |_, _, _| {},
            std::thread::sleep,
        ) {
            Ok(small_item::HANDLED) => Ok(MeshDelivery::Live),
            Ok(small_item::HELD) => Err(SmallFailure::Held),
            Ok(small_item::NO_SCREEN) => Err(SmallFailure::NoScreen { device_id: None }),
            Ok(_) => Err(SmallFailure::Declined),
            Err(NoVerdict::NotReached(_)) => Err(SmallFailure::Unreachable {
                detail: "unreachable".into(),
            }),
            Err(NoVerdict::Exchange(..)) => Err(SmallFailure::NoAnswer),
        }
    }
}

// ---- the two computers -----------------------------------------------------

/// What B's local-network owner does with a card.
#[derive(Clone, Copy, PartialEq)]
enum Owner {
    Accepts,
    Declines,
    /// Does not answer, and the connection breaks while the card is up.
    ConnectionBreaksAtTheCard,
    /// Accepts, and the connection breaks while the file arrives.
    ConnectionBreaksMidFile,
    /// Accepts, and looks into the save folder while the file arrives.
    LooksAtTheFolder,
}

struct World {
    scratch: Scratch,
    a_lan: Arc<Service>,
    a_lan_side: &'static LanOfA,
    b_lan: Arc<Service>,
    a: &'static Mesh<Host>,
    b: &'static Mesh<Host>,
    a_end: Arc<SyncMesh>,
    b_end: Arc<SyncMesh>,
    log: Arc<Mutex<Vec<(String, Value)>>>,
    calls: Arc<Calls>,
    lan_cards: Arc<AtomicUsize>,
    /// The files in B's local-network save folder, seen while one arrived.
    looked: Looked,
    received: Arc<Received>,
    _turn: std::sync::MutexGuard<'static, ()>,
}

struct Setup {
    owner: Owner,
    lan_policy: Policy,
    /// Whether A has bound B's local-network twin.
    twin: bool,
    /// Whether B's local-network record allows A (no card there).
    lan_allows: bool,
    /// Whether B's device-link record allows A (no card there).
    mesh_allows: bool,
}

impl Default for Setup {
    fn default() -> Self {
        Setup {
            owner: Owner::Accepts,
            lan_policy: Policy::default(),
            twin: true,
            lan_allows: true,
            mesh_allows: true,
        }
    }
}

impl World {
    fn new(setup: Setup) -> World {
        let turn = lock(&crate::owner_standing_tests::SERVICES);
        let scratch = Scratch::new();
        let (a_home, b_home) = (scratch.0.join("a"), scratch.0.join("b"));
        std::fs::create_dir_all(&a_home).expect("a");
        std::fs::create_dir_all(&b_home).expect("b");
        let a_id = Identity::generate("a").expect("identity");
        let b_id = Identity::generate("b").expect("identity");

        // B's local-network service, with its owner.
        let b_slot: Arc<OnceLock<Arc<Service>>> = Arc::default();
        let proxy_slot: Arc<OnceLock<Proxy>> = Arc::default();
        let lan_cards: Arc<AtomicUsize> = Arc::default();
        let looked: Looked = Arc::default();
        let (slot, proxy, cards, owner, seen, folder) = (
            b_slot.clone(),
            proxy_slot.clone(),
            lan_cards.clone(),
            setup.owner,
            looked.clone(),
            b_home.join("lan-save"),
        );
        let b_lan = Arc::new(
            Service::start_loopback(
                config(&b_home, setup.lan_policy),
                b_id.clone(),
                Arc::new(move |event| match event {
                    Event::Incoming(incoming) => {
                        cards.fetch_add(1, Ordering::SeqCst);
                        let service = slot.get().expect("B");
                        match owner {
                            Owner::Declines => {
                                service.respond(&incoming.id, false);
                            }
                            Owner::ConnectionBreaksAtTheCard => proxy.get().expect("proxy").cut(),
                            _ => {
                                service.respond(&incoming.id, true);
                            }
                        }
                    }
                    Event::Progress(t)
                        if owner == Owner::ConnectionBreaksMidFile
                            && t.done_bytes > 0
                            && t.done_bytes < t.total_bytes =>
                    {
                        proxy.get().expect("proxy").cut();
                    }
                    Event::Progress(t)
                        if owner == Owner::LooksAtTheFolder
                            && t.done_bytes > 0
                            && t.done_bytes < t.total_bytes =>
                    {
                        look(&seen, &folder);
                    }
                    _ => {}
                }),
            )
            .expect("B starts"),
        );
        let _ = b_slot.set(b_lan.clone());
        let slowly = matches!(
            setup.owner,
            Owner::ConnectionBreaksMidFile | Owner::LooksAtTheFolder
        );
        let proxy = Proxy::to(b_lan.bound_port(), slowly);
        let _ = proxy_slot.set(proxy.clone());

        // A's router and local-network service. A starts last: its identity is the one presented.
        let a_lan_side: &'static LanOfA = Box::leak(Box::new(LanOfA {
            service: OnceLock::new(),
            receiver: OnceLock::new(),
            stop_receiver_at_send: AtomicBool::new(false),
        }));
        let (a, log) = router(a_home.clone(), a_lan_side);
        let a_lan = Arc::new(
            Service::start_loopback(
                config(&a_home, Policy::default()),
                a_id.clone(),
                Arc::new(move |event| match event {
                    Event::Progress(t) => a.lan_transfer_event(&t, false),
                    Event::Finished(t) => {
                        a.lan_transfer_event(&t, true);
                        a.lan_finished(&t);
                    }
                    _ => {}
                }),
            )
            .expect("A starts"),
        );
        let _ = a_lan_side.service.set(a_lan.clone());
        let _ = a_lan_side.receiver.set(b_lan.clone());

        if setup.lan_allows {
            b_lan
                .set_trust(&a_id.fingerprint, TrustState::Allow)
                .expect("lan allow");
        }

        // B's router.
        let (b, _) = router(b_home.clone(), Box::leak(Box::new(LanOfB)));
        if setup.mesh_allows {
            b.trust()
                .set_trust("dev_a", TrustState::Allow)
                .expect("mesh allow");
        }

        // The device link: two endpoints on the loopback address, paired with each other.
        let calls: Arc<Calls> = Arc::default();
        let received = Arc::new(Received {
            mesh: b,
            calls: calls.clone(),
            endpoint: OnceLock::new(),
            folder: OnceLock::new(),
            looked: Arc::default(),
            offered: Mutex::default(),
            fail_once: Mutex::default(),
        });
        let (b_end, b_port) = endpoint(
            PEER,
            Paired {
                endpoint: public_key_for_seed(&[SENDER; 32]),
                device_id: "dev_a",
            },
            &b_home,
            |init| {
                init.services = vec![(SMALL, Arc::new(SmallDoor(received.clone())))];
                init.bulk = Some(Arc::new(Files(received.clone())));
            },
        );
        let _ = received.endpoint.set(b_end.clone());
        let key = public_key_for_seed(&[PEER; 32]);
        let (a_end, _) = endpoint(
            SENDER,
            Paired {
                endpoint: key,
                device_id: "dev_b",
            },
            &a_home,
            |_| {},
        );
        a_end.note_addrs(&key, vec![SocketAddr::from((Ipv4Addr::LOCALHOST, b_port))]);
        // B's router reads who is paired from its link; it sends nothing here.
        b.set_link(Some(Arc::new(Link {
            peer: device("dev_a", "A"),
            key: public_key_for_seed(&[SENDER; 32]),
            endpoint: b_end.clone(),
            calls: Arc::default(),
        })));
        a.set_link(Some(Arc::new(Link {
            peer: device("dev_b", "B"),
            key,
            endpoint: a_end.clone(),
            calls: calls.clone(),
        })));

        // A sees B nearby, at the proxy.
        let fp = b_lan.fingerprint();
        lock(&a_lan.inner.devices).push(Seen {
            device: Device {
                fingerprint: fp.clone(),
                alias: "B".into(),
                device_model: None,
                device_type: None,
                ip: "127.0.0.1".into(),
                port: proxy.port,
                protocol: "https".into(),
                px: false,
            },
            last_seen: Instant::now(),
            misses: 0,
        });
        if setup.twin {
            a.trust().note_share_fingerprint("dev_b", &fp);
            let mut state = serde_json::Map::new();
            state.insert(
                "devices".into(),
                json!([{"alias": "B", "fingerprint": fp, "ip": "127.0.0.1"}]),
            );
            state.insert(
                "trust".into(),
                json!({"devices": [{"fingerprint": fp, "lastSeenMs": now_ms()}]}),
            );
            a.trust().append_state(
                &mut state,
                true,
                &StateSources {
                    devices: &[StateDevice {
                        device_id: "dev_b".into(),
                        name: "B".into(),
                        platform_label: "Linux".into(),
                    }],
                    path_of: &|_| None,
                    peer_ip: &|_| Some(IpAddr::from([127, 0, 0, 1])),
                    legacy_sender: &|_| false,
                    incoming: &Vec::<Value>::new,
                    transfers: &Vec::<Value>::new,
                },
            );
        }
        World {
            scratch,
            a_lan,
            a_lan_side,
            b_lan,
            a,
            b,
            a_end,
            b_end,
            log,
            calls,
            lan_cards,
            looked,
            received,
            _turn: turn,
        }
    }

    /// Sends a file of `size` bytes, or a text when `size` is `None`.
    fn send(&self, size: Option<u64>) -> String {
        let (paths, text) = match size {
            Some(size) => {
                let path = self.scratch.0.join("report.bin");
                std::fs::write(&path, vec![7u8; usize::try_from(size).expect("size")])
                    .expect("file");
                (vec![path.to_string_lossy().into_owned()], None)
            }
            None => (Vec::new(), Some("hello there".to_string())),
        };
        self.a.send("dev_b", paths, text, false).expect("started")
    }

    fn lan_end(&self, id: &str) -> Transfer {
        let mut end = None;
        wait_for("the local send to end", || {
            end = self.a_lan_side.lan_transfer(id).filter(|t| !t.is_open());
            // A fallback clears the local row: stop here and say so.
            end.is_some() || !self.logged("share.fallback.mesh").is_empty()
        });
        let fell_back = self.logged("share.fallback.mesh");
        assert!(
            fell_back.is_empty(),
            "sent again over the device link: {fell_back:?}"
        );
        end.expect("ended")
    }

    fn mesh_rows(&self) -> Vec<Value> {
        let mut state = serde_json::Map::new();
        self.a.append_state(&mut state, false);
        state
            .get("transfers")
            .and_then(Value::as_array)
            .cloned()
            .unwrap_or_default()
    }

    fn logged(&self, event: &str) -> Vec<Value> {
        lock(&self.log)
            .iter()
            .filter(|(e, _)| e == event)
            .map(|(_, f)| f.clone())
            .collect()
    }

    fn saved(&self, route: &str) -> Vec<PathBuf> {
        let mut found = Vec::new();
        files_under(
            &self.scratch.0.join("b").join(format!("{route}-save")),
            &mut found,
        );
        found
    }

    fn mesh_calls(&self) -> usize {
        self.calls.files.load(Ordering::SeqCst) + self.calls.smalls.load(Ordering::SeqCst)
    }

    /// Nothing went, and nothing goes, over the device link.
    fn assert_nothing_by_the_mesh(&self, what: &str) {
        std::thread::sleep(QUIET);
        assert_eq!(self.mesh_calls(), 0, "{what}: sent over the device link");
        assert!(self.logged("share.fallback.mesh").is_empty(), "{what}");
        assert!(self.saved("mesh").is_empty(), "{what}");
    }
}

impl Drop for World {
    fn drop(&mut self) {
        self.a_lan.stop();
        self.b_lan.stop();
        self.a_end.shutdown();
        self.b_end.shutdown();
    }
}

// ---- 1. a failure before the owner was asked moves to the mesh -------------

fn assert_moved_to_the_mesh(world: &World, id: &str, size: Option<u64>, cause: &str) {
    wait_for("the fallback", || {
        !world.logged("share.fallback.mesh.end").is_empty()
    });
    wait_for("the device-link row to end", || {
        world.mesh_rows().iter().any(|row| row["state"] == "done")
    });
    let fallback = world.logged("share.fallback.mesh");
    assert_eq!(fallback.len(), 1);
    assert_eq!(fallback[0]["transfer"], id);
    assert_eq!(fallback[0]["cause"], cause);
    assert_eq!(world.mesh_calls(), 1, "once");
    assert_eq!(
        world.lan_cards.load(Ordering::SeqCst),
        0,
        "nobody was asked"
    );
    assert!(world.saved("lan").is_empty());
    if let Some(size) = size {
        let saved = world.saved("mesh");
        assert_eq!(saved.len(), 1, "{saved:?}");
        assert_eq!(std::fs::metadata(&saved[0]).expect("saved").len(), size);
    }
}

#[test]
fn a_send_the_receiver_turns_away_before_asking_moves_to_the_mesh() {
    for size in [Some(4096), None] {
        // A is not known to B's local-network side, and B holds an unknown sender to one byte.
        let world = World::new(Setup {
            lan_policy: Policy {
                unproven_max_bytes: 1,
                ..Policy::default()
            },
            lan_allows: false,
            ..Setup::default()
        });
        let id = world.send(size);
        assert_moved_to_the_mesh(&world, &id, size, "too_large");
    }
}

#[test]
fn a_send_whose_receiver_is_gone_after_the_probe_moves_to_the_mesh() {
    for size in [Some(4096), None] {
        let world = World::new(Setup::default());
        world
            .a_lan_side
            .stop_receiver_at_send
            .store(true, Ordering::SeqCst);
        let id = world.send(size);
        wait_for("the fallback", || {
            !world.logged("share.fallback.mesh").is_empty()
        });
        // Through the proxy the connection opens and dies before the request goes out.
        let cause = world.logged("share.fallback.mesh")[0]["cause"]
            .as_str()
            .expect("cause")
            .to_string();
        assert!(
            ["peer_unreachable", "peer_lost"].contains(&cause.as_str()),
            "{cause}"
        );
        assert_moved_to_the_mesh(&world, &id, size, &cause);
    }
}

// ---- 2. declined never goes by the other route -----------------------------

#[test]
fn what_the_owner_declines_on_the_local_network_never_goes_by_the_mesh() {
    for size in [Some(4096), None] {
        let world = World::new(Setup {
            owner: Owner::Declines,
            lan_allows: false,
            ..Setup::default()
        });
        let id = world.send(size);
        assert_eq!(world.lan_end(&id).state, "declined");
        assert_eq!(world.lan_cards.load(Ordering::SeqCst), 1);
        world.assert_nothing_by_the_mesh("declined");
        assert!(world.saved("lan").is_empty());
    }
}

#[test]
fn a_sender_set_to_deny_is_not_tried_on_the_mesh() {
    for size in [Some(4096), None] {
        let world = World::new(Setup {
            lan_allows: false,
            ..Setup::default()
        });
        let a = world.a_lan.fingerprint();
        world.b_lan.set_trust(&a, TrustState::Deny).expect("deny");
        let id = world.send(size);
        assert_eq!(world.lan_end(&id).state, "declined");
        world.assert_nothing_by_the_mesh("denied");
        assert!(world.saved("lan").is_empty());
    }
}

// On Linux a paired device left on Ask is answered "no screen" and never gets a card, so the
// owner's decline on this route is their Deny. A declined card needs Windows or a Mac.
#[test]
fn what_the_owner_declines_on_the_mesh_never_goes_by_the_local_network() {
    for size in [Some(4096), None] {
        let world = World::new(Setup {
            twin: false,
            lan_allows: false,
            mesh_allows: false,
            ..Setup::default()
        });
        world
            .b
            .trust()
            .set_trust("dev_a", TrustState::Deny)
            .expect("deny");
        // A text ends inside the call, which then returns its failure; a file ends later.
        match size {
            Some(_) => {
                world.send(size);
            }
            None => {
                let sent = world
                    .a
                    .send("dev_b", Vec::new(), Some("hello".into()), false);
                assert!(sent.is_err(), "declined is not a success");
            }
        }
        wait_for("the send to fail", || {
            world.mesh_rows().iter().any(|row| row["state"] == "failed")
        });
        std::thread::sleep(QUIET);
        assert_eq!(world.lan_cards.load(Ordering::SeqCst), 0);
        assert!(world.a_lan.snapshot().transfers.is_empty());
        assert!(world.saved("lan").is_empty());
        assert!(world.saved("mesh").is_empty());
    }
}

// ---- 3. an unclear result is not sent again by itself ----------------------

#[test]
fn a_local_send_that_broke_after_the_request_is_not_sent_again() {
    for size in [Some(4096), None] {
        let world = World::new(Setup {
            owner: Owner::ConnectionBreaksAtTheCard,
            lan_allows: false,
            ..Setup::default()
        });
        let id = world.send(size);
        assert_eq!(world.lan_end(&id).state, "failed");
        assert_eq!(
            world.a_lan.failure_phase(&id),
            Some(FailurePhase::AwaitingAnswer)
        );
        world.assert_nothing_by_the_mesh("no answer");
        assert_eq!(world.lan_cards.load(Ordering::SeqCst), 1, "asked once");
        assert_eq!(world.a_lan.snapshot().transfers.len(), 1);
    }
}

#[test]
fn a_local_send_that_broke_mid_file_is_not_sent_again() {
    let world = World::new(Setup {
        owner: Owner::ConnectionBreaksMidFile,
        ..Setup::default()
    });
    let id = world.send(Some(64 * 1024 * 1024));
    assert_eq!(world.lan_end(&id).state, "failed");
    assert_eq!(world.a_lan.failure_phase(&id), Some(FailurePhase::Upload));
    world.assert_nothing_by_the_mesh("cut mid-file");
    assert_eq!(world.a_lan.snapshot().transfers.len(), 1);
}

#[test]
fn a_mesh_send_with_no_verdict_is_not_sent_again() {
    for size in [Some(4096), None] {
        let world = World::new(Setup {
            twin: false,
            ..Setup::default()
        });
        world.calls.lose_verdicts.store(true, Ordering::SeqCst);
        // A text ends inside the call, which then returns its failure; a file ends later.
        match size {
            Some(_) => {
                world.send(size);
            }
            None => {
                let sent = world
                    .a
                    .send("dev_b", Vec::new(), Some("hello".into()), false);
                assert!(sent.is_err(), "no verdict is not a success");
            }
        }
        wait_for("the send to fail", || {
            world.mesh_rows().iter().any(|row| row["state"] == "failed")
        });
        std::thread::sleep(QUIET);
        assert_eq!(world.mesh_calls(), 1, "sent once");
        assert!(world.a_lan.snapshot().transfers.is_empty());
        assert!(world.saved("lan").is_empty());
    }
}

// ---- 4. nothing looks finished before it is (bogusyogi/prana#1013) ----------

fn assert_never_looked_finished(looks: &[Vec<String>]) {
    assert!(!looks.is_empty(), "the transfer was watched");
    for names in looks {
        assert!(
            names.iter().all(|n| n.starts_with('.')),
            "a file that looks finished while it arrives: {names:?}"
        );
    }
}

#[test]
fn a_local_network_file_takes_its_name_only_when_it_is_whole() {
    let world = World::new(Setup {
        owner: Owner::LooksAtTheFolder,
        ..Setup::default()
    });
    let id = world.send(Some(64 * 1024 * 1024));
    assert_eq!(world.lan_end(&id).state, "done");
    assert_never_looked_finished(&lock(&world.looked));
    let saved = world.saved("lan");
    assert_eq!(saved.len(), 1, "{saved:?}");
    assert!(saved[0].ends_with("report.bin"), "{saved:?}");
}

#[test]
fn a_device_link_file_takes_its_name_only_when_it_is_whole() {
    let world = World::new(Setup {
        twin: false,
        ..Setup::default()
    });
    let folder = world.scratch.0.join("b").join("mesh-save");
    let _ = world.received.folder.set(folder);
    world.send(Some(8 * 1024 * 1024));
    wait_for("the file", || {
        world.mesh_rows().iter().any(|row| row["state"] == "done")
    });
    assert_never_looked_finished(&lock(&world.received.looked));
    let saved = world.saved("mesh");
    assert_eq!(saved.len(), 1, "{saved:?}");
    assert!(saved[0].ends_with("report.bin"), "{saved:?}");
}

// ---- 5. one name never overwrites another, or leaves the folder (#1017) -----

/// Sends a `report.bin` from each of two folders, to a computer that already has one.
fn two_of_one_name_arrive_beside_the_one_there(route: &str) {
    let world = World::new(Setup {
        twin: route == "lan",
        ..Setup::default()
    });
    let folder = world.scratch.0.join("b").join(format!("{route}-save"));
    std::fs::create_dir_all(&folder).expect("save folder");
    std::fs::write(folder.join("report.bin"), b"already there").expect("there");
    let mut paths = Vec::new();
    for (name, bytes) in [("one", &b"first"[..]), ("two", &b"second"[..])] {
        let dir = world.scratch.0.join(name);
        std::fs::create_dir_all(&dir).expect("dir");
        std::fs::write(dir.join("report.bin"), bytes).expect("file");
        paths.push(dir.join("report.bin").to_string_lossy().into_owned());
    }
    world.a.send("dev_b", paths, None, false).expect("started");
    wait_for("both files", || world.saved(route).len() == 3);
    std::thread::sleep(QUIET);
    let mut contents: Vec<Vec<u8>> = world
        .saved(route)
        .iter()
        .map(|p| std::fs::read(p).expect("saved"))
        .collect();
    contents.sort();
    assert_eq!(
        contents,
        [
            b"already there".to_vec(),
            b"first".to_vec(),
            b"second".to_vec()
        ]
    );
    assert_eq!(
        std::fs::read(folder.join("report.bin")).expect("kept"),
        b"already there"
    );
}

#[test]
fn two_local_network_files_of_one_name_keep_their_own_bytes() {
    two_of_one_name_arrive_beside_the_one_there("lan");
}

#[test]
fn two_device_link_files_of_one_name_keep_their_own_bytes() {
    two_of_one_name_arrive_beside_the_one_there("mesh");
}

#[test]
fn a_name_that_climbs_out_of_the_folder_stays_inside_it() {
    let world = World::new(Setup::default());
    let sender = Identity::generate("hostile").expect("identity");
    world
        .b_lan
        .set_trust(&sender.fingerprint, TrustState::Allow)
        .expect("allow");
    crate::net::set_client_identity(&sender);
    let b = world.b_lan.fingerprint();
    let post = |target: &str, body: &[u8]| {
        let to = crate::net::Endpoint {
            ip: IpAddr::from([127, 0, 0, 1]),
            port: world.b_lan.bound_port(),
            https: true,
            fingerprint: &b,
        };
        let target = format!("{}{target}", crate::proto::API);
        crate::net::request_json(to, "POST", &target, Some(body), Duration::from_secs(20))
            .expect("an answer")
    };
    let names = [
        "../../escape.bin",
        "/etc/escape.bin",
        "a\\..\\..\\escape.bin",
    ];
    for name in names {
        let offer = json!({
            "info": { "alias": "hostile", "fingerprint": sender.fingerprint },
            "files": { "f": { "id": "f", "fileName": name, "size": 3 } },
        });
        let accepted = post("/prepare-upload", offer.to_string().as_bytes());
        assert_eq!(accepted.status, 200, "{name}");
        let session: Value = serde_json::from_slice(&accepted.body).expect("a session");
        let target = format!(
            "/upload?sessionId={}&fileId=f&token={}",
            session["sessionId"].as_str().expect("an id"),
            session["files"]["f"].as_str().expect("a token"),
        );
        assert_eq!(post(&target, b"abc").status, 200, "{name}");
    }
    let saved = world.saved("lan");
    assert_eq!(saved.len(), names.len(), "{saved:?}");
    let mut everywhere = Vec::new();
    files_under(&world.scratch.0, &mut everywhere);
    let save = world.scratch.0.join("b").join("lan-save");
    for path in everywhere {
        if path.to_string_lossy().contains("escape") {
            assert!(path.starts_with(&save), "{}", path.display());
        }
    }
}

// ---- 6. a retry sends only what is missing (bogusyogi/prana#1015) ----------

#[test]
fn a_retry_after_an_interruption_sends_only_the_missing_files() {
    let world = World::new(Setup {
        twin: false,
        ..Setup::default()
    });
    let folder = world.scratch.0.join("three");
    std::fs::create_dir_all(&folder).expect("folder");
    for name in ["a.bin", "b.bin", "c.bin"] {
        std::fs::write(folder.join(name), name.repeat(1000)).expect("file");
    }
    let paths = ["a.bin", "b.bin", "c.bin"]
        .map(|n| folder.join(n).to_string_lossy().into_owned())
        .to_vec();
    *lock(&world.received.fail_once) = Some("b.bin");
    let id = world.a.send("dev_b", paths, None, false).expect("started");
    wait_for("the interruption", || {
        world.mesh_rows().iter().any(|row| row["state"] == "failed")
    });
    let first: Vec<String> = std::mem::take(&mut *lock(&world.received.offered));
    assert_eq!(first.len(), 2, "{first:?}");

    world.a.retry(&id).expect("retried");
    wait_for("the retry", || {
        world.mesh_rows().iter().any(|row| row["state"] == "done")
    });
    let again = lock(&world.received.offered).clone();
    assert_eq!(again.len(), 2, "{again:?}");
    assert!(
        again[0].ends_with("b.bin") && again[1].ends_with("c.bin"),
        "{again:?}"
    );
    let mut saved: Vec<(String, Vec<u8>)> = world
        .saved("mesh")
        .iter()
        .map(|p| {
            let name = p
                .file_name()
                .map(|n| n.to_string_lossy().into_owned())
                .unwrap_or_default();
            (name, std::fs::read(p).expect("saved"))
        })
        .collect();
    saved.sort();
    let expected: Vec<(String, Vec<u8>)> = ["a.bin", "b.bin", "c.bin"]
        .iter()
        .map(|n| ((*n).to_string(), n.repeat(1000).into_bytes()))
        .collect();
    assert_eq!(saved, expected);
}

// ---- 7. two devices of one name are not guessed between (#1007) ------------

#[test]
fn two_devices_of_one_name_are_refused_not_guessed_between() {
    let _turn = lock(&crate::owner_standing_tests::SERVICES);
    let scratch = Scratch::new();
    let start = |folder: &str, identity: &str| {
        let home = scratch.0.join(folder);
        std::fs::create_dir_all(&home).expect("home");
        let identity = Identity::generate(identity).expect("identity");
        Service::start_loopback(config(&home, Policy::default()), identity, Arc::new(|_| {}))
            .expect("starts")
    };
    let (one, two) = (start("one", "one"), start("two", "two"));
    let a = start("a", "a");
    for peer in [&one, &two] {
        lock(&a.inner.devices).push(Seen {
            device: Device {
                fingerprint: peer.fingerprint(),
                alias: "Desk".into(),
                device_model: None,
                device_type: None,
                ip: "127.0.0.1".into(),
                port: peer.bound_port(),
                protocol: "https".into(),
                px: false,
            },
            last_seen: Instant::now(),
            misses: 0,
        });
    }
    // The device list a command-line send reads, as the service publishes it.
    let state = serde_json::to_value(a.snapshot()).expect("state");
    let refused = crate::hub_client::find_target(&state, "Desk", "none").expect_err("ambiguous");
    assert!(refused.contains("more than one"), "{refused}");
    for peer in [&one, &two] {
        let picked = crate::hub_client::find_target(&state, &peer.fingerprint(), "none")
            .expect("the exact device");
        assert_eq!(picked.fingerprint, peer.fingerprint());
    }
    for service in [one, two, a] {
        service.stop();
    }
}

// ---- 8. part of a name never picks a device nobody approved (#1007) ---------

#[test]
fn part_of_a_name_picks_only_an_approved_device() {
    let _turn = lock(&crate::owner_standing_tests::SERVICES);
    let scratch = Scratch::new();
    let start = |folder: &str, identity: &str| {
        let home = scratch.0.join(folder);
        std::fs::create_dir_all(&home).expect("home");
        let identity = Identity::generate(identity).expect("identity");
        Service::start_loopback(config(&home, Policy::default()), identity, Arc::new(|_| {}))
            .expect("starts")
    };
    let stranger = start("stranger", "stranger");
    let a = start("a", "a");
    lock(&a.inner.devices).push(Seen {
        device: Device {
            fingerprint: stranger.fingerprint(),
            alias: "Desktop".into(),
            device_model: None,
            device_type: None,
            ip: "127.0.0.1".into(),
            port: stranger.bound_port(),
            protocol: "https".into(),
            px: false,
        },
        last_seen: Instant::now(),
        misses: 0,
    });
    let row_state = |row_state: &str, trust: Value| {
        let mut state = serde_json::to_value(a.snapshot()).expect("state");
        state["devices"][0]["state"] = json!(row_state);
        state["trust"] = json!({"defaultState": row_state, "devices": trust});
        state
    };
    let find = |state: &Value, to: &str| crate::hub_client::find_target(state, to, "none");
    let fp = stranger.fingerprint();

    // Not approved: not by part of its name, also not when the default is Allow.
    for unapproved in [
        row_state("ask", json!([])),
        row_state("allow", json!([])),
        row_state("ask", json!([{"fingerprint": fp, "state": "ask"}])),
    ] {
        let refused = find(&unapproved, "desk").expect_err("a guess");
        assert!(refused.contains("Desktop"), "{refused}");
        assert_eq!(
            find(&unapproved, "desktop").expect("full name").alias,
            "Desktop"
        );
        assert_eq!(find(&unapproved, &fp).expect("its id").alias, "Desktop");
    }
    // Set to Allow by the owner.
    let allowed = row_state("allow", json!([{"fingerprint": fp, "state": "allow"}]));
    assert_eq!(find(&allowed, "desk").expect("approved").alias, "Desktop");

    // A paired computer is approved by its pairing.
    let paired = json!({"devices": [
        {"alias": "Office PC", "fingerprint": "dev_1", "state": "ask"},
    ]});
    assert_eq!(find(&paired, "office").expect("paired").alias, "Office PC");

    // An exact name goes before every partial one.
    let both = json!({"devices": [
        {"alias": "Desk Pro", "fingerprint": "dev_1", "state": "allow"},
        {"alias": "Desk", "fingerprint": "ab", "state": "ask"},
    ]});
    assert_eq!(find(&both, "desk").expect("exact").alias, "Desk");
    for service in [stranger, a] {
        service.stop();
    }
}

// With the other computer known on both routes: the local one fails before anyone is asked, the
// device link is declined, and that is the end of it.
#[test]
fn a_decline_on_the_mesh_after_a_local_failure_does_not_go_back() {
    let world = World::new(Setup {
        mesh_allows: false,
        ..Setup::default()
    });
    world
        .b
        .trust()
        .set_trust("dev_a", TrustState::Deny)
        .expect("deny");
    world
        .a_lan_side
        .stop_receiver_at_send
        .store(true, Ordering::SeqCst);
    world.send(Some(4096));
    wait_for("the device-link send to fail", || {
        world.mesh_rows().iter().any(|row| row["state"] == "failed")
    });
    std::thread::sleep(QUIET);
    // The fallback clears the local row, so the router's log says how often it went that way.
    let local_tries = world
        .logged("share.transfer.start")
        .into_iter()
        .filter(|f| f["route"] == "lan")
        .count();
    assert_eq!(local_tries, 1, "one local try");
    assert!(world.a_lan.snapshot().transfers.is_empty(), "no second one");
    assert_eq!(world.logged("share.fallback.mesh").len(), 1);
    assert_eq!(world.mesh_calls(), 0, "no file left after the refusal");
    assert!(world.saved("lan").is_empty() && world.saved("mesh").is_empty());
}
