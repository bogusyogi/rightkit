#![cfg(feature = "transport")]
//! A batch sent by `batch::run` and taken by `intake`, joined in one process: the real sender and
//! receive rules over real temporary files.

use std::collections::HashMap;
use std::io::{Read, Write};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use rightkit_send::batch::{self, Batch, BatchEnd, BatchFile, BatchHost, BatchNote, BatchWaits};
use rightkit_send::inbound::{InboundSession, LegacySenders, Receipts, Sessions};
use rightkit_send::intake::{self, Announce, Begun, FileHost, OfferedFile, Screened};
use rightkit_send::manifest_store::ManifestStore;
use rightkit_send::peer_gate::{CAP_SEND_MANIFEST, PeerHello};
use rightkit_send::resend::SendPlan;
use rightkit_send::send::expand;
use rightkit_send::transport::{
    FileDelivery, FileFailure, ManifestEntry, SmallFailure, SmallStage,
};
use rightkit_send::{Entry, SendItem};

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

/// The receiving computer: it accepts or declines as told and keeps real sessions and receipts.
struct Desk {
    inbox: PathBuf,
    receipts: PathBuf,
    accepts: bool,
    paired: AtomicBool,
    sessions: Mutex<Sessions<()>>,
    manifests: Mutex<ManifestStore<String>>,
    legacy: LegacySenders,
    completed: AtomicUsize,
    repeated: AtomicUsize,
}

impl Desk {
    fn new(temp: &Temp, accepts: bool, paired: bool) -> Arc<Desk> {
        let inbox = temp.0.join("inbox");
        std::fs::create_dir_all(&inbox).unwrap();
        Arc::new(Desk {
            inbox,
            receipts: temp.0.join("receipts"),
            accepts,
            paired: AtomicBool::new(paired),
            sessions: Mutex::new(HashMap::new()),
            manifests: Mutex::new(ManifestStore::new()),
            legacy: LegacySenders::new(),
            completed: AtomicUsize::new(0),
            repeated: AtomicUsize::new(0),
        })
    }
}

impl intake::SmallHost<String> for Desk {
    type End = ();

    fn enabled(&self) -> bool {
        true
    }
    fn seen(&self, _id: &str) -> bool {
        false
    }
    fn decide(
        &self,
        _count: usize,
        _bytes: u64,
        _names: &[(String, u64)],
        _is_message: bool,
        _tagged: bool,
    ) -> Result<Option<bool>, ()> {
        Ok(Some(self.accepts))
    }
    fn take_text(&self, _id: &str, _text: String, _clipboard: bool) -> Result<(), ()> {
        Ok(())
    }
    fn manifests(&self) -> &Mutex<ManifestStore<String>> {
        &self.manifests
    }
    fn legacy(&self) -> &LegacySenders {
        &self.legacy
    }
    fn note_legacy(&self) {}
    fn check_tag(
        &self,
        _tag: &String,
        _count: usize,
        _bytes: u64,
        _manifest: Option<&[ManifestEntry]>,
    ) -> Result<(), &'static str> {
        Err("no_tags")
    }
    fn auto_eligible(&self) -> bool {
        false
    }
    fn auto_take(&self, _bytes: u64) -> Result<(), &'static str> {
        Err("no_tags")
    }
    fn auto_accepted(&self, _count: usize, _bytes: u64) {}
    fn tag_refused(&self, _reason: &'static str, _auto: bool) {}
    fn tag_dir(&self, _tag: &String, _bytes: u64) -> Result<PathBuf, &'static str> {
        Err("no_tags")
    }
    fn open(&self, id: String, announce: Announce<String>) {
        self.sessions.lock().unwrap().insert(
            id.clone(),
            InboundSession {
                peer: "peer".to_string(),
                transfer_id: id,
                remaining: announce.count,
                bytes_left: announce.bytes,
                save_dir: self.inbox.clone(),
                saved: Vec::new(),
                born: Instant::now(),
                started: false,
                manifest: announce.manifest,
                meta: (),
            },
        );
    }
}

impl FileHost for Desk {
    type Meta = ();

    fn enabled(&self) -> bool {
        true
    }
    fn blocked(&self, _device_id: &str) -> bool {
        false
    }
    fn paired(&self, _device_id: &str) -> bool {
        self.paired.load(Ordering::SeqCst)
    }
    fn sessions<R>(&self, f: impl FnOnce(&mut Sessions<()>) -> R) -> R {
        f(&mut self.sessions.lock().unwrap())
    }
    fn receipts(&self) -> Receipts {
        Receipts::new(self.receipts.clone(), Duration::from_secs(60))
    }
    fn cancelled(&self, _batch: &str) -> bool {
        false
    }
    fn now_ms(&self) -> u64 {
        1
    }
    fn shared_folder(&self, _file: &Path) -> bool {
        false
    }
    fn discard(&self, file: &Path) {
        let _ = std::fs::remove_file(file);
    }
    fn progress(&self, _transfer: &str, _delta: u64, _name: String) {}
    fn repeated(&self, _transfer: &str, _size: u64, _folder: Option<String>, _saved: &[String]) {
        self.repeated.fetch_add(1, Ordering::SeqCst);
    }
    fn stored(&self, _transfer: &str, _folder: Option<String>, _saved: &[String]) {}
    fn completed(&self, _transfer: &str, _meta: Option<&()>, _device_id: &str, _saved: &[String]) {
        self.completed.fetch_add(1, Ordering::SeqCst);
    }
    fn stopped(&self, _transfer: &str) {}
    fn removed(&self, _transfer: &str) {}
    fn saved_shared(&self, _device_id: &str, _size: u64) {}
    fn receipt_failed(&self, _batch: &str, _attempt: &str) {}
}

/// The sender's link: what it sends goes straight into the desk's receive rules.
struct Link(Arc<Desk>);

impl BatchHost for Link {
    fn hello(&self) -> PeerHello {
        PeerHello::Known {
            build: "test".to_string(),
            caps: vec![CAP_SEND_MANIFEST.to_string()],
        }
    }

    fn send_live(&self, _stage: SmallStage, item: &[u8]) -> Result<(), SmallFailure> {
        match intake::receive_small::<String, _>(&*self.0, "peer", false, item) {
            Screened::Handled => Ok(()),
            _ => Err(SmallFailure::Declined),
        }
    }

    fn send_file(
        &self,
        file: &BatchFile,
        data: &mut (dyn Read + Send),
        progress: &(dyn Fn(u64) + Sync),
        _cancel: &AtomicBool,
    ) -> Result<FileDelivery, FileFailure> {
        let refused = |detail: String| FileFailure::Refused { detail };
        let offer = OfferedFile {
            id: &file.id,
            name: &file.name,
            size: file.size,
        };
        let mut sink = match intake::begin(self.0.clone(), "peer", offer) {
            Ok(Begun::Sink(sink)) => sink,
            Ok(Begun::AlreadyCommitted) => return Ok(FileDelivery::AlreadyCommitted),
            Err(why) => return Err(refused(format!("{why:?}"))),
        };
        let mut bytes = Vec::new();
        data.read_to_end(&mut bytes)
            .map_err(|e| refused(e.to_string()))?;
        sink.write(&bytes).map_err(|e| refused(format!("{e:?}")))?;
        progress(bytes.len() as u64);
        match sink.finish() {
            Ok(true) => Ok(FileDelivery::Saved),
            Ok(false) => Ok(FileDelivery::SavedNoReceipt),
            Err(why) => Err(refused(format!("{why:?}"))),
        }
    }

    fn route(&self) -> Option<&'static str> {
        None
    }
    fn note(&self, _note: BatchNote<'_>) {}
    fn result_unread(&self) {}
    fn worker_ended(&self, joined: std::thread::Result<()>) {
        joined.unwrap();
    }
}

fn source(temp: &Temp) -> Vec<Entry> {
    let folder = temp.0.join("out").join("album");
    std::fs::create_dir_all(&folder).unwrap();
    std::fs::File::create(folder.join("one.txt"))
        .unwrap()
        .write_all(b"first")
        .unwrap();
    std::fs::write(folder.join("two.bin"), [7u8; 4096]).unwrap();
    expand(&[SendItem::Path(folder)]).unwrap()
}

fn send(desk: &Arc<Desk>, plan: &SendPlan<String>, entries: Vec<Entry>) -> Result<(), BatchEnd> {
    batch::run(
        &Arc::new(Link(desk.clone())),
        Batch {
            plan,
            entries,
            clipboard: false,
            extra: None,
            waits: BatchWaits {
                start: Duration::from_secs(30),
                stall: Duration::from_secs(30),
                confirm: |_| Duration::from_secs(30),
                abort_grace: Duration::from_secs(5),
            },
            thread: "batch-test",
        },
        &AtomicBool::new(false),
    )
}

fn files_under(dir: &Path) -> Vec<(String, u64)> {
    let mut found = Vec::new();
    let mut stack = vec![dir.to_path_buf()];
    while let Some(next) = stack.pop() {
        for entry in std::fs::read_dir(next).unwrap() {
            let path = entry.unwrap().path();
            if path.is_dir() {
                stack.push(path);
            } else {
                let name = path.strip_prefix(dir).unwrap().to_string_lossy();
                found.push((name.replace('\\', "/"), path.metadata().unwrap().len()));
            }
        }
    }
    found.sort();
    found
}

fn whole() -> Vec<(String, u64)> {
    vec![
        ("album/one.txt".to_string(), 5),
        ("album/two.bin".to_string(), 4096),
    ]
}

#[test]
fn a_folder_arrives_once_however_often_the_same_plan_is_sent() {
    let temp = Temp::new("whole");
    let desk = Desk::new(&temp, true, true);
    let entries = source(&temp);
    let plan = SendPlan::new(entries.len(), None::<String>, false);

    send(&desk, &plan, entries.clone()).unwrap();
    assert_eq!(files_under(&desk.inbox), whole());
    assert_eq!(
        std::fs::read(desk.inbox.join("album").join("one.txt")).unwrap(),
        b"first"
    );
    assert_eq!(desk.completed.load(Ordering::SeqCst), 1);
    assert!(desk.sessions.lock().unwrap().is_empty());

    send(&desk, &plan, entries).unwrap();
    assert_eq!(files_under(&desk.inbox), whole());
    assert_eq!(desk.repeated.load(Ordering::SeqCst), 2);
}

#[test]
fn a_declined_announce_stores_nothing() {
    let temp = Temp::new("declined");
    let desk = Desk::new(&temp, false, true);
    let entries = source(&temp);
    let plan = SendPlan::new(entries.len(), None::<String>, false);

    let end = send(&desk, &plan, entries).unwrap_err();
    assert!(matches!(
        end,
        BatchEnd::Item {
            stage: SmallStage::Announce,
            ..
        }
    ));
    assert!(files_under(&desk.inbox).is_empty());
}

#[test]
fn an_unpaired_sender_stores_nothing() {
    let temp = Temp::new("unpaired");
    let desk = Desk::new(&temp, true, false);
    let entries = source(&temp);
    let plan = SendPlan::new(entries.len(), None::<String>, false);

    let end = send(&desk, &plan, entries).unwrap_err();
    assert!(matches!(end, BatchEnd::Refused(ref why) if why == "NotPaired"));
    assert!(files_under(&desk.inbox).is_empty());
}
