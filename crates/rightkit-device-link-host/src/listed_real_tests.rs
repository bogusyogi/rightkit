//! The real services, on real meshes over loopback, called by a computer that is only on the account's list and by one
//! paired by hand. The app's side of the host is stood in for, and records what reaches it.

use std::io::{Read, Write};
use std::net::{Ipv4Addr, SocketAddr};
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use rightkit_agent_task_journal::replay::JournalReplay;
use rightkit_mesh::devicelink::chat_confirm::ConfirmConfig;
use rightkit_mesh::devicelink::host::ServiceHostStatus;
use rightkit_mesh::devicelink::link_inbound::KindRule;
use rightkit_mesh::devicelink::phone_admin::{
    AdminFailure, AdminOutcome, AdminRequest, Elevator, Secret,
};
use rightkit_mesh::devicelink::phone_outbox::Settled;
use rightkit_mesh::devicelink::phone_service::{
    BrowserCall, Caller, ChatTarget, Phone, PhoneError, PhoneHost, PhoneNames,
};
use rightkit_mesh::devicelink::phone_typing;
use rightkit_mesh::devicelink::{DeviceIdentity, DeviceLink, PairedDevice, RegistryStore};
use rightkit_mesh::{
    BulkReceiver, Change, KeyStore, Mailbox, MailboxClient, MemoryKeyStore, MeshError, MeshInit,
    MeshSettings, PeerInfo, PeerTrust, RecordStore, RegistryTrust, SealedKeyStore, StreamService,
    SyncMesh,
};
use rightkit_send::intake::BeginRefusal;
use rightkit_send::mesh::{MeshBegin, MeshDelivery, MeshDevice, MeshLink, MeshOffer, SmallVerdict};
use rightkit_send::transport::SmallFailure;
use serde_json::{Map, Value, json};

use crate::doors::{Door, Gated, ListedHidden, ListedOut};
use crate::error::HostError;
use crate::inbound::LinkService;
use crate::live::LiveMesh;
use crate::ports::*;
use crate::share_link::{ShareBulk, SmallService};
use crate::shared::Inbound;

/// What reached the app's side.
static REACHED: Mutex<Vec<String>> = Mutex::new(Vec::new());

fn reached(what: &str) {
    REACHED.lock().unwrap().push(what.to_string());
}

struct App;

impl DeviceApp for App {
    fn setting(&self, _: HostSetting) -> Option<Value> {
        None
    }
    fn say(&self, _: Say<'_>) -> String {
        "said".to_string()
    }
    fn emit(&self, _: &str, _: Value) {}
    fn kind(&self, _: &str) -> KindRule {
        unimplemented!()
    }
    fn host_status(&self) -> ServiceHostStatus {
        unimplemented!()
    }
    fn identity_open(&self, _: &Path) {}
    fn local_device_id(&self) -> Option<String> {
        None
    }
    fn require_not_stopped(&self) -> Result<(), HostError> {
        Ok(())
    }
    fn lease(&self, _: &str) -> bool {
        false
    }
    fn linux_offer(&self, _: &str) -> Result<Value, String> {
        unimplemented!()
    }
}

impl PeerWork for App {
    fn assistant_serves(&self, _: &str) -> bool {
        false
    }
    fn assistant(
        &self,
        _: &PairedDevice,
        _: &Path,
        _: &Caller,
        _: bool,
        _: &str,
        _: &Value,
    ) -> Result<Value, HostError> {
        unimplemented!()
    }
    fn trim_hello(&self, hello: Value, _: &PairedDevice, _: &Path) -> Value {
        hello
    }
    fn feature(&self, _: PeerFeature<'_>) -> Result<Value, (String, String)> {
        unimplemented!()
    }
    fn usage(&self) -> Value {
        unimplemented!()
    }
    fn history(&self, _: &Map<String, Value>) -> Result<Value, HostError> {
        unimplemented!()
    }
    fn run(&self, _: &Value, _: &str, _: bool, _: &str, _: RunVia<'_>) -> Result<Value, HostError> {
        unimplemented!()
    }
    fn run_grants(&self) -> Value {
        unimplemented!()
    }
    fn run_revoke(&self, _: &str) -> Value {
        unimplemented!()
    }
}

impl OwnerServices for App {
    fn push_run(&self, _: &dyn Fn() -> Option<Vec<String>>, _: &dyn Fn() -> bool) {}
    fn chat_send(
        &self,
        _: Option<&str>,
        _: &str,
        _: &Value,
        _: &mut dyn FnMut() -> Result<Value, HostError>,
    ) -> Result<Value, HostError> {
        unimplemented!()
    }
    fn chat_was_read(&self, _: &str, _: &Value) {}
    fn push_forget(&self, _: &str) {}
    fn push_key_digest(&self, _: &str, _: &str, _: &str) -> String {
        unimplemented!()
    }
    fn push_key_set(&self, _: &str, _: &str, _: &str) -> Result<(), HostError> {
        unimplemented!()
    }
    fn push_key_clear(&self) -> Result<bool, HostError> {
        unimplemented!()
    }
    fn push_key_changed(&self) {}
    fn push_key_status(&self) -> Result<Value, HostError> {
        unimplemented!()
    }
    fn google_pending(&self) -> Result<Option<rightkit_google_identity::PendingGrant>, HostError> {
        Ok(None)
    }
    fn google_forget(&self) -> bool {
        false
    }
    fn google_allowed(&self) -> Result<(), HostError> {
        unimplemented!()
    }
    fn google_install(&self, _: &str) -> Result<(), HostError> {
        unimplemented!()
    }
}

impl SharePort for App {
    fn set_link(&'static self, _: Option<Arc<dyn MeshLink>>) {}
    fn enabled(&'static self) -> bool {
        true
    }
    fn denied(&'static self, _: &str) -> bool {
        false
    }
    fn device_removed(&'static self, _: &str) {}
    fn receive_small(&'static self, from: &MeshDevice, _: &[u8]) -> SmallVerdict {
        reached(&format!("small:{}", from.device_id));
        SmallVerdict::Dropped("test")
    }
    fn receive_begin(
        &'static self,
        from: &MeshDevice,
        _: &MeshOffer,
    ) -> Result<MeshBegin, BeginRefusal> {
        reached(&format!("files:{}", from.device_id));
        Ok(MeshBegin::AlreadyCommitted)
    }
    fn abandon(&'static self, _: &str, _: &str) {}
    fn mailbox_sweep(&'static self) {}
    fn mailbox_settled(&'static self, _: &str, _: u64, _: Result<MeshDelivery, SmallFailure>) {}
    fn phone_item_settled(&'static self, _: &str, _: Settled) {}
    fn headless_folder(&'static self) -> Option<PathBuf> {
        None
    }
}

impl MailPort for App {
    fn start(&self, _: Arc<SyncMesh>, _: Arc<dyn PeerTrust>, _: Arc<dyn KeyStore>, _: &Path) {}
    fn stop(&self) {}
    fn current(&self) -> Option<Arc<dyn MailRun>> {
        None
    }
    fn forget(&self, _: &[u8; 32]) {}
}

impl PhoneHost for App {
    fn computer(&self) -> Result<String, PhoneError> {
        unimplemented!()
    }
    fn label(&self, text: &str, _: usize) -> String {
        text.to_string()
    }
    fn redact(&self, text: &str) -> String {
        text.to_string()
    }
    fn owner_reads_all_chats(&self) -> bool {
        false
    }
    fn type_into_chat(&self) -> bool {
        false
    }
    fn chat_list(&self, _: usize, _: usize) -> Result<Value, PhoneError> {
        unimplemented!()
    }
    fn chat_read(&self, _: &str, _: usize, _: Option<u64>, _: bool) -> Result<Value, PhoneError> {
        unimplemented!()
    }
    fn chat_lookup(&self, _: &str) -> Result<ChatTarget, PhoneError> {
        unimplemented!()
    }
    fn chat_send(&self, _: &Caller, _: &str, _: &str) -> Result<Value, PhoneError> {
        unimplemented!()
    }
    fn typing_job(&self, _: &str, _: &str, _: &str) -> Result<phone_typing::Job, String> {
        unimplemented!()
    }
    fn typed_receipt(&self, _: &str) -> Value {
        unimplemented!()
    }
    fn unknown_receipt(&self, _: &str, _: &str) -> Value {
        unimplemented!()
    }
    fn usage(&self) -> Value {
        unimplemented!()
    }
    fn browser_enabled(&self) -> bool {
        false
    }
    fn browser_gate(&self) -> Result<(), PhoneError> {
        unimplemented!()
    }
    fn browser(&self, _: &BrowserCall<'_>, _: &str, _: &Value) -> Result<Value, PhoneError> {
        unimplemented!()
    }
    fn spot(&self, _: &str, _: &Value) -> Result<Value, PhoneError> {
        unimplemented!()
    }
}

impl Elevator for App {
    fn mode(&self) -> &'static str {
        "none"
    }
    fn needs_password(&self) -> bool {
        false
    }
    fn run(&self, _: &AdminRequest, _: Option<Secret>) -> Result<AdminOutcome, AdminFailure> {
        unimplemented!()
    }
}

/// One record kept, which any peer the store lets through may read.
#[derive(Debug, Default)]
struct Records;

impl RecordStore for Records {
    fn changes_since(&self, peer: &PeerInfo, _: &str, _: u64, _: usize) -> Vec<Change> {
        reached(&format!("records:{}", peer.device_id));
        Vec::new()
    }
    fn head(&self, peer: &PeerInfo, _: &str) -> u64 {
        reached(&format!("records:{}", peer.device_id));
        0
    }
    fn version_of(&self, _: &str, _: &str) -> Option<u64> {
        None
    }
    fn get(&self, _: &PeerInfo, _: &str, _: &str) -> Option<Vec<u8>> {
        None
    }
    fn put(
        &self,
        _: &PeerInfo,
        _: &str,
        _: &str,
        _: u64,
        _: Option<Vec<u8>>,
    ) -> Result<(), MeshError> {
        Ok(())
    }
}

static NAMES: PhoneNames = PhoneNames {
    app: "Test",
    enable_setting: "setting",
    enrol_command: "enrol",
    helper: "helper",
    methods: &[],
    confirm: ConfirmConfig {
        payload_tag: "payload",
        operation_tag: "operation",
        audit_file: "audit.jsonl",
    },
    command_hash_tag: "hash",
    askpass_env: "TEST_ASKPASS",
    askpass_tag: "test",
    askpass_program: "no-such-program",
    script_name: "script",
    admin_thread: "thread",
};

static CIRCLE_KEYS: rightkit_mesh::circle_keys::CircleKeys =
    rightkit_mesh::circle_keys::CircleKeys::new("test", "test");

const LINK: &[u8] = b"test/link/1";
const SMALL: &[u8] = b"test/small/1";
const WAIT: Duration = Duration::from_secs(5);

fn identity(seed: u8) -> DeviceIdentity {
    DeviceIdentity::from_seed(
        &[seed; 32],
        rightkit_mesh::devicelink::DevicePlatform::Linux,
        None,
    )
    .unwrap()
}

fn record(seed: u8, introduced_by: &str) -> Value {
    let who = identity(seed);
    json!({
        "schema_version": 1, "pairing_id": format!("p{seed}"), "device": who.device(),
        "public_key": who.public_key_hex(), "paired_at_ms": 1, "revision": 1,
        "state": {"state": "active"}, "grants": [], "grants_expire_at_ms": u64::MAX,
        "manage_peers": false, "admit": introduced_by != "account-list", "introduced_by": introduced_by,
    })
}

fn registry(dir: &Path, records: &[Value]) -> PathBuf {
    std::fs::create_dir_all(dir).unwrap();
    let path = dir.join("registry.json");
    let body = json!({"schema_version": 1, "revision": 1, "devices": records});
    std::fs::write(&path, serde_json::to_vec(&body).unwrap()).unwrap();
    path
}

fn mesh(
    seed: u8,
    dir: &Path,
    trust: Arc<dyn PeerTrust>,
    more: impl FnOnce(&mut MeshInit),
) -> SyncMesh {
    let mut init = MeshInit {
        seed: [seed; 32],
        settings: MeshSettings::for_device_link(None, true, false),
        trust,
        keys: Arc::new(MemoryKeyStore::new()),
        budget_path: dir.join(format!("budget-{seed}.json")),
        records: None,
        bulk: None,
        services: Vec::new(),
        open_alpns: Vec::new(),
        guest_alpns: Vec::new(),
    };
    more(&mut init);
    SyncMesh::start_loopback_only(init).expect("a mesh")
}

fn port(of: &SyncMesh) -> SocketAddr {
    let bound = of.mesh().endpoint().bound_sockets();
    let port = bound.iter().find(|s| s.is_ipv4()).unwrap().port();
    SocketAddr::from((Ipv4Addr::LOCALHOST, port))
}

/// What a stream on `alpn` answers to `frame`: nothing when the door shuts it.
fn ask(from: &SyncMesh, to: &[u8; 32], alpn: &[u8], frame: &[u8]) -> Vec<u8> {
    let Ok(mut stream) = from.open_stream(to, alpn, WAIT) else {
        return Vec::new();
    };
    stream.control().set_timeout(WAIT);
    let _ = stream.write_all(frame);
    let mut answer = [0u8; 512];
    let n = stream.read(&mut answer).unwrap_or(0);
    answer[..n].to_vec()
}

#[test]
fn the_real_link_small_files_records_and_mail_refuse_a_listed_computer() {
    const LISTED: u8 = 2;
    const PAIRED: u8 = 3;
    let dir = std::env::temp_dir().join(format!("listed-real-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    let path = registry(
        &dir,
        &[record(LISTED, "account-list"), record(PAIRED, "by-hand")],
    );
    let store = RegistryStore::new(path.clone());
    let trust = Arc::new(RegistryTrust::new(path));

    // The host's own structs, with the app's side standing in.
    let app: &'static App = Box::leak(Box::new(App));
    static LIVE: LiveMesh = LiveMesh::new();
    let phone = Arc::new(Phone::new(&dir, Arc::new(App), &NAMES, Arc::new(App)));
    let p = Arc::new(Ports {
        names: HostNames {
            alpn_pair: b"test/pair/1",
            alpn_link: LINK,
            alpn_phone: b"test/phone/1",
            alpn_small: SMALL,
            alpn_ssh: b"test/ssh/1",
            alpn_owner_run: b"test/run/1",
            vault_service: "test",
            thread_prefix: "test",
            browser_subject: "test",
            hello_build: "test".to_string(),
            hello_caps: Vec::new(),
            sync_methods: &[],
            circle_keys: &CIRCLE_KEYS,
        },
        root: dir.clone(),
        phone,
        journal: None,
        app: Arc::new(App),
        work: Arc::new(App),
        owner: Arc::new(App),
        share: app,
        mail: app,
        open_keys: |_, _| -> SealedKeyStore { unimplemented!() },
        live: &LIVE,
    });
    let link = Arc::new(DeviceLink::new(
        identity(1),
        store.clone(),
        Arc::new(JournalReplay::new(None)),
    ));
    let inbound = Arc::new(Inbound { link, p: p.clone() });
    let gated = |door, service: Arc<dyn StreamService>| -> Arc<dyn StreamService> {
        Arc::new(Gated {
            door,
            store: store.clone(),
            service,
        })
    };
    let server = mesh(1, &dir, trust.clone(), |init| {
        init.records = Some(Arc::new(ListedOut {
            store: store.clone(),
            records: Arc::new(Records),
        }));
        init.bulk = Some(Arc::new(ShareBulk { p: p.clone() }) as Arc<dyn BulkReceiver>);
        init.services = vec![
            (LINK, gated(Door::Link, Arc::new(LinkService { inbound }))),
            (
                SMALL,
                gated(
                    Door::Small,
                    Arc::new(SmallService {
                        trust: trust.clone(),
                        store: store.clone(),
                        p: p.clone(),
                    }),
                ),
            ),
        ];
    });

    let server_trust = Arc::new(RegistryTrust::new(registry(
        &dir.join("client"),
        &[record(1, "by-hand")],
    )));
    for seed in [LISTED, PAIRED] {
        let listed = seed == LISTED;
        let who = identity(seed).device().device_id.clone();
        let client = mesh(seed, &dir, server_trust.clone(), |init| {
            init.records = Some(Arc::new(Records));
        });
        client.note_addrs(&server.id(), vec![port(&server)]);
        REACHED.lock().unwrap().clear();

        // Device management.
        let answer = ask(
            &client,
            &server.id(),
            LINK,
            b"{\"method\":\"circle.members\",\"params\":{}}\n",
        );
        assert_eq!(answer.is_empty(), listed, "link {seed}: {answer:?}");

        // Send's small items.
        let mut frame = 2u32.to_be_bytes().to_vec();
        frame.extend_from_slice(b"hi");
        ask(&client, &server.id(), SMALL, &frame);

        // Files and records, over the mesh's own protocols.
        let handle = client.handle();
        let offer = rightkit_mesh::transfer::Offer {
            id: "0".repeat(32),
            kind: rightkit_mesh::caps::Kind::File,
            name: "a".to_string(),
            size: 1,
            mime: None,
        };
        let _ = handle.block_on(client.mesh().send_bulk(&server.id(), offer, &b"x"[..]));
        let pulled = handle.block_on(
            client
                .mesh()
                .reconcile(&server.id(), &[("circle".to_string(), 0)]),
        );
        std::thread::sleep(Duration::from_millis(500));
        let got = REACHED.lock().unwrap().clone();
        for door in ["small", "files", "records"] {
            let came = got.contains(&format!("{door}:{who}"));
            assert_eq!(came, !listed, "{door} {seed}: {got:?} {pulled:?}");
        }
        handle.block_on(client.mesh().shutdown());
    }

    // The mail of sleeping devices: the real queue, given the same trust the host gives it.
    let hidden: Arc<dyn PeerTrust> = Arc::new(ListedHidden {
        store: store.clone(),
        trust,
    });
    let nowhere = iroh::EndpointAddr::new(server.mesh().endpoint().id());
    let mail = Mailbox::new(
        MailboxClient::new(server.mesh().endpoint().clone(), nowhere),
        server.id(),
        hidden.clone(),
        Arc::new(MemoryKeyStore::new()),
    );
    let deposit = |seed| {
        server
            .handle()
            .block_on(mail.deposit(&identity(seed).public_key(), 1, b"made up"))
    };
    assert!(
        matches!(deposit(LISTED), Err(MeshError::NotPaired)),
        "nothing is left for a listed computer"
    );
    assert!(
        !matches!(deposit(PAIRED), Err(MeshError::NotPaired)),
        "a paired one is a peer of the mail"
    );
    let listed_key = identity(LISTED).public_key();
    assert!(
        hidden.peer(&listed_key).unwrap().is_none(),
        "nor is its mail taken"
    );
    server.handle().block_on(server.mesh().shutdown());
    let _ = std::fs::remove_dir_all(&dir);
}
