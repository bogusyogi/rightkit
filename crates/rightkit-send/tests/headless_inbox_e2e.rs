//! A file sent over the device link to a Linux server with nobody to answer (bogusyogi/prana#726):
//! a sending and a receiving `Mesh` joined by a link that hands each item to the other, over real
//! folders.
#![cfg(all(target_os = "linux", feature = "mesh"))]

use std::io::{self, Read};
use std::os::unix::fs::{MetadataExt, PermissionsExt};
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::atomic::AtomicBool;
use std::time::{Duration, Instant};

use rightkit_send::headless::HeadlessKind;
use rightkit_send::mesh::{
    AgentTag, LinkSendFailure, Mesh, MeshBegin, MeshDelivery, MeshDevice, MeshEvents, MeshHost,
    MeshLink, MeshOffer, MeshRules, MeshSwitches, SmallVerdict, Words,
};
use rightkit_send::mesh_host::{HostBase, LanSide};
use rightkit_send::mesh_table::{TableHost, TableRules, TransferTable};
use rightkit_send::mesh_trust::{MeshTrust, TrustHost, TrustNames};
use rightkit_send::transport::{FileDelivery, SmallFailure};
use rightkit_send::{Error, FailurePhase, Transfer, TrustState};
use serde_json::Value;

/// A folder of its own, removed when the test ends.
struct Temp(PathBuf);

impl Temp {
    fn new(name: &str) -> Temp {
        let dir = std::env::temp_dir().join(format!("rk-send-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        Temp(dir)
    }
}

impl Drop for Temp {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

/// No local-network service: every send goes over the device link.
struct NoLan;

impl LanSide for NoLan {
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

/// What one computer's process gives the router: its folders.
#[derive(Clone)]
struct Computer {
    home: PathBuf,
}

impl HostBase for Computer {
    fn lan(&self) -> &'static dyn LanSide {
        &NoLan
    }
    fn state_dir(&self) -> PathBuf {
        self.home.join("state")
    }
    fn log(&self, _: bool, _: &str, _: Value) {}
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

struct Host {
    computer: Computer,
    trust: &'static MeshTrust<Computer>,
    table: &'static TransferTable<Computer, Option<AgentTag>>,
}

impl HostBase for Host {
    fn lan(&self) -> &'static dyn LanSide {
        &NoLan
    }
    fn state_dir(&self) -> PathBuf {
        self.computer.state_dir()
    }
    fn log(&self, _: bool, _: &str, _: Value) {}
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
        self.computer.home.join("Downloads")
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

fn computer(home: PathBuf, inbox: &Path, split: &Path) -> &'static Mesh<Host> {
    let computer = Computer { home };
    std::fs::create_dir_all(computer.state_dir()).unwrap();
    let minute = Duration::from_secs(60);
    let text = |path: &Path| -> &'static str { path.to_str().unwrap().to_owned().leak() };
    let host = Host {
        trust: Box::leak(Box::new(MeshTrust::new(
            computer.clone(),
            TrustNames {
                trust: "trust.json",
                diverged: "diverged.json",
                twins: "twins.json",
                fresh_ms: 0,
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
        answer_wait: Duration::from_secs(1),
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
        inbox_dir: text(inbox),
        split_user_config: text(split),
        events: MeshEvents {
            devices: "devices",
            incoming: "incoming",
            incoming_resolved: "incoming-resolved",
            progress: "progress",
        },
    };
    Box::leak(Box::new(Mesh::new(host, rules)))
}

fn device(id: &str, platform: &str) -> MeshDevice {
    MeshDevice {
        device_id: id.into(),
        name: id.into(),
        platform: platform.into(),
    }
}

/// The device link as one side sees it: `peer` is paired, and `own` says it is the owner's.
struct Link {
    peer: MeshDevice,
    own: bool,
    /// The receiving router and the sender as it knows it.
    to: Option<(&'static Mesh<Host>, MeshDevice)>,
}

impl MeshLink for Link {
    fn devices(&self) -> Vec<MeshDevice> {
        vec![self.peer.clone()]
    }

    fn own_computer(&self, _: &str) -> bool {
        self.own
    }

    fn send_file(
        &self,
        _: &str,
        offer: &MeshOffer,
        data: &mut (dyn Read + Send),
        progress: &(dyn Fn(u64) + Sync),
        _: &AtomicBool,
    ) -> Result<FileDelivery, LinkSendFailure> {
        let (mesh, from) = self.to.as_ref().unwrap();
        let begun = mesh
            .receive_begin(from, offer)
            .map_err(|_| LinkSendFailure::Failed("refused".into()))?;
        let MeshBegin::Sink(mut sink) = begun else {
            return Ok(FileDelivery::AlreadyCommitted);
        };
        let mut chunk = vec![0; 64 * 1024];
        let mut done = 0;
        loop {
            let read = data.read(&mut chunk).unwrap();
            if read == 0 {
                break;
            }
            sink.write(&chunk[..read])
                .map_err(LinkSendFailure::Failed)?;
            done += read as u64;
            progress(done);
        }
        sink.finish().map_err(LinkSendFailure::Failed)?;
        Ok(FileDelivery::Saved)
    }

    fn send_small(&self, _: &str, bytes: &[u8], _: bool) -> Result<MeshDelivery, SmallFailure> {
        let (mesh, from) = self.to.as_ref().unwrap();
        match mesh.receive_small(from, bytes) {
            SmallVerdict::Handled => Ok(MeshDelivery::Live),
            SmallVerdict::Headless(HeadlessKind::NoScreen, _) => {
                Err(SmallFailure::NoScreen { device_id: None })
            }
            SmallVerdict::Headless(HeadlessKind::NoInbox, _) => Err(SmallFailure::NoInbox),
            _ => Err(SmallFailure::Declined),
        }
    }
}

/// A laptop paired with a Linux server whose service and chat run as different users.
struct Pair {
    _dir: Temp,
    server_trust: PathBuf,
    laptop: &'static Mesh<Host>,
    inbox: PathBuf,
    downloads: PathBuf,
    split: PathBuf,
    file: PathBuf,
    content: Vec<u8>,
}

impl Pair {
    fn new(name: &str, own: bool) -> Pair {
        let dir = Temp::new(name);
        let root = &dir.0;
        let inbox = root.join("inbox");
        std::fs::create_dir_all(&inbox).unwrap();
        std::fs::set_permissions(&inbox, std::fs::Permissions::from_mode(0o2750)).unwrap();
        // The chat user is this process's user, so the folder's group is the one expected.
        let uid = std::fs::metadata(&inbox).unwrap().uid();
        let split = root.join("chat-bridge.json");
        std::fs::write(&split, format!("{{\"chat_uid\":{uid}}}")).unwrap();
        let file = root.join("report.bin");
        let content: Vec<u8> = (0..3_000_000u32).map(|n| (n % 251) as u8).collect();
        std::fs::write(&file, &content).unwrap();

        let server = computer(root.join("server"), &inbox, &split);
        let laptop = computer(root.join("laptop"), &inbox, &root.join("no-split"));
        let laptop_seen = device("dev_laptop", "macos");
        server.set_link(Some(Arc::new(Link {
            peer: laptop_seen.clone(),
            own,
            to: None,
        })));
        laptop.set_link(Some(Arc::new(Link {
            peer: device("dev_server", "linux"),
            own: true,
            to: Some((server, laptop_seen)),
        })));
        Pair {
            server_trust: root.join("server").join("state").join("trust.json"),
            downloads: root.join("server").join("Downloads"),
            _dir: dir,
            laptop,
            inbox,
            split,
            file,
            content,
        }
    }

    /// The server's owner sets the laptop to Deny.
    fn block_the_laptop(&self) {
        std::fs::write(&self.server_trust, r#"{"dev_laptop":"deny"}"#).unwrap();
    }

    /// Sends the file and returns how the laptop's row for it ended: its state and message.
    fn send(&self) -> (String, Option<String>) {
        let path = self.file.to_str().unwrap().to_string();
        let id = self
            .laptop
            .send("dev_server", vec![path], None, false)
            .unwrap();
        let until = Instant::now() + Duration::from_secs(30);
        loop {
            let mut state = serde_json::Map::new();
            self.laptop.append_state(&mut state, false);
            let rows = serde_json::to_value(state).unwrap();
            let row = rows["transfers"]
                .as_array()
                .and_then(|rows| rows.iter().find(|row| row["id"] == id.as_str()));
            if let Some(row) = row {
                let ended = row["state"].as_str().unwrap();
                if matches!(ended, "done" | "failed" | "cancelled") {
                    let message = row["message"].as_str().or(row["error"].as_str());
                    return (ended.into(), message.map(Into::into));
                }
            }
            assert!(Instant::now() < until, "the send never ended: {rows}");
            std::thread::sleep(Duration::from_millis(10));
        }
    }
}

fn entries(folder: &Path) -> Vec<String> {
    let Ok(read) = std::fs::read_dir(folder) else {
        return Vec::new();
    };
    read.map(|e| e.unwrap().file_name().to_string_lossy().into_owned())
        .collect()
}

#[test]
fn a_file_from_an_own_computer_lands_complete_in_the_inbox() {
    let pair = Pair::new("landed", true);
    assert_eq!(pair.send().0, "done");
    assert_eq!(entries(&pair.inbox), ["report.bin"]);
    let landed = pair.inbox.join("report.bin");
    assert!(std::fs::read(&landed).unwrap() == pair.content);
    let mode = std::fs::metadata(&landed).unwrap().permissions().mode();
    assert_eq!(mode & 0o777, 0o640, "the chat user's group reads it");
    assert!(entries(&pair.downloads).is_empty());
}

#[test]
fn a_sender_that_is_not_allowed_stores_nothing() {
    let pair = Pair::new("stranger", false);
    assert_eq!(pair.send(), ("failed".into(), Some("no_screen".into())));
    assert!(entries(&pair.inbox).is_empty());
    assert!(entries(&pair.downloads).is_empty());

    let blocked = Pair::new("blocked", true);
    blocked.block_the_laptop();
    assert_eq!(blocked.send(), ("failed".into(), Some("declined".into())));
    assert!(entries(&blocked.inbox).is_empty());
    assert!(entries(&blocked.downloads).is_empty());
}

#[test]
fn with_no_usable_inbox_nothing_is_claimed_as_delivered() {
    // Open to others: not the shared inbox it claims to be.
    let pair = Pair::new("unsound", true);
    std::fs::set_permissions(&pair.inbox, std::fs::Permissions::from_mode(0o2755)).unwrap();
    assert_eq!(pair.send(), ("failed".into(), Some("no_inbox".into())));
    assert!(entries(&pair.inbox).is_empty());
    assert!(entries(&pair.downloads).is_empty());

    // Missing altogether.
    std::fs::remove_dir(&pair.inbox).unwrap();
    assert_eq!(pair.send(), ("failed".into(), Some("no_inbox".into())));
    assert!(!pair.inbox.exists());
    assert!(entries(&pair.downloads).is_empty());

    // A one-user server whose folder for received files is taken by a file.
    let plain = Pair::new("in-the-way", true);
    std::fs::remove_file(&plain.split).unwrap();
    std::fs::create_dir_all(plain.downloads.parent().unwrap()).unwrap();
    std::fs::write(&plain.downloads, "in the way").unwrap();
    assert_eq!(plain.send().0, "failed");
    assert_eq!(std::fs::read(&plain.downloads).unwrap(), b"in the way");
    assert!(entries(&plain.inbox).is_empty());
}
