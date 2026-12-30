//! Two real services on the loopback address. The receiver's host has its own say on whether the
//! sender may send (a paired device the owner denied or removed); the sender is set to Allow in the
//! receiver's trust store throughout, as a bound twin is. These live in the crate because a
//! loopback address is not discovered, so the sender is told of the receiver directly.
//! One test: the identity a process presents is process-wide.

use crate::{
    Config, Device, Event, Identity, Policy, Seen, SendItem, Service, Standing, StandingCheck,
    Transfer, TrustState, lock,
};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU8, AtomicU32, Ordering};
use std::sync::{Arc, Mutex, mpsc};
use std::time::{Duration, Instant};

struct Scratch(PathBuf);

impl Scratch {
    fn new() -> Scratch {
        static NEXT: AtomicU32 = AtomicU32::new(0);
        let root = std::env::temp_dir().join(format!(
            "rightkit-send-standing-{}-{}",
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

fn config(root: &Path) -> Config {
    let save_dir = root.join("save");
    std::fs::create_dir_all(&save_dir).expect("create save dir");
    Config {
        product_name: "rightkit-send-standing".into(),
        alias: "standing".into(),
        port: 0,
        device_type: "headless".into(),
        device_model: String::new(),
        save_dir,
        trust_path: root.join("trust.json"),
        user_agent: "rightkit-send-standing".into(),
        quarantine_agent: "rightkit-send-standing".into(),
        temp_suffix: ".part".into(),
        log_prefix: "standing:".into(),
        policy: Policy::default(),
    }
}

/// Held by every test that starts services: a process presents one identity at a time.
pub(crate) static SERVICES: Mutex<()> = Mutex::new(());

const CLEAR: u8 = 0;
const REFUSED: u8 = 1;
const UNKNOWN: u8 = 2;
/// Unreadable for the next question only.
const BLIP: u8 = 3;

/// When the receiver's host changes its answer to "refused".
#[derive(Clone, Copy, PartialEq)]
enum Deny {
    Never,
    BeforeTheOffer,
    AnswerMissing,
    AfterTheFirstFile,
    DuringTheFile,
    /// The records cannot be read once, in the middle of the file.
    OneUnreadableMoment,
    /// The records stop being readable in the middle of the file and stay so.
    UnreadableFromTheMiddle,
}

struct Outcome {
    sent: Transfer,
    received: Vec<Transfer>,
    saved: Vec<PathBuf>,
    saved_bytes: u64,
}

fn files_under(folder: &Path, found: &mut Vec<PathBuf>) {
    for entry in std::fs::read_dir(folder).into_iter().flatten().flatten() {
        let path = entry.path();
        if path.is_dir() {
            files_under(&path, found);
        } else {
            found.push(path);
        }
    }
}

fn run(deny: Deny, files: &[(&str, u64)]) -> Outcome {
    let (inbox, outbox) = (Scratch::new(), Scratch::new());
    let receiver_id = Identity::generate("receiver").expect("receiver identity");
    let sender_id = Identity::generate("sender").expect("sender identity");

    let answer = Arc::new(AtomicU8::new(match deny {
        Deny::BeforeTheOffer => REFUSED,
        Deny::AnswerMissing => UNKNOWN,
        _ => CLEAR,
    }));
    let owner = answer.clone();
    let standing: StandingCheck = Arc::new(move |_| match owner.load(Ordering::SeqCst) {
        CLEAR => Standing::Clear,
        REFUSED => Standing::Refused,
        BLIP => {
            owner.store(CLEAR, Ordering::SeqCst);
            Standing::Unknown
        }
        _ => Standing::Unknown,
    });
    let owner = answer.clone();
    let blipped = AtomicU8::new(0);
    let on_receive = Arc::new(move |event: Event| {
        let Event::Progress(t) = event else { return };
        let mid = t.done_bytes > 0 && t.done_bytes < t.total_bytes;
        // Each pause is longer than the receiver may go between two checks.
        let pause = Duration::from_millis(600);
        match deny {
            Deny::AfterTheFirstFile if t.files_done == 1 => {
                owner.store(REFUSED, Ordering::SeqCst);
            }
            Deny::DuringTheFile if mid => {
                if owner.swap(REFUSED, Ordering::SeqCst) == CLEAR {
                    std::thread::sleep(pause);
                }
            }
            Deny::OneUnreadableMoment if mid && blipped.swap(1, Ordering::SeqCst) == 0 => {
                owner.store(BLIP, Ordering::SeqCst);
                std::thread::sleep(pause);
            }
            // Keeps the file arriving for as long as the receiver waits for an answer.
            Deny::UnreadableFromTheMiddle if mid => {
                owner.store(UNKNOWN, Ordering::SeqCst);
                std::thread::sleep(pause);
            }
            _ => {}
        }
    });
    let receiver = Service::start_loopback_checked(
        config(&inbox.0),
        receiver_id.clone(),
        on_receive,
        standing,
    )
    .expect("receiver starts");
    let (done, ended) = mpsc::channel();
    let done = Mutex::new(done);
    let sender = Service::start_loopback(
        config(&outbox.0),
        sender_id.clone(),
        Arc::new(move |event| {
            if let Event::Finished(t) = event {
                let _ = done.lock().expect("lock").send(t);
            }
        }),
    )
    .expect("sender starts");
    receiver
        .set_trust(&sender_id.fingerprint, TrustState::Allow)
        .expect("trust");

    let items = files
        .iter()
        .map(|(name, size)| {
            let path = outbox.0.join(name);
            std::fs::File::create(&path)
                .and_then(|f| f.set_len(*size))
                .expect("file to send");
            SendItem::Path(path)
        })
        .collect();
    // Progress is reported at most ten times a second, from the service's start.
    std::thread::sleep(Duration::from_millis(150));
    lock(&sender.inner.devices).push(Seen {
        device: Device {
            fingerprint: receiver.fingerprint(),
            alias: "receiver".into(),
            device_model: None,
            device_type: None,
            ip: "127.0.0.1".into(),
            port: receiver.bound_port(),
            protocol: "https".into(),
            px: false,
        },
        last_seen: Instant::now(),
        misses: 0,
    });
    sender
        .send(&receiver.fingerprint(), items, false)
        .expect("send starts");
    let sent = ended
        .recv_timeout(Duration::from_secs(120))
        .expect("the send ends");
    // The receiver finishes its answer before the sender reads it; a short wait covers the rest.
    std::thread::sleep(Duration::from_millis(200));
    let received = receiver.snapshot().transfers;
    sender.stop();
    receiver.stop();
    let mut saved = Vec::new();
    files_under(&inbox.0.join("save"), &mut saved);
    let saved_bytes = saved
        .iter()
        .filter_map(|p| std::fs::metadata(p).ok())
        .map(|m| m.len())
        .sum();
    Outcome {
        saved_bytes,
        sent,
        received,
        saved,
    }
}

#[test]
fn the_owner_is_asked_at_the_offer_before_each_file_and_while_one_arrives() {
    let _turn = lock(&SERVICES);
    let small = [("a.bin", 1024)];

    let trusted = run(Deny::Never, &[("a.bin", 1024), ("b.bin", 4 * 1024 * 1024)]);
    assert_eq!(trusted.sent.state, "done");
    assert_eq!(trusted.saved.len(), 2, "{:?}", trusted.saved);

    for deny in [Deny::BeforeTheOffer, Deny::AnswerMissing] {
        let refused = run(deny, &small);
        assert_ne!(refused.sent.state, "done");
        assert!(refused.received.is_empty(), "nothing is even started");
        assert!(refused.saved.is_empty(), "{:?}", refused.saved);
    }

    let between = run(Deny::AfterTheFirstFile, &[("a.bin", 1024), ("b.bin", 1024)]);
    assert_ne!(between.sent.state, "done");
    assert_eq!(between.saved.len(), 1, "{:?}", between.saved);
    assert_eq!(between.received[0].state, "cancelled");

    let size = 256 * 1024 * 1024;
    let during = run(Deny::DuringTheFile, &[("large.bin", size)]);
    assert_ne!(during.sent.state, "done");
    assert!(during.saved.is_empty(), "{:?}", during.saved);
    assert_eq!(during.received[0].state, "cancelled");
    assert!(
        during.received[0].done_bytes < size,
        "stopped in the middle, not after the last byte: {}",
        during.received[0].done_bytes
    );

    let blip = run(Deny::OneUnreadableMoment, &[("large.bin", size)]);
    assert_eq!(blip.sent.state, "done", "one unreadable moment");
    assert_eq!(blip.saved.len(), 1);
    assert_eq!(blip.saved_bytes, size, "the file arrives whole");

    let lost = run(Deny::UnreadableFromTheMiddle, &[("large.bin", size)]);
    assert_ne!(lost.sent.state, "done");
    assert!(lost.saved.is_empty(), "{:?}", lost.saved);
    assert_eq!(lost.received[0].state, "cancelled");
    assert!(lost.received[0].done_bytes < size);
}
