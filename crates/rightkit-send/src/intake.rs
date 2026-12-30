//! The receive rules of a host that gives its own verdicts: the order in which a small item and a
//! file of an accepted batch are checked and taken. The verdicts, the records shown and every
//! word are the host's. [`crate::transport::Receiver`] is the whole receiver for a host that
//! needs nothing of its own.

use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use serde::Serialize;
use serde::de::DeserializeOwned;

use crate::inbound::{InboundSession, LegacySenders, Receipt, Receipts, Sessions, claim};
use crate::manifest_store::{Kept, ListClaim, ListRefusal, ManifestStore};
use crate::proto::{random_hex, reserve_unique, sanitize_relative, target_path};
use crate::transport::{
    FILES_MAX, ManifestEntry, NameProblem, SMALL_MAX, SmallOf, split_name, strict_relative,
};

/// The longest id a text item may carry.
const TEXT_ID_MAX: usize = 64;

/// What happened to a small item.
#[derive(Debug)]
pub enum Screened<E> {
    Handled,
    Dropped(&'static str),
    /// Nobody answered, or receiving is off.
    Held,
    /// The host ended it without asking anybody.
    Ended(E),
    Unsupported,
}

/// An announce that was accepted.
pub struct Announce<A> {
    pub count: usize,
    pub bytes: u64,
    /// The sender asked for its files to go to the clipboard.
    pub clipboard: bool,
    /// Names and sizes from the file list; `None` for an announce without one.
    pub manifest: Option<HashMap<String, u64>>,
    /// The sender's tag and the folder the host chose for it.
    pub tagged: Option<(A, PathBuf)>,
}

/// The host of one sender's small items.
pub trait SmallHost<A> {
    type End;
    fn enabled(&self) -> bool;
    /// This text item was taken before.
    fn seen(&self, id: &str) -> bool;
    /// The verdict on an offer; `None` when nobody answered.
    fn decide(
        &self,
        count: usize,
        bytes: u64,
        names: &[(String, u64)],
        is_message: bool,
        tagged: bool,
    ) -> Result<Option<bool>, Self::End>;
    /// Keep a text item that was accepted.
    fn take_text(&self, id: &str, text: String, clipboard: bool) -> Result<(), Self::End>;
    fn manifests(&self) -> &Mutex<ManifestStore<String>>;
    fn legacy(&self) -> &LegacySenders;
    /// An announce without the file list it needs.
    fn note_legacy(&self);
    fn check_tag(
        &self,
        tag: &A,
        count: usize,
        bytes: u64,
        manifest: Option<&[ManifestEntry]>,
    ) -> Result<(), &'static str>;
    /// A tagged batch from this sender is taken without asking.
    fn auto_eligible(&self) -> bool;
    /// Charge a batch taken without asking against the host's limits.
    fn auto_take(&self, bytes: u64) -> Result<(), &'static str>;
    fn auto_accepted(&self, count: usize, bytes: u64);
    fn tag_refused(&self, reason: &'static str, auto: bool);
    /// Where an accepted tagged batch goes.
    fn tag_dir(&self, tag: &A, bytes: u64) -> Result<PathBuf, &'static str>;
    fn open(&self, id: String, announce: Announce<A>);
}

/// Take one small item from the proven peer `peer`. `bare_allowed`: this peer may announce
/// without a file list.
pub fn receive_small<A, H>(
    host: &H,
    peer: &str,
    bare_allowed: bool,
    plaintext: &[u8],
) -> Screened<H::End>
where
    A: Serialize + DeserializeOwned + Default,
    H: SmallHost<A>,
{
    if !host.enabled() {
        return Screened::Held;
    }
    let Ok(small) = serde_json::from_slice::<SmallOf<A>>(plaintext) else {
        return Screened::Unsupported;
    };
    let peer = peer.to_string();
    let forget = |id: &str| {
        host.manifests()
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .forget(&peer, id);
    };
    match small {
        SmallOf::Text {
            id,
            text,
            clipboard,
        } => {
            if text.len() > SMALL_MAX || id.len() > TEXT_ID_MAX {
                return Screened::Dropped("text_malformed");
            }
            if host.seen(&id) {
                return Screened::Handled;
            }
            let answer = match host.decide(1, text.len() as u64, &[], true, false) {
                Ok(answer) => answer,
                Err(end) => return Screened::Ended(end),
            };
            match answer {
                None => Screened::Held,
                Some(false) => Screened::Dropped("owner_or_trust_declined"),
                Some(true) => match host.take_text(&id, text, clipboard) {
                    Ok(()) => Screened::Handled,
                    Err(end) => Screened::Ended(end),
                },
            }
        }
        SmallOf::Manifest { id, part, files } => {
            let kept = host
                .manifests()
                .lock()
                .unwrap_or_else(|e| e.into_inner())
                .keep(&peer, &id, part, files);
            match kept {
                Kept::Stored => Screened::Handled,
                Kept::Malformed => Screened::Dropped("manifest_malformed"),
                Kept::TooManyFiles => Screened::Dropped("manifest_too_many_files"),
            }
        }
        SmallOf::Batch {
            id,
            count,
            bytes,
            names,
            clipboard,
            parts,
            agent: tag,
        } => {
            if count == 0 || count > FILES_MAX || split_name(&format!("{id}/x")).is_none() {
                return Screened::Dropped("announce_malformed");
            }
            let listed = host
                .manifests()
                .lock()
                .unwrap_or_else(|e| e.into_inner())
                .announced(
                    &peer,
                    ListClaim {
                        id: &id,
                        parts,
                        count,
                        bytes,
                    },
                    bare_allowed,
                    u64::MAX,
                );
            let manifest = match listed {
                Ok(Some(all)) => {
                    host.legacy().clear(&peer);
                    Some(all)
                }
                Ok(None) => None,
                Err(ListRefusal::Missing) => {
                    return Screened::Dropped("manifest_missing_or_mismatched");
                }
                Err(ListRefusal::Invalid) => {
                    return Screened::Dropped("manifest_names_invalid");
                }
                Err(ListRefusal::Required) => {
                    host.note_legacy();
                    return Screened::Dropped("announce_without_manifest_legacy_sender");
                }
            };
            let shown: Vec<(String, u64)> = match &manifest {
                Some(all) => all
                    .iter()
                    .take(8)
                    .map(|f| (f.name.clone(), f.size))
                    .collect(),
                None => names.iter().take(8).map(|n| (n.clone(), 0)).collect(),
            };
            if let Some(tag) = &tag
                && let Err(reason) = host.check_tag(tag, count, bytes, manifest.as_deref())
            {
                forget(&id);
                host.tag_refused(reason, false);
                return Screened::Dropped(reason);
            }
            let auto = tag.is_some() && host.auto_eligible();
            let verdict = if auto {
                if let Err(reason) = host.auto_take(bytes) {
                    forget(&id);
                    host.tag_refused(reason, true);
                    return Screened::Dropped(reason);
                }
                host.auto_accepted(count, bytes);
                Some(true)
            } else {
                match host.decide(count, bytes, &shown, false, tag.is_some()) {
                    Ok(answer) => answer,
                    Err(end) => {
                        forget(&id);
                        return Screened::Ended(end);
                    }
                }
            };
            if verdict.is_some() {
                forget(&id);
            }
            let tagged = match (verdict, tag) {
                (Some(true), Some(tag)) => match host.tag_dir(&tag, bytes) {
                    Ok(dir) => Some((tag, dir)),
                    Err(reason) => {
                        host.tag_refused(reason, auto);
                        return Screened::Dropped(reason);
                    }
                },
                _ => None,
            };
            match verdict {
                None => Screened::Held,
                Some(false) => Screened::Dropped("owner_or_trust_declined"),
                Some(true) => {
                    host.open(
                        id,
                        Announce {
                            count,
                            bytes,
                            clipboard,
                            manifest: manifest
                                .map(|all| all.into_iter().map(|f| (f.name, f.size)).collect()),
                            tagged,
                        },
                    );
                    Screened::Handled
                }
            }
        }
    }
}

/// The host of the files of accepted batches.
pub trait FileHost: Send + 'static {
    /// What the host keeps with a session.
    type Meta: Clone;
    fn enabled(&self) -> bool;
    /// The owner blocked this device.
    fn blocked(&self, device_id: &str) -> bool;
    fn paired(&self, device_id: &str) -> bool;
    /// Run `f` on the open sessions, after ending the expired ones.
    fn sessions<R>(&self, f: impl FnOnce(&mut Sessions<Self::Meta>) -> R) -> R;
    fn receipts(&self) -> Receipts;
    fn cancelled(&self, batch: &str) -> bool;
    fn now_ms(&self) -> u64;
    /// The file sits in the folder another account reads.
    fn shared_folder(&self, file: &Path) -> bool;
    /// Remove a file that was not completed.
    fn discard(&self, file: &Path);
    fn progress(&self, transfer: &str, delta: u64, name: String);
    /// A repeat of a file that was already stored.
    fn repeated(&self, transfer: &str, size: u64, folder: Option<String>, saved: &[String]);
    fn stored(&self, transfer: &str, folder: Option<String>, saved: &[String]);
    /// Every file of the batch arrived.
    fn completed(
        &self,
        transfer: &str,
        meta: Option<&Self::Meta>,
        device_id: &str,
        saved: &[String],
    );
    fn stopped(&self, transfer: &str);
    fn removed(&self, transfer: &str);
    fn saved_shared(&self, device_id: &str, size: u64);
    fn receipt_failed(&self, batch: &str, attempt: &str);
}

/// One file as the sender offers it.
pub struct OfferedFile<'a> {
    /// The send attempt.
    pub id: &'a str,
    /// `<batch>/<name>`.
    pub name: &'a str,
    pub size: u64,
}

/// Why a file was not begun.
#[derive(Debug)]
pub enum BeginRefusal {
    Off,
    Blocked,
    NotPaired,
    NotASend,
    Name(NameProblem),
    NotAccepted,
    Save(String),
}

/// Why an open file stopped.
#[derive(Debug)]
pub enum SinkRefusal {
    Cancelled,
    NotPaired,
    Closed,
    Save(String),
}

pub enum Begun<H: FileHost> {
    Sink(Box<FileSink<H>>),
    AlreadyCommitted,
}

/// Check one offered file of the proven peer `device_id` and open it.
pub fn begin<H: FileHost>(
    host: Arc<H>,
    device_id: &str,
    offer: OfferedFile<'_>,
) -> Result<Begun<H>, BeginRefusal> {
    if !host.enabled() {
        return Err(BeginRefusal::Off);
    }
    if host.blocked(device_id) {
        return Err(BeginRefusal::Blocked);
    }
    if !host.paired(device_id) {
        return Err(BeginRefusal::NotPaired);
    }
    let (batch, relative) = split_name(offer.name).ok_or(BeginRefusal::NotASend)?;
    let strict = host.sessions(|s| s.get(batch).is_some_and(|x| x.manifest.is_some()));
    let parts = if strict {
        strict_relative(relative).map_err(BeginRefusal::Name)?
    } else {
        sanitize_relative(relative)
    };
    let receipt = host
        .receipts()
        .read(batch, offer.id)
        .filter(|r| r.device_id == device_id && r.relative == relative && r.size == offer.size);
    enum Claimed<M> {
        File(String, PathBuf),
        Committed(String, bool, Vec<String>, M),
    }
    let claimed = host
        .sessions(|s| {
            let session: &mut InboundSession<H::Meta> =
                claim(s, batch, device_id, relative, offer.size)?;
            if let Some(receipt) = &receipt {
                session.saved.push(receipt.path.clone());
                return Some(Claimed::Committed(
                    session.transfer_id.clone(),
                    session.remaining == 0,
                    session.saved.clone(),
                    session.meta.clone(),
                ));
            }
            Some(Claimed::File(
                session.transfer_id.clone(),
                session.save_dir.clone(),
            ))
        })
        .ok_or(BeginRefusal::NotAccepted)?;
    let (transfer_id, dir) = match claimed {
        Claimed::File(transfer_id, dir) => (transfer_id, dir),
        Claimed::Committed(transfer_id, last, all, meta) => {
            let folder = receipt.as_ref().and_then(|r| {
                Path::new(&r.path)
                    .parent()
                    .map(|p| p.to_string_lossy().into_owned())
            });
            host.repeated(&transfer_id, offer.size, folder, &all);
            if last {
                host.sessions(|s| s.remove(batch));
                host.completed(&transfer_id, Some(&meta), device_id, &all);
            }
            return Ok(Begun::AlreadyCommitted);
        }
    };
    // The name itself is taken only once the file is whole.
    let wanted = target_path(&dir, &parts).map_err(|e| BeginRefusal::Save(e.to_string()))?;
    let staging = wanted.with_file_name(format!(".{}.part", random_hex(8)));
    let writer = rightkit_fs::AtomicWriter::create_with(
        &staging,
        rightkit_fs::AtomicWriteOptions {
            privacy: rightkit_fs::Privacy::OwnerOnlyUnixInheritWindows,
            ..rightkit_fs::AtomicOptions::default().into()
        },
    )
    .map_err(|e| {
        host.discard(&staging);
        BeginRefusal::Save(e.to_string())
    })?;
    Ok(Begun::Sink(Box::new(FileSink {
        host,
        writer: Some(writer),
        dir,
        parts: parts.clone(),
        staging,
        final_path: wanted,
        transfer_id,
        device_id: device_id.to_string(),
        batch: batch.to_string(),
        display: parts.join("/"),
        relative: relative.to_string(),
        size: offer.size,
        attempt: offer.id.to_string(),
        last: Instant::now() - Duration::from_secs(1),
        done: 0,
        reported: 0,
    })))
}

/// One open file of an accepted batch.
pub struct FileSink<H: FileHost> {
    host: Arc<H>,
    writer: Option<rightkit_fs::AtomicWriter>,
    dir: PathBuf,
    parts: Vec<String>,
    staging: PathBuf,
    /// Where the file goes; the name may change at commit if it is taken.
    final_path: PathBuf,
    transfer_id: String,
    device_id: String,
    batch: String,
    display: String,
    relative: String,
    size: u64,
    attempt: String,
    last: Instant,
    done: u64,
    reported: u64,
}

impl<H: FileHost> FileSink<H> {
    #[cfg(feature = "mesh")]
    pub(crate) fn host(&self) -> Arc<H> {
        self.host.clone()
    }

    pub fn path(&self) -> &Path {
        &self.final_path
    }

    fn touch(&self) {
        self.host.sessions(|s| {
            if let Some(x) = s.get_mut(&self.batch) {
                x.born = Instant::now();
            }
        });
    }

    pub fn write(&mut self, chunk: &[u8]) -> Result<(), SinkRefusal> {
        if self.host.cancelled(&self.batch) {
            return Err(SinkRefusal::Cancelled);
        }
        self.touch();
        let writer = self.writer.as_mut().ok_or(SinkRefusal::Closed)?;
        writer
            .write_all(chunk)
            .map_err(|e| SinkRefusal::Save(e.to_string()))?;
        self.done += chunk.len() as u64;
        if self.last.elapsed() >= Duration::from_millis(200) {
            self.last = Instant::now();
            if !self.host.paired(&self.device_id) {
                return Err(SinkRefusal::NotPaired);
            }
            let (delta, name) = (self.done - self.reported, self.display.clone());
            self.reported = self.done;
            self.host.progress(&self.transfer_id, delta, name);
        }
        Ok(())
    }

    pub fn abort(mut self) {
        drop(self.writer.take());
        self.host.sessions(|s| s.remove(&self.batch));
        self.host.stopped(&self.transfer_id);
    }

    /// Commit the file. `false`: stored, but its receipt could not be written.
    pub fn finish(self) -> Result<bool, SinkRefusal> {
        self.finish_at().map(|(receipted, _)| receipted)
    }

    /// [`FileSink::finish`], also saying where the file went.
    pub fn finish_at(mut self) -> Result<(bool, PathBuf), SinkRefusal> {
        self.touch();
        if self.host.cancelled(&self.batch) {
            drop(self.writer.take());
            return Err(SinkRefusal::Cancelled);
        }
        if !self.host.paired(&self.device_id) {
            drop(self.writer.take());
            self.host.sessions(|s| s.remove(&self.batch));
            self.host.removed(&self.transfer_id);
            return Err(SinkRefusal::NotPaired);
        }
        let writer = self.writer.take().ok_or(SinkRefusal::Closed)?;
        let shared = self.host.shared_folder(&self.final_path);
        writer
            .commit_checked(|temp| {
                #[cfg(unix)]
                {
                    use std::os::unix::fs::PermissionsExt;
                    let mode = if shared { 0o640 } else { 0o600 };
                    std::fs::set_permissions(temp, std::fs::Permissions::from_mode(mode))?;
                }
                #[cfg(not(unix))]
                let _ = temp;
                Ok(())
            })
            .map_err(|e| SinkRefusal::Save(e.to_string()))?;
        self.final_path = reserve_unique(&self.dir, &self.parts)
            .and_then(|path| {
                std::fs::rename(&self.staging, &path)
                    .map(|()| path.clone())
                    .inspect_err(|_| self.host.discard(&path))
            })
            .map_err(|e| {
                self.host.discard(&self.staging);
                SinkRefusal::Save(e.to_string())
            })?;
        if shared {
            self.host.saved_shared(&self.device_id, self.size);
        }
        let receipt_ok = match self.host.receipts().write(&Receipt {
            batch: self.batch.clone(),
            attempt: self.attempt.clone(),
            device_id: self.device_id.clone(),
            relative: self.relative.clone(),
            size: self.size,
            path: self.final_path.to_string_lossy().into_owned(),
            at_ms: self.host.now_ms(),
        }) {
            Ok(()) => true,
            Err(_) => {
                self.host.receipt_failed(&self.batch, &self.attempt);
                false
            }
        };
        let saved = self.final_path.to_string_lossy().into_owned();
        let folder = self
            .final_path
            .parent()
            .map(|p| p.to_string_lossy().into_owned());
        let finished = self.host.sessions(|s| {
            s.get_mut(&self.batch).map(|x| {
                x.born = Instant::now();
                x.saved.push(saved.clone());
                (x.remaining == 0, x.saved.clone(), x.meta.clone())
            })
        });
        let (last, all, meta) = match finished {
            Some((last, all, meta)) => (last, all, Some(meta)),
            None => (true, vec![saved], None),
        };
        self.host.stored(&self.transfer_id, folder, &all);
        if last {
            self.host.sessions(|s| s.remove(&self.batch));
            self.host
                .completed(&self.transfer_id, meta.as_ref(), &self.device_id, &all);
        }
        Ok((receipt_ok, self.final_path))
    }
}
