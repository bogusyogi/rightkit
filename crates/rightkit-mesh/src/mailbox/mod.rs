//! The end-to-end encrypted store-and-forward mailbox (Pulse #138, hybrid design).
//!
//! A device that is asleep or off the network cannot be dialled. The sender seals the item to the
//! recipient's pairing key (`seal.rs`) and deposits it at the Orthic mailbox; the recipient dials
//! OUT when it wakes, pulls, opens, handles and acknowledges, and the server deletes on
//! acknowledgement (or after 7 days). The server sees endpoint ids, sizes (padded) and timing,
//! never content. Only small items (64 KB) are stored: images and files go on a live stream
//! (`transfer.rs`), and the relay forwards those without storing them (D7).

pub mod admission;
pub mod client;
pub mod protocol;
pub mod registry;
pub mod server;
pub mod store;

use std::collections::BTreeSet;
use std::fmt;
use std::sync::{Arc, Mutex};

pub use client::{MailboxClient, MailboxItem};

use crate::caps::check_small;
use crate::error::MeshError;
use crate::identity::{PeerInfo, PeerTrust};
use crate::seal::{KeyStore, open, seal};
use crate::util::random;

/// An item that was opened and is being handed to the application.
#[derive(Clone, Debug)]
pub struct Inbound {
    pub from: PeerInfo,
    pub record_id: [u8; 16],
    /// The sender's per-peer sequence; the application rejects a repeat or a step backwards.
    pub seq: u64,
    pub plaintext: Vec<u8>,
}

/// What one pull did.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct PullReport {
    /// Opened, handled and acknowledged.
    pub delivered: u32,
    /// From a revoked sender, or failing authentication; acknowledged to delete them.
    pub dropped: u32,
    /// Left in the mailbox: from a sender nobody knows here (until the item expires; `store.rs` bounds
    /// how much one sender may leave), no key exchanged yet, or the application's handler failed. Items
    /// a pull starts behind ([`Mailbox::pull`]) are not counted.
    pub held: u32,
}

/// The unbroken run of items from unknown senders at the head of the mailbox. They stay until they
/// expire, so a pull starts at the run's last item: fetching them all each time could use up the
/// caller's time before the mail behind them is reached.
#[derive(Clone, Default)]
struct HeldRun {
    last: Option<(u64, [u8; 16])>,
    senders: BTreeSet<[u8; 32]>,
    ended: bool,
}

impl HeldRun {
    fn extend(&mut self, item: &MailboxItem) {
        if !self.ended {
            self.last = Some((item.seq, item.record_id));
            self.senders.insert(item.from);
        }
    }

    /// Whether every sender of the run is still unknown.
    fn stands(&self, trust: &dyn PeerTrust) -> Result<bool, MeshError> {
        for sender in &self.senders {
            if trust.peer(sender)?.is_some() || trust.is_revoked(sender)? {
                return Ok(false);
            }
        }
        Ok(true)
    }

    /// The sequence to collect after, so that the run's last item comes first.
    fn after(&self) -> u64 {
        self.last.map_or(0, |(seq, _)| seq.saturating_sub(1))
    }

    /// Whether `page`, collected from [`HeldRun::after`], still starts with the run's last item. When
    /// that item is gone the server may have started its sequence again below it.
    fn leads(&self, page: &[MailboxItem]) -> bool {
        self.last.is_none_or(|last| {
            page.first()
                .is_some_and(|item| (item.seq, item.record_id) == last)
        })
    }
}

/// Opens each item of one page and hands it to `handle`. Returns the sequences to acknowledge and, when
/// the trust source could not answer, the error that stopped the page before that item. `run` grows by
/// the unknown senders' items that continue it.
fn take_page(
    trust: &dyn PeerTrust,
    keys: &dyn KeyStore,
    local: &[u8; 32],
    page: Vec<MailboxItem>,
    report: &mut PullReport,
    run: &mut HeldRun,
    handle: &mut impl FnMut(Inbound) -> Result<(), MeshError>,
) -> (Vec<u64>, Result<(), MeshError>) {
    let mut acks = Vec::new();
    for item in page {
        let sender = trust.peer(&item.from).and_then(|peer| match peer {
            Some(peer) => Ok((Some(peer), false)),
            None => Ok((None, trust.is_revoked(&item.from)?)),
        });
        let from = match sender {
            Ok((Some(from), _)) => from,
            Ok((None, true)) => {
                report.dropped += 1;
                run.ended = true;
                acks.push(item.seq);
                continue;
            }
            Ok((None, false)) => {
                report.held += 1;
                run.extend(&item);
                continue;
            }
            Err(error) => return (acks, Err(error)),
        };
        run.ended = true;
        let candidates = keys.keys(&item.from);
        match open(
            &candidates,
            &item.from,
            local,
            &item.record_id,
            &item.sealed,
        ) {
            Ok((seq, plaintext)) => {
                let inbound = Inbound {
                    from,
                    record_id: item.record_id,
                    seq,
                    plaintext,
                };
                match handle(inbound) {
                    Ok(()) => {
                        report.delivered += 1;
                        acks.push(item.seq);
                    }
                    Err(_) => report.held += 1,
                }
            }
            Err(MeshError::NoKeys) => report.held += 1,
            Err(_) => {
                report.dropped += 1;
                acks.push(item.seq);
            }
        }
    }
    (acks, Ok(()))
}

/// The device side of the mailbox: deposit to a peer, pull from our own.
pub struct Mailbox {
    client: MailboxClient,
    local: [u8; 32],
    trust: Arc<dyn PeerTrust>,
    keys: Arc<dyn KeyStore>,
    held: Mutex<HeldRun>,
}

impl fmt::Debug for Mailbox {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("Mailbox")
    }
}

impl Mailbox {
    pub fn new(
        client: MailboxClient,
        local: [u8; 32],
        trust: Arc<dyn PeerTrust>,
        keys: Arc<dyn KeyStore>,
    ) -> Self {
        Self {
            client,
            local,
            trust,
            keys,
            held: Mutex::default(),
        }
    }

    /// Tell the server which paired devices may deposit into this device's mailbox. Run after every
    /// pairing, introduction or revocation, and on every start. When the paired devices cannot be read,
    /// nothing is sent and the server keeps its list.
    pub async fn sync_allow(&self) -> Result<(), MeshError> {
        let senders: Vec<[u8; 32]> = self
            .trust
            .members()?
            .into_iter()
            .map(|m| m.endpoint)
            .collect();
        self.client.set_allow(&senders).await
    }

    /// Seal `plaintext` (at most 64 KB) for the paired device `peer` and deposit it. `seq` is the
    /// caller's persisted per-peer counter. Returns the record id the receipt will name.
    pub async fn deposit(
        &self,
        peer: &[u8; 32],
        seq: u64,
        plaintext: &[u8],
    ) -> Result<[u8; 16], MeshError> {
        check_small(plaintext.len() as u64).map_err(MeshError::Refused)?;
        if self.trust.peer(peer)?.is_none() {
            return Err(MeshError::NotPaired);
        }
        let keys = self
            .keys
            .keys(peer)
            .into_iter()
            .next()
            .ok_or(MeshError::NoKeys)?;
        let record_id = random::<16>()?;
        let sealed = seal(&keys, &self.local, &record_id, seq, plaintext)?;
        self.client.deposit(peer, &record_id, &sealed).await?;
        Ok(record_id)
    }

    /// Dial out, collect everything waiting, open it and give each item to `handle`. An item is
    /// acknowledged (and so deleted) only after `handle` returned `Ok`. When the paired devices cannot
    /// be read, the pull stops there with the error; only items finished before are acknowledged.
    ///
    /// Items from unknown senders at the head of the mailbox are not fetched again (only the last
    /// of them is), until one of those senders is paired or revoked here.
    pub async fn pull(
        &self,
        mut handle: impl FnMut(Inbound) -> Result<(), MeshError>,
    ) -> Result<PullReport, MeshError> {
        let mut report = PullReport::default();
        let mut run = self.held.lock().unwrap_or_else(|e| e.into_inner()).clone();
        if !run.stands(self.trust.as_ref())? {
            run = HeldRun::default();
        }
        run.ended = false;
        let mut after = run.after();
        let mut resuming = run.last.is_some();
        loop {
            let page = self.client.collect(after, protocol::MAX_COLLECT).await?;
            if std::mem::take(&mut resuming) && !run.leads(&page) {
                run = HeldRun::default();
                after = 0;
                continue;
            }
            let page_len = page.len();
            after = page.iter().map(|item| item.seq).fold(after, u64::max);
            let (acks, taken) = take_page(
                self.trust.as_ref(),
                self.keys.as_ref(),
                &self.local,
                page,
                &mut report,
                &mut run,
                &mut handle,
            );
            *self.held.lock().unwrap_or_else(|e| e.into_inner()) = run.clone();
            let acked = if acks.is_empty() {
                Ok(0)
            } else {
                self.client.ack(&acks).await
            };
            taken?;
            acked?;
            if page_len < protocol::MAX_COLLECT as usize {
                return Ok(report);
            }
        }
    }
}

#[cfg(all(test, feature = "devicelink"))]
mod tests {
    use super::*;
    use crate::registry_trust::RegistryTrust;
    use crate::registry_trust::faults::{FAULTS, PAIRED, REVOKED, UNKNOWN, damage, registry};
    use crate::seal::{MemoryKeyStore, PairKeys};

    const LOCAL: [u8; 32] = [9; 32];

    fn keys() -> MemoryKeyStore {
        let keys = MemoryKeyStore::new();
        keys.save(PairKeys {
            peer: PAIRED,
            epoch: 1,
            send: [8; 32],
            recv: [7; 32],
        })
        .unwrap();
        keys
    }

    fn item(seq: u64, from: [u8; 32]) -> MailboxItem {
        let sender = PairKeys {
            peer: LOCAL,
            epoch: 1,
            send: [7; 32],
            recv: [8; 32],
        };
        let record_id = [seq as u8; 16];
        MailboxItem {
            seq,
            from,
            record_id,
            deposited_ms: 1,
            sealed: seal(&sender, &from, &record_id, seq, b"hello").unwrap(),
        }
    }

    #[test]
    fn only_a_revoked_senders_item_is_dropped_and_an_unknown_one_blocks_nothing() {
        let trust = RegistryTrust::new(registry());
        let mut report = PullReport::default();
        let mut run = HeldRun::default();
        let page = vec![item(1, UNKNOWN), item(2, REVOKED), item(3, PAIRED)];
        let (acks, taken) = take_page(
            &trust,
            &keys(),
            &LOCAL,
            page,
            &mut report,
            &mut run,
            &mut |_| Ok(()),
        );
        taken.unwrap();
        assert_eq!(acks, [2, 3]);
        assert_eq!(
            report,
            PullReport {
                delivered: 1,
                dropped: 1,
                held: 1
            }
        );
    }

    #[test]
    fn an_unreadable_registry_acknowledges_nothing_and_stops_the_page() {
        for fault in FAULTS {
            let path = registry();
            let trust = RegistryTrust::new(path.clone());
            damage(&path, fault);
            let mut report = PullReport::default();
            let page = vec![item(1, REVOKED), item(2, PAIRED)];
            let mut run = HeldRun::default();
            let (acks, taken) = take_page(
                &trust,
                &keys(),
                &LOCAL,
                page,
                &mut report,
                &mut run,
                &mut |_| panic!("handed over"),
            );
            assert!(run.last.is_none(), "{fault}");
            assert!(matches!(taken, Err(MeshError::Store(_))), "{fault}");
            assert!(acks.is_empty(), "{fault}");
            assert_eq!(report, PullReport::default(), "{fault}");
        }
    }

    #[test]
    fn a_registry_lost_midway_keeps_the_finished_items_and_leaves_the_rest() {
        for fault in FAULTS {
            let path = registry();
            let trust = RegistryTrust::new(path.clone());
            let mut report = PullReport::default();
            let page = vec![item(1, PAIRED), item(2, PAIRED), item(3, REVOKED)];
            let (acks, taken) = take_page(
                &trust,
                &keys(),
                &LOCAL,
                page,
                &mut report,
                &mut HeldRun::default(),
                &mut |_| {
                    damage(&path, fault);
                    Ok(())
                },
            );
            assert!(taken.is_err(), "{fault}");
            assert_eq!(acks, [1], "{fault}");
        }
    }

    #[test]
    fn a_pull_resumes_at_the_last_unknown_item_of_the_leading_run() {
        let trust = RegistryTrust::new(registry());
        let mut run = HeldRun::default();
        assert_eq!(run.after(), 0);
        let page = vec![
            item(4, UNKNOWN),
            item(6, UNKNOWN),
            item(7, PAIRED),
            item(8, UNKNOWN),
        ];
        let (_, taken) = take_page(
            &trust,
            &keys(),
            &LOCAL,
            page,
            &mut PullReport::default(),
            &mut run,
            &mut |_| Ok(()),
        );
        taken.unwrap();
        assert_eq!(run.after(), 5);
        assert!(run.leads(&[item(6, UNKNOWN), item(8, UNKNOWN)]));
        assert!(!run.leads(&[item(8, UNKNOWN)]));
        assert!(!run.leads(&[]));
    }

    #[test]
    fn a_run_ends_when_a_sender_of_it_becomes_known() {
        let trust = RegistryTrust::new(registry());
        for (sender, stands) in [(UNKNOWN, true), (PAIRED, false), (REVOKED, false)] {
            let mut run = HeldRun::default();
            run.extend(&item(1, sender));
            assert_eq!(run.stands(&trust).unwrap(), stands);
        }
        for fault in FAULTS {
            let path = registry();
            let trust = RegistryTrust::new(path.clone());
            damage(&path, fault);
            let mut run = HeldRun::default();
            run.extend(&item(1, UNKNOWN));
            assert!(run.stands(&trust).is_err(), "{fault}");
        }
    }
}
