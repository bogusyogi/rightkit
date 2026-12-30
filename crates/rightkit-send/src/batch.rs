//! One accepted-by-the-caller batch sent by a host with its own link: the old-peer gate, the file
//! list, the announce, then each file under a watch on its progress. The words shown for a
//! [`BatchEnd`] are the host's.

use std::io::{self, Read};
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::mpsc::{self, RecvTimeoutError};
use std::sync::{Arc, Mutex, MutexGuard};
use std::time::{Duration, Instant};

use serde::Serialize;

use crate::peer_gate::{Gate, PeerHello, gate};
use crate::proto::random_hex;
use crate::resend::{SendPlan, SentHash};
use crate::send::Entry;
use crate::transport::{
    FileDelivery, FileFailure, SmallFailure, SmallOf, SmallStage, manifest_parts,
};

fn lock<T>(m: &Mutex<T>) -> MutexGuard<'_, T> {
    m.lock().unwrap_or_else(|e| e.into_inner())
}

/// One file as the host's link sends it.
#[derive(Clone, Debug)]
pub struct BatchFile {
    pub id: String,
    /// The only file of a clipboard batch, and an image.
    pub clipboard_image: bool,
    /// `<batch>/<name>`.
    pub name: String,
    pub size: u64,
    pub mime: String,
}

/// What the host's record of the transfer learns while the batch runs.
#[derive(Debug)]
pub enum BatchNote<'a> {
    /// Files already delivered by an earlier attempt.
    Skipped {
        files: usize,
        bytes: u64,
    },
    /// The peer took the announce.
    Active,
    FileBegin {
        size: u64,
    },
    /// `done` counts the whole batch.
    Progress {
        done: u64,
        name: &'a str,
    },
    /// `sent` is the hash of the bytes that were stored, when one was taken.
    FileDone {
        index: usize,
        delivery: FileDelivery,
        sent: Option<String>,
        done: u64,
    },
    /// At least one file was stored without a receipt.
    NoReceipt,
}

pub trait BatchHost: Send + Sync + 'static {
    fn hello(&self) -> PeerHello;
    /// The hello asked for again, before a batch is refused on what [`BatchHost::hello`] said:
    /// that may be from before the peer was updated. May block.
    fn hello_again(&self) -> PeerHello {
        self.hello()
    }
    /// One small item, live only.
    fn send_live(&self, stage: SmallStage, item: &[u8]) -> Result<(), SmallFailure>;
    fn send_file(
        &self,
        file: &BatchFile,
        data: &mut (dyn Read + Send),
        progress: &(dyn Fn(u64) + Sync),
        cancel: &AtomicBool,
    ) -> Result<FileDelivery, FileFailure>;
    /// How the live connection runs, when known.
    fn route(&self) -> Option<&'static str>;
    fn note(&self, note: BatchNote<'_>);
    /// The watch gave up before the file worker reported.
    fn result_unread(&self);
    fn worker_ended(&self, joined: std::thread::Result<()>);
}

/// The limits of the watch on one file.
#[derive(Clone, Copy, Debug)]
pub struct BatchWaits {
    /// No byte has left.
    pub start: Duration,
    /// No byte has moved since the last one.
    pub stall: Duration,
    /// Every byte left and no answer came, for a file of this size.
    pub confirm: fn(u64) -> Duration,
    /// How long a stopped worker has to return.
    pub abort_grace: Duration,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Stall {
    Unconfirmed,
    NotStarted,
    Stopped,
}

/// Why the batch did not complete.
#[derive(Debug)]
pub enum BatchEnd {
    Cancelled,
    /// Cancelled after every byte of `name` left: the peer may have it.
    CancelledUnconfirmed {
        name: String,
    },
    /// The peer is too old to take a file list.
    Older {
        build: Option<String>,
    },
    /// The peer lacks the extra capability this batch needs.
    ExtraUnsupported,
    /// The peer has not said yet whether it has the extra capability.
    ExtraUnknown,
    /// The file list or the announce did not go.
    Item {
        failure: SmallFailure,
        stage: SmallStage,
    },
    /// An item could not be encoded.
    Encode(String),
    Unreadable(io::Error),
    NoThread(io::Error),
    /// Every byte of `name` left and no verdict came back.
    Uncertain {
        name: String,
    },
    /// The watch stopped the file.
    Stalled {
        stall: Stall,
        limit: Duration,
        route: Option<&'static str>,
    },
    /// The connection dropped part way through a file.
    Lost,
    /// The peer refused the file, or it could not be read.
    Refused(String),
}

enum Over {
    Cancel,
    Timeout {
        stall: Stall,
        limit: Duration,
        route: Option<&'static str>,
    },
}

/// The batch to send.
pub struct Batch<'a, A> {
    pub plan: &'a SendPlan<A>,
    pub entries: Vec<Entry>,
    pub clipboard: bool,
    /// A peer capability this batch needs beyond the file list.
    pub extra: Option<&'a str>,
    pub waits: BatchWaits,
    /// Name of the thread that sends one file.
    pub thread: &'a str,
}

pub fn run<A, H>(host: &Arc<H>, batch: Batch<'_, A>, cancel: &AtomicBool) -> Result<(), BatchEnd>
where
    A: Clone + Serialize,
    H: BatchHost,
{
    let Batch {
        plan,
        entries,
        clipboard,
        extra,
        waits,
        thread,
    } = batch;
    if cancel.load(Ordering::Relaxed) {
        return Err(BatchEnd::Cancelled);
    }
    let batch = plan.batch.clone();
    let (skipped, kept): (Vec<_>, Vec<_>) = entries
        .into_iter()
        .enumerate()
        .partition(|(i, _)| plan.delivered.contains(i));
    let skipped: Vec<Entry> = skipped.into_iter().map(|(_, e)| e).collect();
    let (indexes, entries): (Vec<usize>, Vec<Entry>) = kept.into_iter().unzip();
    if !skipped.is_empty() {
        let bytes: u64 = skipped.iter().map(|e| e.size).sum();
        host.note(BatchNote::Skipped {
            files: skipped.len(),
            bytes,
        });
    }
    if entries.is_empty() {
        return Ok(());
    }
    let mut view = host.hello();
    if matches!(
        gate(&view, extra),
        Some(Gate::Older { .. } | Gate::ExtraUnsupported)
    ) {
        view = host.hello_again();
    }
    match gate(&view, extra) {
        None => {}
        Some(Gate::Older { build }) => {
            return Err(BatchEnd::Older {
                build: build.map(str::to_string),
            });
        }
        Some(Gate::ExtraUnsupported) => return Err(BatchEnd::ExtraUnsupported),
        Some(Gate::ExtraUnknown) => return Err(BatchEnd::ExtraUnknown),
    }
    let skipped_bytes: u64 = skipped.iter().map(|e| e.size).sum();
    let total: u64 = entries.iter().map(|e| e.size).sum();
    let chunks = manifest_parts(&entries);
    for (part, files) in chunks.iter().enumerate() {
        if cancel.load(Ordering::Relaxed) {
            return Err(BatchEnd::Cancelled);
        }
        let item = serde_json::to_vec(&SmallOf::<A>::Manifest {
            id: batch.clone(),
            part: part as u32,
            files: files.clone(),
        })
        .map_err(|e| BatchEnd::Encode(e.to_string()))?;
        host.send_live(SmallStage::Manifest, &item)
            .map_err(|failure| BatchEnd::Item {
                failure,
                stage: SmallStage::Manifest,
            })?;
    }
    if cancel.load(Ordering::Relaxed) {
        return Err(BatchEnd::Cancelled);
    }
    let announce = serde_json::to_vec(&SmallOf::<A>::Batch {
        id: batch.clone(),
        count: entries.len(),
        bytes: total,
        names: entries.iter().take(8).map(|e| e.name.clone()).collect(),
        clipboard,
        parts: chunks.len() as u32,
        agent: plan.agent.clone(),
    })
    .map_err(|e| BatchEnd::Encode(e.to_string()))?;
    host.send_live(SmallStage::Announce, &announce)
        .map_err(|failure| BatchEnd::Item {
            failure,
            stage: SmallStage::Announce,
        })?;
    host.note(BatchNote::Active);
    let single_image = entries.len() == 1 && entries[0].mime.starts_with("image/");
    let mut done_before: u64 = skipped_bytes;
    let mut all_receipts = true;
    for (entry, &index) in entries.iter().zip(indexes.iter()) {
        if cancel.load(Ordering::Relaxed) {
            return Err(BatchEnd::Cancelled);
        }
        let offer = BatchFile {
            id: plan
                .attempts
                .get(index)
                .cloned()
                .unwrap_or_else(|| random_hex(16)),
            clipboard_image: clipboard && single_image,
            name: format!("{batch}/{}", entry.name),
            size: entry.size,
            mime: entry.mime.clone(),
        };
        let reader = entry.open_reader().map_err(BatchEnd::Unreadable)?;
        let sent_hash = SentHash::default();
        let hashing = plan.hashes.get(index).is_some_and(Option::is_some);
        if entry.size == 0 {
            sent_hash.finish();
        }
        let reader = if hashing {
            sent_hash.reader(reader, entry.size)
        } else {
            reader
        };
        let name = entry.name.clone();
        let size = entry.size;
        host.note(BatchNote::FileBegin { size });
        let seen = Arc::new(Mutex::new(Instant::now()));
        let moved = Arc::new(AtomicU64::new(0));
        let attempt_over = Arc::new(AtomicBool::new(false));
        let (tx, rx) = mpsc::channel::<Result<FileDelivery, FileFailure>>();
        let worker = {
            let host = Arc::clone(host);
            let (seen, moved, attempt_over, name, sent_hash) = (
                seen.clone(),
                moved.clone(),
                attempt_over.clone(),
                name.clone(),
                sent_hash.clone(),
            );
            let base = done_before;
            std::thread::Builder::new()
                .name(thread.to_string())
                .spawn(move || {
                    let mut reader = reader;
                    let last = Mutex::new(Instant::now() - Duration::from_secs(1));
                    let progress = |done: u64| {
                        if attempt_over.load(Ordering::Relaxed) {
                            return;
                        }
                        moved.store(done, Ordering::Relaxed);
                        *lock(&seen) = Instant::now();
                        let mut at = lock(&last);
                        if at.elapsed() >= Duration::from_millis(200) {
                            *at = Instant::now();
                            host.note(BatchNote::Progress {
                                done: base + done,
                                name: &name,
                            });
                        }
                    };
                    let result = host.send_file(&offer, &mut *reader, &progress, &attempt_over);
                    if result.is_ok() {
                        sent_hash.finish();
                    }
                    if tx.send(result).is_err() {
                        host.result_unread();
                    }
                })
                .map_err(BatchEnd::NoThread)?
        };
        let confirm_wait = (waits.confirm)(size);
        let mut over: Option<(Instant, Over)> = None;
        let outcome = loop {
            match rx.recv_timeout(Duration::from_millis(500)) {
                Ok(result) => break result,
                Err(RecvTimeoutError::Disconnected) => {
                    break Err(FileFailure::Lost);
                }
                Err(RecvTimeoutError::Timeout) => {}
            }
            let done = moved.load(Ordering::Relaxed);
            if over.is_none() {
                let (limit, stall) = if done >= size {
                    (confirm_wait, Stall::Unconfirmed)
                } else if done == 0 {
                    (waits.start, Stall::NotStarted)
                } else {
                    (waits.stall, Stall::Stopped)
                };
                let reason = if cancel.load(Ordering::Relaxed) {
                    Some(Over::Cancel)
                } else if lock(&seen).elapsed() >= limit {
                    Some(Over::Timeout {
                        stall,
                        limit,
                        route: host.route(),
                    })
                } else {
                    None
                };
                if let Some(reason) = reason {
                    attempt_over.store(true, Ordering::Relaxed);
                    over = Some((Instant::now(), reason));
                }
            }
            if let Some((since, _)) = &over
                && since.elapsed() >= waits.abort_grace
            {
                break Err(FileFailure::Lost);
            }
        };
        if worker.is_finished() {
            host.worker_ended(worker.join());
        }
        let delivery = match outcome {
            Ok(delivery) => delivery,
            Err(failure) => {
                attempt_over.store(true, Ordering::Relaxed);
                let all_sent = moved.load(Ordering::Relaxed) >= size;
                return Err(match (&over, failure) {
                    (Some((_, Over::Timeout { .. })), _) | (None, FileFailure::Lost)
                        if all_sent =>
                    {
                        BatchEnd::Uncertain { name }
                    }
                    (
                        Some((
                            _,
                            Over::Timeout {
                                stall,
                                limit,
                                route,
                            },
                        )),
                        _,
                    ) => BatchEnd::Stalled {
                        stall: *stall,
                        limit: *limit,
                        route: *route,
                    },
                    (None, FileFailure::Lost) => BatchEnd::Lost,
                    (Some((_, Over::Cancel)), _) | (None, FileFailure::Cancelled) if all_sent => {
                        BatchEnd::CancelledUnconfirmed { name }
                    }
                    (Some((_, Over::Cancel)), _) | (None, FileFailure::Cancelled) => {
                        BatchEnd::Cancelled
                    }
                    (None, FileFailure::Refused { detail }) => BatchEnd::Refused(detail),
                });
            }
        };
        if delivery == FileDelivery::SavedNoReceipt {
            all_receipts = false;
        }
        let sent = sent_hash
            .take()
            .filter(|_| matches!(delivery, FileDelivery::Saved | FileDelivery::SavedNoReceipt));
        done_before += entry.size;
        host.note(BatchNote::FileDone {
            index,
            delivery,
            sent,
            done: done_before,
        });
    }
    if !all_receipts {
        host.note(BatchNote::NoReceipt);
    }
    Ok(())
}
