//! Offline proof of `rightkit-vault-sync`: the signed roster and the client sync, against an in-memory server that can
//! be told to misbehave. Every proof prints `ok` or the run fails with a non-zero exit. Synthetic data only; no
//! network, no clock, no secrets. The server here is hostile by construction: it stores what it is given, orders
//! it, and when asked it lies, forks, rolls back, replays, loses checkpoints and lets a revoked device write. In its
//! default mode it also keeps the chain the way the sync worker does: a push lands only at head + 1 after the head
//! link, a repeat of an operation answers `Duplicate` at its original position, and the floors it reports are the
//! positions of the checkpoints it holds.

use std::cell::{Cell, RefCell};
use std::collections::BTreeMap;

use rightkit_vault_sync::http::{base64_decode, base64_encode, error_for_status, push_chunks};
use rightkit_vault_sync::{
    chain_link, key_id, open_bundle, refusal_from_worker, seal_bundle, Action, AppendOutcome,
    BundleContents, Config, DeviceId, DeviceKeys, EnrollTranscript, Error, Hash, KeyWrap,
    NewDeviceSession, OpDraft, OpKind, OpPage, PairingProof, PairingReveal, PushItem, PushOutcome,
    Refusal, RefusalCode, Roster, RosterEntry, Route, ServerOp, SignedCheckpoint, SignedOp,
    SyncClient, SyncReport, SyncServer, TransportError, ZERO_HASH,
};
use sha2::{Digest, Sha256};
use zeroize::Zeroizing;

type R<T> = Result<T, String>;

const ACCOUNT: &str = "acct_demo0000000001";
const COL: &str = "col_main";
const COL_KEY: [u8; 32] = [7u8; 32];
const NEW_KEY: [u8; 32] = [9u8; 32];

fn e<T>(r: Result<T, Error>) -> R<T> {
    r.map_err(|x| x.to_string())
}

fn check(cond: bool, what: &str) -> R<()> {
    if cond {
        println!("ok   {what}");
        Ok(())
    } else {
        Err(format!("FAILED {what}"))
    }
}

/// The call must fail with exactly `want`.
fn refused<T>(r: Result<T, Error>, want: Error, what: &str) -> R<()> {
    match r {
        Err(got) if got == want => {
            println!("ok   {what} -> refused: {got}");
            Ok(())
        }
        Err(got) => Err(format!("FAILED {what}: wanted `{want}`, got `{got}`")),
        Ok(_) => Err(format!("FAILED {what}: accepted")),
    }
}

/// Deterministic synthetic device keys.
fn dkeys(n: u8) -> R<DeviceKeys> {
    e(DeviceKeys::from_seeds(&[n; 32], &[n.wrapping_add(100); 32]))
}

fn sealed(tag: &str) -> Vec<u8> {
    format!("synthetic-ciphertext:{tag}").into_bytes()
}

/// Three operations per page, so a handful of writes exercises paging.
fn cfg_with(retention: u64) -> Config {
    Config {
        page_size: 3,
        tombstone_retention: retention,
        ..Config::default()
    }
}

fn cfg() -> Config {
    cfg_with(1000)
}

struct Clock(Cell<u64>);

impl Clock {
    fn tick(&self) -> u64 {
        self.0.set(self.0.get() + 1_000_000);
        self.0.get()
    }
}

fn hexs(bytes: &[u8]) -> String {
    bytes.iter().map(|b| format!("{b:02x}")).collect()
}

// ---- the in-memory server -------------------------------------------------------------------------------------

#[derive(Clone, Default)]
struct Inner {
    roster: Vec<RosterEntry>,
    ops: Vec<ServerOp>,
    links: Vec<Hash>,
    checkpoints: BTreeMap<DeviceId, SignedCheckpoint>,
    wraps: Vec<KeyWrap>,
}

impl Inner {
    fn link_at(&self, seq: u64) -> Hash {
        if seq == 0 {
            return ZERO_HASH;
        }
        usize::try_from(seq - 1)
            .ok()
            .and_then(|i| self.links.get(i))
            .copied()
            .unwrap_or(ZERO_HASH)
    }

    fn append(&mut self, op: SignedOp) -> u64 {
        let seq = self.ops.len() as u64 + 1;
        let link = chain_link(&self.link_at(seq - 1), seq, &op.envelope_hash());
        self.links.push(link);
        self.ops.push(ServerOp {
            server_seq: seq,
            op,
        });
        seq
    }
}

#[derive(Default)]
struct Mode {
    /// Refuse a push from a device the roster revoked (permanent) or does not hold (retry later).
    enforce_roster: bool,
    /// Refuse a pull the way the worker does: log below a checkpoint, cursor beyond the head, revoked device.
    guard_log: bool,
    down: bool,
    fail_after_apply: bool,
    roster_override: Option<Vec<RosterEntry>>,
    /// Show only the roster entries up to this sequence, until a push is refused for a revoked device.
    roster_limit: Option<u64>,
    /// Answer every roster append with this 422 code.
    roster_refuse: Option<String>,
    /// Answer every checkpoint put with this 409 code.
    checkpoint_refuse: Option<String>,
    checkpoint_override: Option<Vec<SignedCheckpoint>>,
    reorder_pages: bool,
    /// Another device appends this operation just before the next push lands (a race).
    race: Option<SignedOp>,
    /// Accept at the right place but answer a different chain link.
    lie_link: bool,
    /// Claim a device is revoked on a pull / on a push, whatever the roster says.
    claim_pull: bool,
    claim_push: bool,
}

#[derive(Default)]
struct MemServer {
    inner: RefCell<Inner>,
    mode: RefCell<Mode>,
}

impl MemServer {
    fn configure(&self, f: impl FnOnce(&mut Mode)) {
        f(&mut self.mode.borrow_mut());
    }
    fn snapshot(&self) -> Inner {
        self.inner.borrow().clone()
    }
    fn restore(&self, state: Inner) {
        *self.inner.borrow_mut() = state;
    }
    /// A hostile append: no dedup, no checks.
    fn inject(&self, op: SignedOp) {
        self.inner.borrow_mut().append(op);
    }
    fn inject_wrap(&self, wrap: KeyWrap) {
        self.inner.borrow_mut().wraps.push(wrap);
    }
    fn ops_len(&self) -> usize {
        self.inner.borrow().ops.len()
    }
    fn head(&self) -> (u64, Hash) {
        let inner = self.inner.borrow();
        let len = inner.ops.len() as u64;
        (len, inner.link_at(len))
    }
    fn replay(&self, index: usize) -> R<()> {
        let op = self
            .inner
            .borrow()
            .ops
            .get(index)
            .map(|s| s.op.clone())
            .ok_or("no such operation to replay")?;
        self.inject(op);
        Ok(())
    }
    fn checkpoint_of(&self, device: &DeviceId) -> Option<SignedCheckpoint> {
        self.inner.borrow().checkpoints.get(device).cloned()
    }
    fn down(&self) -> Result<(), TransportError> {
        if self.mode.borrow().down {
            Err(TransportError::Unavailable {
                retry_after_ms: None,
            })
        } else {
            Ok(())
        }
    }
    fn roster_view(&self) -> Option<Roster> {
        let inner = self.inner.borrow();
        let first = inner.roster.first()?;
        let mut roster = Roster::new(&first.account, first.device.clone());
        for entry in &inner.roster {
            let _ = roster.apply(entry);
        }
        Some(roster)
    }
}

fn seq_taken(reason: &str) -> PushOutcome {
    PushOutcome::Rejected {
        permanent: false,
        code: RefusalCode::SeqTaken,
        reason: reason.to_string(),
    }
}

impl SyncServer for MemServer {
    fn roster_since(&self, after_seq: u64) -> Result<Vec<RosterEntry>, TransportError> {
        self.down()?;
        if let Some(over) = &self.mode.borrow().roster_override {
            return Ok(over.clone());
        }
        let limit = self.mode.borrow().roster_limit.unwrap_or(u64::MAX);
        Ok(self
            .inner
            .borrow()
            .roster
            .iter()
            .filter(|e| e.seq > after_seq && e.seq <= limit)
            .cloned()
            .collect())
    }

    fn roster_append(&self, entry: &RosterEntry) -> Result<AppendOutcome, TransportError> {
        self.down()?;
        if let Some(code) = self.mode.borrow().roster_refuse.clone() {
            return Err(TransportError::Refused {
                code: RefusalCode::Roster(code),
                message: "refused".to_string(),
            });
        }
        let mut inner = self.inner.borrow_mut();
        match inner.roster.iter().find(|e| e.seq == entry.seq) {
            Some(existing) if existing.hash() == entry.hash() => Ok(AppendOutcome::AlreadyPresent),
            Some(_) => Ok(AppendOutcome::SeqTaken),
            None => {
                if entry.seq != inner.roster.len() as u64 + 1 {
                    return Err(TransportError::Refused {
                        code: RefusalCode::Roster("seq_gap".to_string()),
                        message: "gap in roster".to_string(),
                    });
                }
                inner.roster.push(entry.clone());
                Ok(AppendOutcome::Appended)
            }
        }
    }

    fn ops_since(
        &self,
        cursor: u64,
        limit: usize,
        device: &DeviceId,
    ) -> Result<OpPage, TransportError> {
        self.down()?;
        let refuse = |code: RefusalCode| TransportError::Refused {
            code,
            message: "refused".to_string(),
        };
        if self.mode.borrow().claim_pull {
            return Err(refuse(RefusalCode::DeviceRevoked));
        }
        let (len, floor, account_floor) = {
            let inner = self.inner.borrow();
            (
                inner.ops.len() as u64,
                inner.checkpoints.get(device).map_or(0, |c| c.server_seq),
                inner
                    .checkpoints
                    .values()
                    .map(|c| c.server_seq)
                    .max()
                    .unwrap_or(0),
            )
        };
        if self.mode.borrow().guard_log {
            if len < account_floor {
                return Err(refuse(RefusalCode::LogBehindCheckpoint));
            }
            if cursor > len {
                return Err(refuse(RefusalCode::CursorAhead));
            }
            let revoked = self
                .roster_view()
                .is_some_and(|r| r.device(device).is_some_and(|d| d.revoked.is_some()));
            if revoked {
                return Err(refuse(RefusalCode::DeviceRevoked));
            }
        }
        let inner = self.inner.borrow();
        let start = usize::try_from(cursor.min(len)).unwrap_or(0);
        let end = (start + limit).min(inner.ops.len());
        let mut ops = inner
            .ops
            .get(start..end)
            .map(|s| s.to_vec())
            .unwrap_or_default();
        if self.mode.borrow().reorder_pages && ops.len() >= 2 {
            ops.swap(0, 1);
        }
        Ok(OpPage {
            ops,
            head_seq: len,
            head_link: inner.link_at(len),
            prev_link: if cursor <= len {
                inner.link_at(cursor)
            } else {
                ZERO_HASH
            },
            more: (end as u64) < len,
            floor,
            account_floor,
        })
    }

    fn ops_push(&self, items: &[PushItem]) -> Result<Vec<PushOutcome>, TransportError> {
        self.down()?;
        if self.mode.borrow().claim_push {
            return Ok(items
                .iter()
                .map(|_| PushOutcome::Rejected {
                    permanent: true,
                    code: RefusalCode::DeviceRevoked,
                    reason: "claimed".to_string(),
                })
                .collect());
        }
        if let Some(op) = self.mode.borrow_mut().race.take() {
            self.inner.borrow_mut().append(op);
        }
        let enforce = self.mode.borrow().enforce_roster;
        let lie = self.mode.borrow().lie_link;
        let roster = if enforce { self.roster_view() } else { None };
        let mut outcomes = Vec::new();
        let mut revoked_seen = false;
        {
            let mut inner = self.inner.borrow_mut();
            for item in items {
                let op = &item.op;
                // Idempotent on the op id, whatever position the retry carries.
                let id = op.compute_id();
                if let Some(at) = inner.ops.iter().position(|s| s.op.compute_id() == id) {
                    let seq = at as u64 + 1;
                    outcomes.push(PushOutcome::Duplicate {
                        server_seq: seq,
                        link: inner.link_at(seq),
                    });
                    continue;
                }
                if enforce {
                    match roster.as_ref().and_then(|r| r.device(&op.device)) {
                        Some(d) if d.revoked.is_some() => {
                            revoked_seen = true;
                            outcomes.push(PushOutcome::Rejected {
                                permanent: true,
                                code: RefusalCode::DeviceRevoked,
                                reason: "device is revoked".to_string(),
                            });
                            continue;
                        }
                        Some(_) => {}
                        None => {
                            outcomes.push(PushOutcome::Rejected {
                                permanent: false,
                                code: RefusalCode::DeviceUnknown,
                                reason: "device is not in the roster".to_string(),
                            });
                            continue;
                        }
                    }
                }
                let head = inner.ops.len() as u64;
                if item.seq != head + 1 || item.prev_link != inner.link_at(head) {
                    outcomes.push(seq_taken("position or predecessor link is not the log's"));
                    continue;
                }
                let seq = inner.append(op.clone());
                let mut link = inner.link_at(seq);
                if lie {
                    if let Some(b) = link.first_mut() {
                        *b ^= 1;
                    }
                }
                outcomes.push(PushOutcome::Accepted {
                    server_seq: seq,
                    link,
                });
            }
        }
        if revoked_seen {
            // The revocation is stored, so the roster is no longer shown stale.
            self.mode.borrow_mut().roster_limit = None;
        }
        if self.mode.borrow().fail_after_apply {
            self.mode.borrow_mut().fail_after_apply = false;
            return Err(TransportError::Unavailable {
                retry_after_ms: None,
            });
        }
        Ok(outcomes)
    }

    fn checkpoint_put(&self, checkpoint: &SignedCheckpoint) -> Result<(), TransportError> {
        self.down()?;
        if let Some(code) = self.mode.borrow().checkpoint_refuse.clone() {
            return Err(TransportError::Refused {
                code: RefusalCode::Checkpoint(code),
                message: "refused".to_string(),
            });
        }
        self.inner
            .borrow_mut()
            .checkpoints
            .insert(checkpoint.device.clone(), checkpoint.clone());
        Ok(())
    }

    fn checkpoints(&self) -> Result<Vec<SignedCheckpoint>, TransportError> {
        self.down()?;
        if let Some(over) = &self.mode.borrow().checkpoint_override {
            return Ok(over.clone());
        }
        Ok(self.inner.borrow().checkpoints.values().cloned().collect())
    }

    fn wraps_put(&self, wraps: &[KeyWrap]) -> Result<(), TransportError> {
        self.down()?;
        self.inner.borrow_mut().wraps.extend(wraps.iter().cloned());
        Ok(())
    }

    fn wraps_for(&self, recipient: &DeviceId) -> Result<Vec<KeyWrap>, TransportError> {
        self.down()?;
        Ok(self
            .inner
            .borrow()
            .wraps
            .iter()
            .filter(|w| w.recipient == *recipient)
            .cloned()
            .collect())
    }
}

// ---- helpers ------------------------------------------------------------------------------------------------

fn sync(client: &mut SyncClient, server: &MemServer, clock: &Clock) -> R<SyncReport> {
    e(client.sync(server, clock.tick()))
}

fn wrong_code(code: &str) -> String {
    let mut chars: Vec<char> = code.chars().collect();
    if let Some(last) = chars.last_mut() {
        *last = if *last == '0' { '1' } else { '0' };
    }
    chars.into_iter().collect()
}

/// The full pairing: request, offer, reveal, code comparison, draft, countersignature, signature, key grant.
fn pair_in(approver: &mut SyncClient, keys: DeviceKeys, config: Config) -> R<SyncClient> {
    let (mut new_side, request) = e(NewDeviceSession::start(&keys, ACCOUNT))?;
    let (mut approver_side, offer) = e(approver.begin_pairing(&request))?;
    let (reveal, new_code) = e(new_side.receive_offer(&offer))?;
    let approver_code = e(approver_side.receive_reveal(&reveal))?;
    if new_code != approver_code {
        return Err("the two screens show different codes".to_string());
    }
    e(approver_side.confirm_code(&new_code))?;
    e(new_side.confirm_code(&approver_code))?;
    let draft = e(approver.draft_enrollment(&approver_side))?;
    let signature = e(new_side.countersign(&keys, &draft))?;
    let entry = e(approver.finish_enrollment(draft, signature))?;
    e(approver.grant_keys(&entry.device))?;
    let root = e(new_side.root())?.clone();
    e(SyncClient::join(ACCOUNT, keys, root, config))
}

struct World {
    server: MemServer,
    clock: Clock,
    a: SyncClient,
    b: SyncClient,
}

fn world() -> R<World> {
    world_with(1000)
}

fn world_with(retention: u64) -> R<World> {
    let server = MemServer::default();
    let clock = Clock(Cell::new(10_000_000));
    let mut a = e(SyncClient::create(ACCOUNT, dkeys(1)?, cfg_with(retention)))?;
    e(a.register_collection(COL, &COL_KEY))?;
    sync(&mut a, &server, &clock)?;
    let mut b = pair_in(&mut a, dkeys(2)?, cfg_with(retention))?;
    sync(&mut a, &server, &clock)?;
    sync(&mut b, &server, &clock)?;
    sync(&mut a, &server, &clock)?;
    Ok(World {
        server,
        clock,
        a,
        b,
    })
}

fn enroll(prev: &Roster, subject: &DeviceKeys, signer: &DeviceKeys) -> RosterEntry {
    let mut entry = RosterEntry {
        account: ACCOUNT.to_string(),
        seq: prev.head_seq() + 1,
        prev_hash: prev.head_hash(),
        action: Action::Enroll,
        device: subject.id().clone(),
        sign_key: subject.sign_public(),
        enc_key: subject.enc_public(),
        signer: signer.id().clone(),
        log_seq: 0,
        log_link: ZERO_HASH,
        pairing: Some(PairingProof {
            nonce_new: [1; 16],
            nonce_approver: [2; 16],
        }),
        signature: Vec::new(),
        subject_signature: Vec::new(),
    };
    entry.sign(signer);
    entry.countersign(subject);
    entry
}

fn revocation(prev: &Roster, target: &DeviceKeys, signer: &DeviceKeys) -> RosterEntry {
    let mut entry = enroll(prev, target, signer);
    entry.action = Action::Revoke;
    entry.pairing = None;
    entry.subject_signature = Vec::new();
    entry.sign(signer);
    entry
}

// ---- proofs -------------------------------------------------------------------------------------------------

/// The worker's `src/v2/codec.ts` builds the same strings. This builds each one by hand from the table in
/// `codec.rs` (independent of the crate's own encoder) and compares: a field order or a length that drifts on this
/// side fails here, and the worker side is the other half of the same table.
fn put_u64(buf: &mut Vec<u8>, v: u64) {
    buf.extend_from_slice(&v.to_be_bytes());
}

fn put_bytes(buf: &mut Vec<u8>, b: &[u8]) {
    put_u64(buf, b.len() as u64);
    buf.extend_from_slice(b);
}

fn put_str(buf: &mut Vec<u8>, s: &str) {
    put_bytes(buf, s.as_bytes());
}

fn sha(buf: &[u8]) -> Hash {
    Sha256::digest(buf).into()
}

fn proof_wire_layout() -> R<()> {
    println!("-- byte layout of every signed and hashed string (against codec.ts)");
    let domains = [
        ("rightkit-vault-sync/op/1", 24),
        ("rightkit-vault-sync/op-id/1", 27),
        ("rightkit-vault-sync/chain/1", 27),
        ("rightkit-vault-sync/roster/1", 28),
        ("rightkit-vault-sync/roster-hash/1", 33),
        ("rightkit-vault-sync/checkpoint/1", 32),
        ("rightkit-vault-sync/device-id/1", 31),
    ];
    for (domain, len) in domains {
        check(
            domain.len() == len,
            &format!("domain {domain} is {len} bytes"),
        )?;
    }

    // chain link
    let (prev, env): (Hash, Hash) = ([3; 32], [4; 32]);
    let mut m = Vec::new();
    put_str(&mut m, "rightkit-vault-sync/chain/1");
    put_bytes(&mut m, &prev);
    put_u64(&mut m, 5);
    put_bytes(&mut m, &env);
    check(
        chain_link(&prev, 5, &env) == sha(&m),
        "chain link = H(domain, prev, seq, envelope hash)",
    )?;
    check(
        m.len() == 8 + 27 + 8 + 32 + 8 + 8 + 32,
        "chain link input is 123 bytes",
    )?;

    // operations
    let ka = dkeys(1)?;
    let put = e(SignedOp::create(
        &ka,
        OpDraft {
            account: ACCOUNT,
            counter: 7,
            collection: COL,
            item: "itm_w",
            parents: vec!["pb".to_string(), "pa".to_string()],
            kind: OpKind::Put,
            key_epoch: 3,
            roster_seq: 2,
            ciphertext: sealed("w"),
        },
    ))?;
    let op_bytes = |op: &SignedOp, kind: u8| {
        let mut m = Vec::new();
        put_str(&mut m, "rightkit-vault-sync/op/1");
        put_str(&mut m, &op.account);
        put_str(&mut m, op.device.as_str());
        put_u64(&mut m, op.counter);
        put_str(&mut m, &op.collection);
        put_str(&mut m, &op.item);
        put_str(&mut m, &op.revision);
        put_u64(&mut m, op.parents.len() as u64);
        for parent in &op.parents {
            put_str(&mut m, parent);
        }
        m.push(kind);
        put_u64(&mut m, op.key_epoch);
        put_u64(&mut m, op.roster_seq);
        put_bytes(&mut m, &op.ciphertext_hash);
        m
    };
    check(
        put.parents == vec!["pa".to_string(), "pb".to_string()],
        "parents are sorted before they are signed",
    )?;
    check(
        put.signing_bytes() == op_bytes(&put, 1),
        "put operation signing bytes",
    )?;
    let tomb = e(SignedOp::create(
        &ka,
        OpDraft {
            account: ACCOUNT,
            counter: 8,
            collection: COL,
            item: "itm_w",
            parents: vec![put.revision.clone()],
            kind: OpKind::Delete,
            key_epoch: 3,
            roster_seq: 2,
            ciphertext: Vec::new(),
        },
    ))?;
    check(
        tomb.signing_bytes() == op_bytes(&tomb, 2),
        "tombstone signing bytes (kind 2, zero hash)",
    )?;
    for op in [&put, &tomb] {
        let mut m = Vec::new();
        put_str(&mut m, "rightkit-vault-sync/op-id/1");
        put_bytes(
            &mut m,
            &op_bytes(op, if op.kind == OpKind::Put { 1 } else { 2 }),
        );
        put_bytes(&mut m, &op.signature);
        check(
            op.envelope_hash() == sha(&m) && op.op_id == hexs(&sha(&m)),
            "envelope hash = op id = H(domain, signing bytes, signature)",
        )?;
    }

    // roster
    let kb = dkeys(2)?;
    let mut r = Roster::new(ACCOUNT, ka.id().clone());
    let boot = RosterEntry::bootstrap(ACCOUNT, &ka);
    e(r.apply(&boot))?;
    let paired = enroll(&r, &kb, &ka);
    for entry in [&boot, &paired] {
        let mut m = Vec::new();
        put_str(&mut m, "rightkit-vault-sync/roster/1");
        put_str(&mut m, &entry.account);
        put_u64(&mut m, entry.seq);
        put_bytes(&mut m, &entry.prev_hash);
        m.push(if entry.action == Action::Enroll { 1 } else { 2 });
        put_str(&mut m, entry.device.as_str());
        put_bytes(&mut m, &entry.sign_key);
        put_bytes(&mut m, &entry.enc_key);
        put_str(&mut m, entry.signer.as_str());
        put_u64(&mut m, entry.log_seq);
        put_bytes(&mut m, &entry.log_link);
        match &entry.pairing {
            None => m.push(0),
            Some(p) => {
                m.push(1);
                put_bytes(&mut m, &p.nonce_new);
                put_bytes(&mut m, &p.nonce_approver);
            }
        }
        check(
            entry.signing_bytes() == m,
            &format!("roster entry {} signing bytes", entry.seq),
        )?;
        let mut h = Vec::new();
        put_str(&mut h, "rightkit-vault-sync/roster-hash/1");
        put_bytes(&mut h, &m);
        put_bytes(&mut h, &entry.signature);
        put_bytes(&mut h, &entry.subject_signature);
        check(
            entry.hash() == sha(&h),
            &format!("roster entry {} hash covers both signatures", entry.seq),
        )?;
    }
    check(
        boot.subject_signature.is_empty()
            && paired.subject_signature.len() == 64
            && paired.signature.len() == 64,
        "a root entry has no countersignature (0 bytes in the hash); an enrolment has 64",
    )?;

    // checkpoint
    let cp = SignedCheckpoint {
        account: ACCOUNT.to_string(),
        device: ka.id().clone(),
        counter: 4,
        server_seq: 9,
        chain_link: [5; 32],
        roster_seq: 2,
        roster_hash: [6; 32],
        heads_digest: [7; 32],
        signature: Vec::new(),
    };
    let mut m = Vec::new();
    put_str(&mut m, "rightkit-vault-sync/checkpoint/1");
    put_str(&mut m, &cp.account);
    put_str(&mut m, cp.device.as_str());
    put_u64(&mut m, cp.counter);
    put_u64(&mut m, cp.server_seq);
    put_bytes(&mut m, &cp.chain_link);
    put_u64(&mut m, cp.roster_seq);
    put_bytes(&mut m, &cp.roster_hash);
    put_bytes(&mut m, &cp.heads_digest);
    check(cp.signing_bytes() == m, "checkpoint signing bytes")?;

    // device id
    let mut m = Vec::new();
    put_str(&mut m, "rightkit-vault-sync/device-id/1");
    put_bytes(&mut m, &ka.sign_public());
    put_bytes(&mut m, &ka.enc_public());
    check(
        ka.id().as_str() == hexs(&sha(&m)[..16]),
        "device id = first 16 bytes of H(domain, sign key, enc key)",
    )?;

    // the JSON of a push entry and of a log page is what the worker reads and writes
    let item = PushItem {
        seq: 3,
        prev_link: [8; 32],
        op: put.clone(),
    };
    let json = serde_json::to_value(&item).map_err(|x| x.to_string())?;
    check(
        json.get("seq").and_then(|v| v.as_u64()) == Some(3)
            && json.get("prev").and_then(|v| v.as_str()) == Some(hexs(&[8; 32]).as_str())
            && json.get("op").is_some()
            && json.as_object().map(|o| o.len()) == Some(3),
        "a push entry is {seq, prev (hex), op}",
    )?;
    let page = serde_json::json!({
        "ops": [], "head_seq": 4, "head_link": hexs(&[1; 32]), "prev_link": hexs(&[2; 32]), "more": false,
        "floor": 3, "account_floor": 4, "some_future_member": true
    });
    let page: OpPage = serde_json::from_value(page).map_err(|x| x.to_string())?;
    check(
        page.floor == 3 && page.account_floor == 4 && page.head_link == [1; 32],
        "a log page reads the worker's members and ignores unknown ones",
    )?;
    let old = serde_json::json!({ "ops": [], "head_seq": 0, "head_link": hexs(&[0; 32]), "prev_link": hexs(&[0; 32]), "more": false });
    let old: OpPage = serde_json::from_value(old).map_err(|x| x.to_string())?;
    check(
        old.floor == 0 && old.account_floor == 0,
        "a page without floors reads them as 0",
    )?;
    Ok(())
}

fn proof_error_tables() -> R<()> {
    println!("-- worker codes, HTTP statuses, base64, push cutting (pure)");
    let table: Vec<(Route, &str, RefusalCode)> = vec![
        (Route::Roster, "seq_taken", RefusalCode::SeqTaken),
        (
            Route::Roster,
            "seq_gap",
            RefusalCode::Roster("seq_gap".to_string()),
        ),
        (
            Route::Roster,
            "roster_full",
            RefusalCode::Roster("roster_full".to_string()),
        ),
        (
            Route::Roster,
            "too_many_devices",
            RefusalCode::Roster("too_many_devices".to_string()),
        ),
        (
            Route::Roster,
            "key_reuse",
            RefusalCode::Roster("key_reuse".to_string()),
        ),
        (
            Route::Roster,
            "log_position_regressed",
            RefusalCode::Roster("log_position_regressed".to_string()),
        ),
        (
            Route::Roster,
            "device_unknown",
            RefusalCode::Roster("device_unknown".to_string()),
        ),
        (
            Route::Roster,
            "bad_signature",
            RefusalCode::Roster("bad_signature".to_string()),
        ),
        (
            Route::Log,
            "log_behind_checkpoint",
            RefusalCode::LogBehindCheckpoint,
        ),
        (Route::Log, "cursor_ahead", RefusalCode::CursorAhead),
        (Route::Log, "device_revoked", RefusalCode::DeviceRevoked),
        (Route::Push, "chain_mismatch", RefusalCode::SeqTaken),
        (Route::Push, "device_revoked", RefusalCode::DeviceRevoked),
        (Route::Push, "device_unknown", RefusalCode::DeviceUnknown),
        (Route::Push, "op_too_large", RefusalCode::OpTooLarge),
        (Route::Push, "quota_exceeded", RefusalCode::QuotaExceeded),
        (Route::Push, "bad_signature", RefusalCode::BadSignature),
        (Route::Push, "invalid_op", RefusalCode::InvalidOp),
        (Route::Push, "op_id_mismatch", RefusalCode::InvalidOp),
        (
            Route::Checkpoint,
            "checkpoint_stale",
            RefusalCode::Checkpoint("checkpoint_stale".to_string()),
        ),
        (
            Route::Checkpoint,
            "checkpoint_chain_mismatch",
            RefusalCode::Checkpoint("checkpoint_chain_mismatch".to_string()),
        ),
        (
            Route::Checkpoint,
            "device_revoked",
            RefusalCode::DeviceRevoked,
        ),
        (
            Route::Checkpoint,
            "bad_signature",
            RefusalCode::BadSignature,
        ),
        (
            Route::Wraps,
            "zone_missing",
            RefusalCode::Other("zone_missing".to_string()),
        ),
    ];
    let mut wrong = Vec::new();
    for (route, code, want) in &table {
        if refusal_from_worker(*route, code) != *want {
            wrong.push(format!("{route:?} {code}"));
        }
    }
    check(
        wrong.is_empty(),
        &format!(
            "every worker code maps to its refusal ({} codes){}",
            table.len(),
            wrong.join(", ")
        ),
    )?;

    let body = |code: &str, message: &str| {
        format!(r#"{{"error":{{"code":"{code}","message":"{message}"}}}}"#).into_bytes()
    };
    check(
        matches!(
            error_for_status(Route::Roster, 409, &body("seq_taken", "m"), None),
            TransportError::Refused {
                code: RefusalCode::SeqTaken,
                ..
            }
        ) && matches!(
            error_for_status(Route::Log, 409, &body("log_behind_checkpoint", "m"), None),
            TransportError::Refused {
                code: RefusalCode::LogBehindCheckpoint,
                ..
            }
        ) && matches!(
            error_for_status(Route::Roster, 422, &body("roster_full", "m"), None),
            TransportError::Refused {
                code: RefusalCode::Roster(_),
                ..
            }
        ) && matches!(
            error_for_status(Route::Wraps, 404, &body("zone_missing", "m"), None),
            TransportError::Refused {
                code: RefusalCode::Other(_),
                ..
            }
        ),
        "409, 410, 422 and 404 carry the worker's code",
    )?;
    check(
        error_for_status(
            Route::Log,
            429,
            &body("rate_limited", "m"),
            Some(core::time::Duration::from_secs(3)),
        ) == TransportError::Unavailable {
            retry_after_ms: Some(3000),
        } && error_for_status(Route::Log, 503, b"", None)
            == TransportError::Unavailable {
                retry_after_ms: None,
            }
            && error_for_status(Route::Push, 502, b"<html>", None)
                == TransportError::Unavailable {
                    retry_after_ms: None,
                },
        "429 keeps Retry-After; 5xx is unavailable, whatever the body",
    )?;
    check(
        matches!(
            error_for_status(Route::Log, 401, &body("invalid_token", "m"), None),
            TransportError::Refused {
                code: RefusalCode::Auth(401),
                ..
            }
        ) && matches!(
            error_for_status(Route::Log, 403, &body("app_not_allowed", "m"), None),
            TransportError::Refused {
                code: RefusalCode::Auth(403),
                ..
            }
        ) && matches!(
            error_for_status(Route::Log, 400, &body("bad_cursor", "m"), None),
            TransportError::Rejected(_)
        ),
        "401 and 403 are auth refusals; 400 is a plain rejection",
    )?;
    // 1000 repeats of x, a BEL control character (JSON-escaped), y.
    let long = "x\\u0007y".repeat(1000);
    match error_for_status(Route::Roster, 422, &body("seq_gap", &long), None) {
        TransportError::Refused { message, .. } => check(
            message.chars().count() == 200 && !message.chars().any(|c| c.is_control()),
            "the server's text is cut to 200 characters and cleaned of control characters",
        )?,
        other => return Err(format!("FAILED a 422 was {other:?}")),
    }
    check(
        matches!(
            error_for_status(Route::Roster, 422, b"not json", None),
            TransportError::Refused { .. }
        ),
        "a body that is not the worker's JSON still gives a refusal, with an empty code",
    )?;

    let vectors = [
        ("", ""),
        ("f", "Zg=="),
        ("fo", "Zm8="),
        ("foo", "Zm9v"),
        ("foob", "Zm9vYg=="),
        ("fooba", "Zm9vYmE="),
        ("foobar", "Zm9vYmFy"),
    ];
    let mut ok = true;
    for (plain, enc) in vectors {
        ok &= base64_encode(plain.as_bytes()) == enc
            && base64_decode(enc).as_deref() == Some(plain.as_bytes());
    }
    check(ok, "base64 matches the RFC 4648 vectors both ways")?;
    check(
        ["Zg=", "Z===", "Zg==Zg==", "Zm9v ", "Zm9*", "Zm9"]
            .iter()
            .all(|bad| base64_decode(bad).is_none()),
        "base64 refuses short, misplaced and foreign characters",
    )?;

    let k = dkeys(1)?;
    let op_of = |size: usize, n: u64| {
        e(SignedOp::create(
            &k,
            OpDraft {
                account: ACCOUNT,
                counter: n,
                collection: COL,
                item: "itm_c",
                parents: vec![],
                kind: OpKind::Put,
                key_epoch: 1,
                roster_seq: 1,
                ciphertext: vec![n as u8; size],
            },
        ))
    };
    let item = |op: SignedOp, n: u64| PushItem {
        seq: n,
        prev_link: ZERO_HASH,
        op,
    };
    let mut big = Vec::new();
    for n in 1..=8u64 {
        big.push(item(op_of(300 * 1024, n)?, n));
    }
    check(
        push_chunks(&big, 40, 2 * 1024 * 1024) == vec![6, 8],
        "a push over 2 MiB of ciphertext is cut before the byte limit",
    )?;
    let mut small = Vec::new();
    for n in 1..=7u64 {
        small.push(item(op_of(10, n)?, n));
    }
    check(
        push_chunks(&small, 3, 2 * 1024 * 1024) == vec![3, 6, 7],
        "a push over the operation limit is cut at it",
    )?;
    check(
        push_chunks(&[], 3, 10).is_empty(),
        "an empty push is no request",
    )?;
    Ok(())
}

/// W3-01 at the verifier: every way a roster entry can be wrong.
fn proof_roster() -> R<()> {
    println!("-- roster verifier");
    let (ka, kb, kc, kd) = (dkeys(1)?, dkeys(2)?, dkeys(3)?, dkeys(4)?);
    let mut r = Roster::new(ACCOUNT, ka.id().clone());
    e(r.apply(&RosterEntry::bootstrap(ACCOUNT, &ka)))?;
    let eb = enroll(&r, &kb, &ka);
    e(r.apply(&eb))?;
    check(
        r.head_seq() == 2 && r.is_active(kb.id()),
        "bootstrap and a paired enrollment are accepted",
    )?;

    refused(r.apply(&eb), Error::RosterReplay, "replayed entry")?;
    let r1 = e(r.at(1))?;
    refused(
        r.apply(&enroll(&r1, &kc, &ka)),
        Error::RosterFork,
        "fork: a second, different entry at an applied sequence",
    )?;
    let mut ahead = r.clone();
    e(ahead.apply(&enroll(&r, &kc, &ka)))?;
    refused(
        r.apply(&enroll(&ahead, &kd, &ka)),
        Error::RosterReordered,
        "reordered: an entry that skips a sequence",
    )?;
    let mut broken = enroll(&r, &kc, &ka);
    broken.prev_hash = [9; 32];
    broken.sign(&ka);
    broken.countersign(&kc);
    refused(
        r.apply(&broken),
        Error::BrokenChain,
        "entry that does not chain to the head",
    )?;
    refused(
        r.apply(&enroll(&r, &kc, &kd)),
        Error::UnknownSigner,
        "entry signed by a device that was never enrolled",
    )?;
    let mut no_pop = enroll(&r, &kc, &ka);
    no_pop.subject_signature.clear();
    refused(
        r.apply(&no_pop),
        Error::BadSignature,
        "enrollment without the new device's own signature",
    )?;
    let mut no_pairing = enroll(&r, &kc, &ka);
    no_pairing.pairing = None;
    no_pairing.sign(&ka);
    no_pairing.countersign(&kc);
    refused(
        r.apply(&no_pairing),
        Error::BadEntry("an enrollment needs a pairing transcript"),
        "enrollment without a pairing transcript",
    )?;
    let mut tampered = enroll(&r, &kc, &ka);
    tampered.log_seq = 5;
    refused(
        r.apply(&tampered),
        Error::BadSignature,
        "entry altered after signing",
    )?;
    let reuse = e(DeviceKeys::from_seeds(
        &[50; 32],
        &[2u8.wrapping_add(100); 32],
    ))?;
    refused(
        r.apply(&enroll(&r, &reuse, &ka)),
        Error::KeyReuse,
        "new device that reuses another device's encryption key",
    )?;
    let mut fresh = Roster::new(ACCOUNT, ka.id().clone());
    refused(
        fresh.apply(&RosterEntry::bootstrap(ACCOUNT, &kd)),
        Error::UntrustedRoot,
        "first entry for a device that is not the pinned root",
    )?;
    refused(
        fresh.apply(&RosterEntry::bootstrap("acct_other0000000001", &ka)),
        Error::WrongAccount,
        "entry for another account",
    )?;

    let mut far = enroll(&r, &kc, &ka);
    far.log_seq = 5;
    far.log_link = [3; 32];
    far.sign(&ka);
    far.countersign(&kc);
    let mut r_log = r.clone();
    e(r_log.apply(&far))?;
    let mut regress = enroll(&r_log, &kd, &ka);
    regress.log_seq = 3;
    regress.log_link = [4; 32];
    regress.sign(&ka);
    regress.countersign(&kd);
    refused(
        r_log.apply(&regress),
        Error::LogPositionRegressed,
        "entry whose log position moves backwards",
    )?;

    e(r.apply(&revocation(&r, &kb, &ka)))?;
    check(
        !r.is_active(kb.id()) && r.is_active(ka.id()),
        "signed revocation takes effect",
    )?;
    refused(
        r.apply(&enroll(&r, &kc, &kb)),
        Error::RevokedSigner,
        "entry signed by a device after its revocation",
    )?;
    refused(
        r.apply(&enroll(&r, &kb, &ka)),
        Error::DuplicateDevice,
        "re-enrolling a revoked device with the same keys",
    )?;
    refused(
        r.apply(&revocation(&r, &kb, &ka)),
        Error::AlreadyRevoked,
        "revoking twice",
    )?;
    refused(
        r.apply(&revocation(&r, &ka, &ka)),
        Error::LastDevice,
        "revoking the last active device",
    )?;
    check(
        r.author_fault(kb.id(), 1) == Some(rightkit_vault_sync::AuthorFault::AfterRevocation)
            && r.author_fault(ka.id(), 1).is_none()
            && r.author_fault(kd.id(), 1) == Some(rightkit_vault_sync::AuthorFault::Unknown),
        "author windows: revoked and unknown devices may not write",
    )?;
    Ok(())
}

fn proof_pairing() -> R<()> {
    println!("-- pairing");
    let a = e(SyncClient::create(ACCOUNT, dkeys(1)?, cfg()))?;
    let kn = dkeys(2)?;
    let (mut new_side, request) = e(NewDeviceSession::start(&kn, ACCOUNT))?;
    let (mut approver_side, offer) = e(a.begin_pairing(&request))?;
    let (reveal, new_code) = e(new_side.receive_offer(&offer))?;
    refused(
        approver_side.receive_reveal(&PairingReveal {
            nonce_new: [0xEE; 16],
        }),
        Error::Pairing("the reveal does not match the commitment"),
        "reveal that does not open the commitment",
    )?;
    let approver_code = e(approver_side.receive_reveal(&reveal))?;
    check(
        new_code == approver_code,
        "both screens show the same six-digit code",
    )?;
    refused(
        approver_side.proof(),
        Error::Pairing("the codes have not been confirmed"),
        "no proof before the code is confirmed",
    )?;
    refused(
        new_side.root().map(|r| r.clone()),
        Error::Pairing("the codes have not been confirmed"),
        "the trust anchor is withheld until the code is confirmed",
    )?;
    let wrong = wrong_code(&approver_code);
    for _ in 0..3 {
        let _ = approver_side.confirm_code(&wrong);
    }
    refused(
        approver_side.confirm_code(&approver_code),
        Error::Pairing("too many wrong codes: start again"),
        "three wrong codes burn the session, even for the right code",
    )?;

    // A relay that swaps the new device's keys for its own cannot make the commitment open.
    let kz = dkeys(60)?;
    let (_z_side, request_z) = e(NewDeviceSession::start(&kz, ACCOUNT))?;
    let (mut approver_z, offer_z) = e(a.begin_pairing(&request_z))?;
    let kr = dkeys(61)?;
    let (mut real_new, _) = e(NewDeviceSession::start(&kr, ACCOUNT))?;
    let (reveal_real, _) = e(real_new.receive_offer(&offer_z))?;
    check(
        approver_z.receive_reveal(&reveal_real).is_err(),
        "key substitution by the relay fails at the reveal",
    )?;

    // A draft for another device is not countersigned.
    let (mut good_new, good_request) = e(NewDeviceSession::start(&dkeys(3)?, ACCOUNT))?;
    let (mut good_approver, good_offer) = e(a.begin_pairing(&good_request))?;
    let (good_reveal, code) = e(good_new.receive_offer(&good_offer))?;
    e(good_approver.receive_reveal(&good_reveal))?;
    e(good_approver.confirm_code(&code))?;
    e(good_new.confirm_code(&code))?;
    let mut draft = e(a.draft_enrollment(&good_approver))?;
    let k3 = dkeys(3)?;
    draft.device = dkeys(5)?.id().clone();
    refused(
        good_new.countersign(&k3, &draft),
        Error::Pairing("the draft is not this pairing"),
        "a draft naming another device is not countersigned",
    )?;
    Ok(())
}

fn proof_roster_via_server() -> R<()> {
    println!("-- roster through a hostile server");
    let mut w = world()?;
    let head = w.a.confirmed_roster().head_seq();
    let (ka, kc, kd, ke) = (dkeys(1)?, dkeys(3)?, dkeys(4)?, dkeys(9)?);
    let at1 = e(w.a.roster().at(1))?;
    let at2 = w.a.roster().clone();

    w.server
        .configure(|m| m.roster_override = Some(vec![enroll(&at1, &kc, &ka)]));
    refused(
        w.a.sync(&w.server, w.clock.tick()),
        Error::RosterFork,
        "server shows a different entry at an applied sequence",
    )?;
    w.server
        .configure(|m| m.roster_override = w.a.roster().entry(2).cloned().map(|x| vec![x]));
    refused(
        w.a.sync(&w.server, w.clock.tick()),
        Error::RosterReplay,
        "server replays an applied entry",
    )?;
    let mut ahead = at2.clone();
    e(ahead.apply(&enroll(&at2, &kc, &ka)))?;
    w.server
        .configure(|m| m.roster_override = Some(vec![enroll(&ahead, &kd, &ka)]));
    refused(
        w.a.sync(&w.server, w.clock.tick()),
        Error::RosterReordered,
        "server skips a roster sequence",
    )?;
    w.server
        .configure(|m| m.roster_override = Some(vec![enroll(&at2, &ke, &ke)]));
    refused(
        w.a.sync(&w.server, w.clock.tick()),
        Error::UnknownSigner,
        "server injects an entry signed by an unknown device",
    )?;
    w.server.configure(|m| m.roster_override = None);
    check(
        w.a.confirmed_roster().head_seq() == head,
        "none of those refusals changed the roster",
    )?;
    e(sync_ok(&mut w.a, &w.server, &w.clock))?;

    // A fresh device pinned to the wrong root does not accept the server's first entry.
    let mut x = e(SyncClient::join(ACCOUNT, dkeys(7)?, ke.id().clone(), cfg()))?;
    refused(
        x.sync(&w.server, w.clock.tick()),
        Error::UntrustedRoot,
        "a device does not trust whatever first entry the server shows",
    )?;
    Ok(())
}

fn sync_ok(c: &mut SyncClient, s: &MemServer, clock: &Clock) -> Result<SyncReport, Error> {
    c.sync(s, clock.tick())
}

fn proof_contention() -> R<()> {
    println!("-- two devices change the roster at once");
    let mut w = world()?;
    let c = pair_in(&mut w.a, dkeys(3)?, cfg())?;
    let d = pair_in(&mut w.b, dkeys(4)?, cfg())?;
    sync(&mut w.a, &w.server, &w.clock)?;
    let report = sync(&mut w.b, &w.server, &w.clock)?;
    check(
        report.roster_contention,
        "the loser of a roster race is told to redo it",
    )?;
    check(
        w.b.roster().device(c.id()).is_some() && w.b.roster().device(d.id()).is_none(),
        "the losing entry is dropped; the winner's entry is adopted",
    )?;
    Ok(())
}

fn proof_roster_refusal() -> R<()> {
    println!("-- a coded roster refusal (422)");
    let mut w = world()?;
    e(w.a.revoke(w.b.id()))?;
    check(
        w.a.pending_roster_entries().len() == 1 && !w.a.roster().is_active(w.b.id()),
        "a revocation is pending locally",
    )?;
    w.server
        .configure(|m| m.roster_refuse = Some("too_many_devices".to_string()));
    let report = sync(&mut w.a, &w.server, &w.clock)?;
    check(
        report.roster_refused == vec![(3, "too_many_devices".to_string())],
        "the refused entry and its code are reported",
    )?;
    check(
        w.a.pending_roster_entries().is_empty()
            && w.a.roster().is_active(w.b.id())
            && w.server.snapshot().roster.len() == 2,
        "the entry is dropped, not retried forever; the verified roster is untouched",
    )?;
    Ok(())
}

fn proof_sync_basic() -> R<()> {
    println!("-- sync, paging, checkpoints");
    let mut w = world()?;
    for i in 0..5 {
        e(w.a.put(COL, &format!("itm_{i}"), sealed(&format!("a{i}"))))?;
    }
    check(w.a.pending_ops().len() == 5, "writes queue offline")?;
    sync(&mut w.a, &w.server, &w.clock)?;
    let report = sync(&mut w.b, &w.server, &w.clock)?;
    check(
        report.pulled_ops == 5 && w.b.items().len() == 5,
        "another device pulls five operations over two pages",
    )?;
    check(
        w.b.item(COL, "itm_3")
            .is_some_and(|v| v.heads.len() == 1 && v.heads[0].ciphertext == sealed("a3")),
        "fast-forward: one head, the ciphertext as written",
    )?;
    check(
        w.a.pending_ops().is_empty(),
        "the queue drains once the log returns the operations",
    )?;
    check(
        w.b.pinned_seq() == 5,
        "a verified checkpoint from another device is pinned",
    )?;
    check(
        w.b.key_book().current_epoch(COL) == Some(1),
        "the collection key arrived as a signed wrap",
    )?;

    let wire = serde_json::to_vec(&w.server.snapshot().ops).map_err(|x| x.to_string())?;
    let back: Vec<ServerOp> = serde_json::from_slice(&wire).map_err(|x| x.to_string())?;
    check(
        back == w.server.snapshot().ops,
        "operations round-trip through the JSON wire form",
    )?;
    let entries = w.server.snapshot().roster;
    let wire = serde_json::to_vec(&entries).map_err(|x| x.to_string())?;
    let back: Vec<RosterEntry> = serde_json::from_slice(&wire).map_err(|x| x.to_string())?;
    check(
        back == entries,
        "roster entries round-trip through the JSON wire form",
    )?;
    Ok(())
}

fn proof_push_conflict() -> R<()> {
    println!("-- push conflict: refetch and retry");
    let mut w = world()?;
    e(w.b.put(COL, "itm_b1", sealed("b1")))?;
    // Another device appends between this device's pull and its push.
    let racer = e(SignedOp::create(
        &dkeys(1)?,
        OpDraft {
            account: ACCOUNT,
            counter: 700,
            collection: COL,
            item: "itm_race",
            parents: vec![],
            kind: OpKind::Put,
            key_epoch: 1,
            roster_seq: 2,
            ciphertext: sealed("race"),
        },
    ))?;
    w.server.configure(|m| m.race = Some(racer.clone()));
    let report = sync(&mut w.b, &w.server, &w.clock)?;
    check(
        report.push_conflicts == 1,
        "the first push is refused (seq_taken) and counted",
    )?;
    check(
        w.b.pending_ops().is_empty() && w.server.ops_len() == 2 && report.pushed_ops == 1,
        "the same pass pulled, re-chained and pushed again: both operations are in the log",
    )?;
    let log = w.server.snapshot();
    check(
        log.ops.first().is_some_and(|s| s.op.op_id == racer.op_id)
            && log.ops.get(1).is_some_and(|s| s.op.item == "itm_b1"),
        "the racer holds position 1 and this device's write position 2",
    )?;
    sync(&mut w.a, &w.server, &w.clock)?;
    check(
        w.a.item(COL, "itm_b1").is_some()
            && w.a.item(COL, "itm_race").is_some()
            && w.b.item(COL, "itm_race").is_some(),
        "both devices see both writes",
    )?;

    // A repeat of an operation answers with its original position and link, whatever the retry carries.
    let (len, _) = w.server.head();
    let again = PushItem {
        seq: len + 7,
        prev_link: [9; 32],
        op: racer.clone(),
    };
    let first_link = w
        .server
        .snapshot()
        .links
        .first()
        .copied()
        .unwrap_or(ZERO_HASH);
    match w.server.ops_push(std::slice::from_ref(&again)) {
        Ok(out) => check(
            out == vec![PushOutcome::Duplicate {
                server_seq: 1,
                link: first_link,
            }] && w.server.ops_len() == 2,
            "a retried operation is a duplicate at its original position and link",
        )?,
        Err(x) => return Err(format!("FAILED duplicate push: {x}")),
    }

    // A server that appends where asked but answers another link is a fork.
    let mut w = world()?;
    e(w.a.put(COL, "itm_l1", sealed("l1")))?;
    w.server.configure(|m| m.lie_link = true);
    refused(
        w.a.sync(&w.server, w.clock.tick()),
        Error::Fork,
        "an accepted answer with another chain link than this device computed",
    )?;
    w.server.configure(|m| m.lie_link = false);
    let report = sync(&mut w.a, &w.server, &w.clock)?;
    check(
        report.confirmed_own == 1 && w.a.pending_ops().is_empty(),
        "an honest server confirms the write by id afterwards",
    )?;
    Ok(())
}

fn proof_behind_checkpoint() -> R<()> {
    println!("-- log behind a checkpoint, lost checkpoints, checkpoint refusals");
    let mut w = world()?;
    e(w.a.put(COL, "itm_r1", sealed("r1")))?;
    e(w.a.put(COL, "itm_r2", sealed("r2")))?;
    sync(&mut w.a, &w.server, &w.clock)?;
    sync(&mut w.b, &w.server, &w.clock)?;
    let s_old = w.server.snapshot();
    e(w.a.put(COL, "itm_r3", sealed("r3")))?;
    sync(&mut w.a, &w.server, &w.clock)?;
    sync(&mut w.b, &w.server, &w.clock)?;
    let s_new = w.server.snapshot();
    check(
        w.b.applied_seq() == 3 && w.b.pinned_seq() == 3,
        "both devices are at sequence 3 and have pinned it",
    )?;

    // The log is restored from a backup but the checkpoints are not: the worker refuses to serve it.
    let mut cut = s_old.clone();
    cut.checkpoints = s_new.checkpoints.clone();
    w.server.restore(cut);
    w.server.configure(|m| m.guard_log = true);
    check(
        matches!(
            w.server.ops_since(0, 3, w.a.id()),
            Err(TransportError::Refused {
                code: RefusalCode::LogBehindCheckpoint,
                ..
            })
        ),
        "the server refuses with log_behind_checkpoint",
    )?;
    refused(
        w.b.sync(&w.server, w.clock.tick()),
        Error::Rollback,
        "the client treats that refusal as a rollback and does not retry it blindly",
    )?;
    check(
        w.b.applied_seq() == 3 && w.b.item(COL, "itm_r3").is_some(),
        "the refused pass changed nothing",
    )?;
    w.server.restore(s_new.clone());
    check(
        matches!(
            w.server.ops_since(9, 3, w.a.id()),
            Err(TransportError::Refused {
                code: RefusalCode::CursorAhead,
                ..
            })
        ),
        "a cursor beyond the head is refused (cursor_ahead)",
    )?;

    // A server that says nothing, has the whole log, but has lost the checkpoint this device published: the floor
    // it reports for the device is below what the device did.
    w.server.configure(|m| m.guard_log = false);
    let mut lost = s_new.clone();
    lost.checkpoints = s_old.checkpoints.clone();
    w.server.restore(lost);
    refused(
        w.b.sync(&w.server, w.clock.tick()),
        Error::Rollback,
        "the floor the server reports is below the checkpoint this device published",
    )?;
    w.server.restore(s_new);
    sync(&mut w.b, &w.server, &w.clock)?;
    check(w.b.applied_seq() == 3, "an honest server is accepted again")?;

    // Checkpoint refusals: what the server says about its own chain is never believed into relaxing a check.
    e(w.a.put(COL, "itm_r4", sealed("r4")))?;
    w.server
        .configure(|m| m.checkpoint_refuse = Some("checkpoint_chain_mismatch".to_string()));
    refused(
        w.a.sync(&w.server, w.clock.tick()),
        Error::Fork,
        "checkpoint_chain_mismatch is a fork",
    )?;
    w.server
        .configure(|m| m.checkpoint_refuse = Some("checkpoint_ahead_of_log".to_string()));
    refused(
        w.a.sync(&w.server, w.clock.tick()),
        Error::Rollback,
        "checkpoint_ahead_of_log is a rollback",
    )?;
    w.server
        .configure(|m| m.checkpoint_refuse = Some("checkpoint_stale".to_string()));
    match w.a.sync(&w.server, w.clock.tick()) {
        Err(Error::Transport(TransportError::Refused {
            code: RefusalCode::Checkpoint(c),
            ..
        })) => check(
            c == "checkpoint_stale",
            "checkpoint_stale stays a typed refusal for the host",
        )?,
        other => return Err(format!("FAILED checkpoint_stale: {:?}", other.map(|_| ()))),
    }
    w.server.configure(|m| m.checkpoint_refuse = None);
    sync(&mut w.a, &w.server, &w.clock)?;
    Ok(())
}

fn proof_revoked_refusal() -> R<()> {
    println!("-- revoked device: refusals are checked against the signed roster");
    // A server that claims a device is revoked cannot make it drop its queue or wipe.
    let mut w = world()?;
    e(w.b.put(COL, "itm_b1", sealed("b1")))?;
    w.server.configure(|m| m.claim_pull = true);
    refused(
        w.b.sync(&w.server, w.clock.tick()),
        Error::ServerContradictsRoster,
        "a revoked claim on the pull, with a roster that does not revoke the device",
    )?;
    w.server.configure(|m| {
        m.claim_pull = false;
        m.claim_push = true;
    });
    refused(
        w.b.sync(&w.server, w.clock.tick()),
        Error::ServerContradictsRoster,
        "a revoked rejection on the push, with a roster that does not revoke the device",
    )?;
    check(
        w.b.is_member() && w.b.pending_ops().len() == 1,
        "nothing was dropped and nothing was wiped",
    )?;
    w.server.configure(|m| m.claim_push = false);
    let report = sync(&mut w.b, &w.server, &w.clock)?;
    check(
        report.pushed_ops == 1 && w.b.pending_ops().is_empty(),
        "the write goes out once the server stops claiming",
    )?;

    // A real revocation the device has not read yet: the refusal makes it re-read the roster, which ends the pass.
    let mut w = world()?;
    e(w.b.put(COL, "itm_late", sealed("late")))?;
    e(w.a.revoke(w.b.id()))?;
    sync(&mut w.a, &w.server, &w.clock)?;
    check(
        w.server.snapshot().roster.len() == 3,
        "the revocation is in the server's roster",
    )?;
    w.server.configure(|m| {
        m.enforce_roster = true;
        m.roster_limit = Some(2);
    });
    let before = w.server.ops_len();
    refused(
        w.b.sync(&w.server, w.clock.tick()),
        Error::SelfRevoked,
        "the server refuses the revoked device's push; its re-read of the roster confirms the revocation",
    )?;
    check(
        w.server.ops_len() == before && w.b.pending_ops().len() == 1,
        "nothing was appended and the unsent write was not silently dropped",
    )?;
    check(
        !w.b.is_member(),
        "the device is no longer a member of its verified roster",
    )?;

    // The same through the pull: a guarded server refuses a revoked device's pull.
    let mut w = world()?;
    e(w.a.revoke(w.b.id()))?;
    sync(&mut w.a, &w.server, &w.clock)?;
    w.server.configure(|m| {
        m.guard_log = true;
        m.roster_limit = Some(2);
    });
    check(
        matches!(
            w.server.ops_since(0, 3, w.b.id()),
            Err(TransportError::Refused {
                code: RefusalCode::DeviceRevoked,
                ..
            })
        ),
        "a guarded server refuses a revoked device's pull (device_revoked)",
    )?;
    w.server.configure(|m| m.roster_limit = None);
    refused(
        w.b.sync(&w.server, w.clock.tick()),
        Error::SelfRevoked,
        "the revoked device learns it from the roster",
    )?;
    Ok(())
}

fn proof_concurrent() -> R<()> {
    println!("-- concurrent edits");
    let mut w = world()?;
    e(w.a.put(COL, "itm_1", sealed("v0")))?;
    sync(&mut w.a, &w.server, &w.clock)?;
    sync(&mut w.b, &w.server, &w.clock)?;
    e(w.a.put(COL, "itm_1", sealed("a-edit")))?;
    e(w.b.put(COL, "itm_1", sealed("b-edit")))?;
    sync(&mut w.a, &w.server, &w.clock)?;
    sync(&mut w.b, &w.server, &w.clock)?;
    sync(&mut w.a, &w.server, &w.clock)?;
    let heads = |c: &SyncClient| -> Vec<String> {
        c.item(COL, "itm_1")
            .map(|v| v.heads.iter().map(|h| h.revision.clone()).collect())
            .unwrap_or_default()
    };
    check(
        w.a.conflicts().len() == 1 && w.b.conflicts().len() == 1 && heads(&w.a).len() == 2,
        "two devices editing one item offline yields two conflict heads",
    )?;
    check(
        heads(&w.a) == heads(&w.b),
        "both devices hold the same two heads",
    )?;
    let texts: Vec<Vec<u8>> =
        w.a.item(COL, "itm_1")
            .map(|v| v.heads.iter().map(|h| h.ciphertext.clone()).collect())
            .unwrap_or_default();
    check(
        texts.contains(&sealed("a-edit")) && texts.contains(&sealed("b-edit")),
        "both revisions are kept; neither won",
    )?;
    refused(
        w.a.put(COL, "itm_1", sealed("x")),
        Error::ItemConflict,
        "a plain edit does not silently pick a side",
    )?;
    let report = sync(&mut w.a, &w.server, &w.clock)?;
    check(
        report.conflicts == vec![(COL.to_string(), "itm_1".to_string())],
        "the conflict is surfaced in the sync report",
    )?;
    e(w.a.resolve(COL, "itm_1", Some(sealed("merged"))))?;
    sync(&mut w.a, &w.server, &w.clock)?;
    sync(&mut w.b, &w.server, &w.clock)?;
    check(
        w.b.conflicts().is_empty()
            && w.b
                .item(COL, "itm_1")
                .is_some_and(|v| v.heads[0].ciphertext == sealed("merged")),
        "an explicit resolution names both heads and converges both devices",
    )?;

    e(w.a.put(COL, "itm_2", sealed("v0")))?;
    sync(&mut w.a, &w.server, &w.clock)?;
    sync(&mut w.b, &w.server, &w.clock)?;
    e(w.a.delete(COL, "itm_2"))?;
    e(w.b.put(COL, "itm_2", sealed("edited")))?;
    sync(&mut w.a, &w.server, &w.clock)?;
    sync(&mut w.b, &w.server, &w.clock)?;
    sync(&mut w.a, &w.server, &w.clock)?;
    check(
        w.a.item(COL, "itm_2")
            .is_some_and(|v| v.is_conflict() && !v.is_deleted())
            && w.b.item(COL, "itm_2").is_some_and(|v| v.is_conflict()),
        "a delete against an edit is a conflict the user decides, not a silent delete",
    )?;
    Ok(())
}

fn proof_tombstones() -> R<()> {
    println!("-- tombstones, replay, resurrection, collection");
    // Retention of four operations: a tombstone is kept until the log has grown that far past it.
    let mut w = world_with(4)?;
    e(w.a.put(COL, "itm_t1", sealed("t1")))?;
    e(w.a.put(COL, "itm_t2", sealed("t2")))?;
    sync(&mut w.a, &w.server, &w.clock)?;
    sync(&mut w.b, &w.server, &w.clock)?;
    e(w.a.delete(COL, "itm_t1"))?;
    sync(&mut w.a, &w.server, &w.clock)?;
    sync(&mut w.b, &w.server, &w.clock)?;
    check(
        w.b.item(COL, "itm_t1").is_some_and(|v| v.is_deleted()),
        "a tombstone propagates to the other device",
    )?;
    check(
        w.b.item(COL, "itm_t2").is_some_and(|v| !v.is_deleted()),
        "other items are untouched",
    )?;
    refused(
        w.b.put(COL, "itm_t1", sealed("again")),
        Error::ItemTombstoned,
        "a write to a deleted item",
    )?;

    w.server.replay(0)?;
    let report = sync(&mut w.b, &w.server, &w.clock)?;
    check(
        report.duplicates == 1,
        "a replayed operation is dropped by its id",
    )?;
    check(
        w.b.item(COL, "itm_t1").is_some_and(|v| v.is_deleted()),
        "the replay did not resurrect the item",
    )?;

    let tomb =
        w.b.item(COL, "itm_t1")
            .and_then(|v| v.heads.first().map(|h| h.revision.clone()))
            .ok_or("no tombstone")?;
    let zombie = e(SignedOp::create(
        &dkeys(2)?,
        OpDraft {
            account: ACCOUNT,
            counter: 5000,
            collection: COL,
            item: "itm_t1",
            parents: vec![tomb.clone()],
            kind: OpKind::Put,
            key_epoch: 1,
            roster_seq: 2,
            ciphertext: sealed("zombie"),
        },
    ))?;
    w.server.inject(zombie.clone());
    sync(&mut w.a, &w.server, &w.clock)?;
    check(
        w.a.refused()
            .iter()
            .any(|(id, r)| *id == zombie.op_id && *r == Refusal::Resurrection)
            && w.a.item(COL, "itm_t1").is_some_and(|v| v.is_deleted()),
        "a signed put on a tombstone is refused as a resurrection",
    )?;

    sync(&mut w.b, &w.server, &w.clock)?;
    check(
        w.a.item(COL, "itm_t1").is_some() && w.b.item(COL, "itm_t1").is_some(),
        "inside the retention window the tombstone is kept even though both devices acknowledged it",
    )?;
    for i in 0..3 {
        e(w.a.put(COL, &format!("itm_f{i}"), sealed("filler")))?;
    }
    sync(&mut w.a, &w.server, &w.clock)?;
    sync(&mut w.b, &w.server, &w.clock)?;
    let report_a = sync(&mut w.a, &w.server, &w.clock)?;
    sync(&mut w.b, &w.server, &w.clock)?;
    check(
        report_a.purged_items >= 1 || w.a.item(COL, "itm_t1").is_none(),
        "a tombstone every active device acknowledged, past retention, is collected",
    )?;
    check(
        w.a.item(COL, "itm_t1").is_none() && w.b.item(COL, "itm_t1").is_none(),
        "collected from both devices",
    )?;
    check(
        w.a.item(COL, "itm_t2").is_some(),
        "live items survive collection",
    )?;

    w.server.replay(0)?;
    let report = sync(&mut w.a, &w.server, &w.clock)?;
    check(
        report.duplicates >= 1 && w.a.item(COL, "itm_t1").is_none(),
        "a replay after collection is still dropped",
    )?;
    let late = e(SignedOp::create(
        &dkeys(2)?,
        OpDraft {
            account: ACCOUNT,
            counter: 5001,
            collection: COL,
            item: "itm_t1",
            parents: vec![tomb],
            kind: OpKind::Put,
            key_epoch: 1,
            roster_seq: 2,
            ciphertext: sealed("zombie2"),
        },
    ))?;
    w.server.inject(late.clone());
    sync(&mut w.a, &w.server, &w.clock)?;
    check(
        w.a.refused()
            .iter()
            .any(|(id, r)| *id == late.op_id && *r == Refusal::MissingParent)
            && w.a.item(COL, "itm_t1").is_none(),
        "after collection a put on the old tombstone has no parent and is refused",
    )?;
    Ok(())
}

fn proof_unknown_device() -> R<()> {
    println!("-- unknown devices and forged operations");
    let mut w = world()?;
    let ke = dkeys(9)?;
    let evil = e(SignedOp::create(
        &ke,
        OpDraft {
            account: ACCOUNT,
            counter: 1,
            collection: COL,
            item: "itm_evil",
            parents: vec![],
            kind: OpKind::Put,
            key_epoch: 1,
            roster_seq: 2,
            ciphertext: sealed("evil"),
        },
    ))?;
    w.server.inject(evil.clone());
    sync(&mut w.a, &w.server, &w.clock)?;
    sync(&mut w.b, &w.server, &w.clock)?;
    for (name, c) in [("a", &w.a), ("b", &w.b)] {
        check(
            c.refused()
                .iter()
                .any(|(id, r)| *id == evil.op_id && *r == Refusal::UnknownDevice)
                && c.item(COL, "itm_evil").is_none(),
            &format!("device {name} refuses an operation from a device that is not in the roster"),
        )?;
    }
    let mut tampered = e(SignedOp::create(
        &dkeys(1)?,
        OpDraft {
            account: ACCOUNT,
            counter: 800,
            collection: COL,
            item: "itm_tamper",
            parents: vec![],
            kind: OpKind::Put,
            key_epoch: 1,
            roster_seq: 2,
            ciphertext: sealed("real"),
        },
    ))?;
    tampered.ciphertext = sealed("swapped-by-server");
    w.server.inject(tampered.clone());
    sync(&mut w.a, &w.server, &w.clock)?;
    check(
        w.a.refused()
            .iter()
            .any(|(id, r)| *id == tampered.compute_id() && *r == Refusal::BadShape)
            && w.a.item(COL, "itm_tamper").is_none(),
        "a ciphertext swapped by the server does not match its signed hash",
    )?;
    let forged_sig = {
        let mut op = e(SignedOp::create(
            &dkeys(1)?,
            OpDraft {
                account: ACCOUNT,
                counter: 801,
                collection: COL,
                item: "itm_forged",
                parents: vec![],
                kind: OpKind::Put,
                key_epoch: 1,
                roster_seq: 2,
                ciphertext: sealed("forged"),
            },
        ))?;
        op.signature = e(SignedOp::create(
            &ke,
            OpDraft {
                account: ACCOUNT,
                counter: 801,
                collection: COL,
                item: "itm_forged",
                parents: vec![],
                kind: OpKind::Put,
                key_epoch: 1,
                roster_seq: 2,
                ciphertext: sealed("forged"),
            },
        ))?
        .signature;
        op
    };
    w.server.inject(forged_sig.clone());
    sync(&mut w.a, &w.server, &w.clock)?;
    check(
        w.a.refused()
            .iter()
            .any(|(_, r)| *r == Refusal::BadSignature)
            && w.a.item(COL, "itm_forged").is_none(),
        "an operation naming an enrolled device but signed by another key is refused",
    )?;
    Ok(())
}

fn proof_rollback_fork() -> R<()> {
    println!("-- rollback, fork, reorder");
    let mut w = world()?;
    e(w.a.put(COL, "itm_r1", sealed("r1")))?;
    e(w.a.put(COL, "itm_r2", sealed("r2")))?;
    sync(&mut w.a, &w.server, &w.clock)?;
    sync(&mut w.b, &w.server, &w.clock)?;
    let s0 = w.server.snapshot();
    let old_checkpoint = w.server.checkpoint_of(w.a.id()).ok_or("no checkpoint")?;
    e(w.a.put(COL, "itm_r3", sealed("r3")))?;
    sync(&mut w.a, &w.server, &w.clock)?;
    sync(&mut w.b, &w.server, &w.clock)?;
    let s3 = w.server.snapshot();
    check(
        w.b.applied_seq() == 3 && w.b.pinned_seq() == 3,
        "both devices are at sequence 3 and have pinned it",
    )?;

    w.server.restore(s0.clone());
    refused(
        w.b.sync(&w.server, w.clock.tick()),
        Error::Rollback,
        "server returns an older log than this device saw",
    )?;
    check(
        w.b.applied_seq() == 3 && w.b.item(COL, "itm_r3").is_some(),
        "the refused pass changed nothing",
    )?;

    let snap = w.b.snapshot();
    let json = serde_json::to_vec(&snap).map_err(|x| x.to_string())?;
    let snap: rightkit_vault_sync::Snapshot =
        serde_json::from_slice(&json).map_err(|x| x.to_string())?;
    let mut b2 = e(SyncClient::restore(ACCOUNT, dkeys(2)?, cfg(), &snap))?;
    e(b2.load_collection_key(COL, 1, &COL_KEY))?;
    refused(
        b2.sync(&w.server, w.clock.tick()),
        Error::Rollback,
        "a restarted device still refuses the rollback (pins survive the snapshot)",
    )?;

    w.server.restore(s3.clone());
    w.server
        .configure(|m| m.checkpoint_override = Some(vec![old_checkpoint]));
    refused(
        w.b.sync(&w.server, w.clock.tick()),
        Error::Rollback,
        "server shows an older checkpoint than one already seen",
    )?;
    w.server.configure(|m| m.checkpoint_override = None);
    sync(&mut w.b, &w.server, &w.clock)?;

    // The history is rewritten after position 2 but the checkpoints the server holds are kept.
    let mut forked = s0;
    forked.checkpoints = s3.checkpoints.clone();
    w.server.restore(forked);
    w.server.inject(e(SignedOp::create(
        &dkeys(1)?,
        OpDraft {
            account: ACCOUNT,
            counter: 900,
            collection: COL,
            item: "itm_y1",
            parents: vec![],
            kind: OpKind::Put,
            key_epoch: 1,
            roster_seq: 2,
            ciphertext: sealed("y1"),
        },
    ))?);
    w.server.inject(e(SignedOp::create(
        &dkeys(1)?,
        OpDraft {
            account: ACCOUNT,
            counter: 901,
            collection: COL,
            item: "itm_y2",
            parents: vec![],
            kind: OpKind::Put,
            key_epoch: 1,
            roster_seq: 2,
            ciphertext: sealed("y2"),
        },
    ))?);
    refused(
        w.b.sync(&w.server, w.clock.tick()),
        Error::Fork,
        "server shows a different history at a position this device already verified",
    )?;
    check(
        w.b.item(COL, "itm_y1").is_none() && w.b.applied_seq() == 3,
        "nothing of the forked branch was applied",
    )?;

    w.server.restore(s3);
    e(w.a.put(COL, "itm_r4", sealed("r4")))?;
    e(w.a.put(COL, "itm_r5", sealed("r5")))?;
    sync(&mut w.a, &w.server, &w.clock)?;
    w.server.configure(|m| m.reorder_pages = true);
    refused(
        w.b.sync(&w.server, w.clock.tick()),
        Error::NonContiguous,
        "server reorders operations inside a page",
    )?;
    w.server.configure(|m| m.reorder_pages = false);
    sync(&mut w.b, &w.server, &w.clock)?;
    check(
        w.b.item(COL, "itm_r5").is_some(),
        "an honest server is accepted again",
    )?;
    Ok(())
}

fn proof_revoke_rotate() -> R<()> {
    println!("-- revocation, late writes, rotation");
    let mut w = world()?;
    let mut c = pair_in(&mut w.a, dkeys(3)?, cfg())?;
    sync(&mut w.a, &w.server, &w.clock)?;
    sync(&mut c, &w.server, &w.clock)?;
    sync(&mut w.b, &w.server, &w.clock)?;
    e(w.b.put(COL, "itm_b1", sealed("b1")))?;
    sync(&mut w.b, &w.server, &w.clock)?;
    e(w.a.put(COL, "itm_a1", sealed("a1")))?;
    sync(&mut w.a, &w.server, &w.clock)?;
    sync(&mut c, &w.server, &w.clock)?;

    let entry = e(w.a.revoke(w.b.id()))?;
    check(
        entry.log_seq == w.a.applied_seq(),
        "the revocation records where the log stood",
    )?;
    check(
        !w.a.rotation_demands().is_empty(),
        "a revocation puts every collection into key rotation",
    )?;
    refused(
        w.a.put(COL, "itm_a2", sealed("a2")),
        Error::RotationRequired(COL.to_string()),
        "writes wait for the rotation",
    )?;
    sync(&mut w.a, &w.server, &w.clock)?;
    sync(&mut c, &w.server, &w.clock)?;
    check(
        !c.rotation_demands().is_empty(),
        "another device learns the rotation is owed from the roster alone",
    )?;

    e(w.b.put(COL, "itm_late", sealed("late")))?;
    let before = w.server.ops_len();
    refused(
        w.b.sync(&w.server, w.clock.tick()),
        Error::SelfRevoked,
        "the revoked device learns it is revoked before it pushes",
    )?;
    check(w.server.ops_len() == before, "so it pushed nothing")?;

    let late = e(SignedOp::create(
        &dkeys(2)?,
        OpDraft {
            account: ACCOUNT,
            counter: 900,
            collection: COL,
            item: "itm_late2",
            parents: vec![],
            kind: OpKind::Put,
            key_epoch: 1,
            roster_seq: 2,
            ciphertext: sealed("late2"),
        },
    ))?;
    w.server.configure(|m| m.enforce_roster = true);
    let (head_seq, head_link) = w.server.head();
    let direct = PushItem {
        seq: head_seq + 1,
        prev_link: head_link,
        op: late.clone(),
    };
    let outcome = e(w
        .server
        .ops_push(std::slice::from_ref(&direct))
        .map_err(Error::from))?;
    check(
        matches!(
            outcome.first(),
            Some(PushOutcome::Rejected {
                permanent: true,
                code: RefusalCode::DeviceRevoked,
                ..
            })
        ),
        "an honest server rejects the revoked device's push with device_revoked",
    )?;
    w.server.configure(|m| m.enforce_roster = false);
    w.server.inject(late.clone());
    sync(&mut w.a, &w.server, &w.clock)?;
    sync(&mut c, &w.server, &w.clock)?;
    for (name, client) in [("a", &w.a), ("c", &c)] {
        check(
            client.refused().iter().any(|(id, r)| *id == late.op_id && *r == Refusal::AfterRevocation) && client.item(COL, "itm_late2").is_none(),
            &format!("device {name} refuses the revoked device's later operation even though the server accepted it"),
        )?;
        check(
            client.item(COL, "itm_b1").is_some(),
            &format!("device {name} keeps what the device wrote before it was revoked"),
        )?;
    }

    let wraps = e(w.a.rotate_collection(COL, &NEW_KEY))?;
    check(
        wraps.len() == 1 && wraps[0].recipient == *c.id(),
        "the new key is wrapped to the remaining device only",
    )?;
    e(w.a.put(COL, "itm_a2", sealed("a2")))?;
    sync(&mut w.a, &w.server, &w.clock)?;
    refused(
        c.put(COL, "itm_c1", sealed("c1")),
        Error::RotationRequired(COL.to_string()),
        "the other device still waits for the new key",
    )?;
    let report = sync(&mut c, &w.server, &w.clock)?;
    check(
        report.wraps_accepted == 1 && c.key_book().current_epoch(COL) == Some(2),
        "it adopts the new epoch from a signed wrap",
    )?;
    check(
        c.rotation_demands().is_empty(),
        "and the owed rotation is cleared",
    )?;
    e(c.put(COL, "itm_c1", sealed("c1")))?;
    let b_wraps = e(w.server.wraps_for(w.b.id()).map_err(Error::from))?;
    check(
        !b_wraps.is_empty() && b_wraps.iter().all(|x| x.epoch == 1),
        "the revoked device never receives epoch 2",
    )?;
    Ok(())
}

fn proof_vault_bridge() -> R<()> {
    println!("-- vault epochs and revisions (the one map between vault ids and sync ids)");
    let v1 = "rev_00000000000000000000000000000001";
    let v2 = "rev_00000000000000000000000000000002";
    let mut w = world()?;
    let receipt = e(w.a.put_revision(COL, "itm_v", v1, 1, sealed("envelope-1")))?;
    check(
        w.a.revision_map().sync_revision(v1) == Some(receipt.revision.as_str())
            && w.a.revision_map().op_id(v1) == Some(receipt.op_id.as_str())
            && w.a.revision_map().vault_revision(&receipt.revision) == Some(v1),
        "a local write binds the vault revision to the sync revision and op id",
    )?;
    refused(
        w.a.put_revision(COL, "itm_w", v1, 1, sealed("x")),
        Error::Refused("that vault revision is already bound"),
        "a vault revision cannot be written twice",
    )?;
    refused(
        w.a.put_revision(COL, "itm_w", v2, 2, sealed("x")),
        Error::Refused("the envelope epoch is not the collection's current key epoch"),
        "an envelope sealed under another epoch than the key book's current one",
    )?;
    check(
        w.a.pending_ops().len() == 1,
        "the refused writes queued nothing",
    )?;
    sync(&mut w.a, &w.server, &w.clock)?;
    sync(&mut w.b, &w.server, &w.clock)?;

    e(w.b.bind_remote(&receipt.revision, v1, 1))?;
    e(w.b.bind_remote(&receipt.revision, v1, 1))?;
    check(
        w.b.revision_map() == w.a.revision_map(),
        "the other device binds the same pair after importing the envelope",
    )?;
    refused(
        w.b.bind_remote(&receipt.revision, v1, 2),
        Error::Refused("the envelope epoch differs from the operation's key epoch"),
        "an envelope epoch that is not the operation's key epoch",
    )?;
    refused(
        w.b.bind_remote(&receipt.revision, v2, 1),
        Error::Refused("a revision id is already bound to another revision"),
        "one sync revision cannot carry two vault revisions",
    )?;
    refused(
        w.b.bind_remote("0000000000000000000000000000000f", v2, 1),
        Error::Refused("no operation has that sync revision"),
        "a sync revision no operation has",
    )?;
    let tomb = e(w.a.delete(COL, "itm_v"))?;
    sync(&mut w.a, &w.server, &w.clock)?;
    sync(&mut w.b, &w.server, &w.clock)?;
    refused(
        w.b.bind_remote(&tomb.revision, v2, 1),
        Error::Refused("a tombstone carries no vault revision"),
        "a tombstone carries no vault id",
    )?;
    check(
        w.b.revision_map()
            .vault_parents(std::slice::from_ref(&receipt.revision))
            == Some(vec![v1.to_string()])
            && w.b.revision_map().sync_parents(&[v1.to_string()])
                == Some(vec![receipt.revision.clone()])
            && w.b
                .revision_map()
                .vault_parents(&[tomb.revision.clone()])
                .is_none(),
        "parents translate both ways, and an unbound parent is reported, not guessed",
    )?;

    // The map survives a restart, and a snapshot from before it existed still loads.
    let snap = w.b.snapshot();
    let json = serde_json::to_vec(&snap).map_err(|x| x.to_string())?;
    let snap: rightkit_vault_sync::Snapshot =
        serde_json::from_slice(&json).map_err(|x| x.to_string())?;
    let b2 = e(SyncClient::restore(ACCOUNT, dkeys(2)?, cfg(), &snap))?;
    check(
        b2.revision_map() == w.b.revision_map(),
        "a restored client holds the same map",
    )?;
    let mut value = serde_json::to_value(&w.b.snapshot()).map_err(|x| x.to_string())?;
    if let Some(object) = value.as_object_mut() {
        object.remove("revisions");
    }
    let old: rightkit_vault_sync::Snapshot =
        serde_json::from_value(value).map_err(|x| x.to_string())?;
    let b3 = e(SyncClient::restore(ACCOUNT, dkeys(2)?, cfg(), &old))?;
    check(
        b3.revision_map().is_empty(),
        "a 0.1 snapshot has no links and loads with an empty map",
    )?;

    // Epochs: the vault says which one it is at.
    let wraps_before = w.server.snapshot().wraps.len();
    refused(
        w.a.rotate_collection_at(COL, 5, &NEW_KEY),
        Error::Refused("the new epoch must be the one right after the current epoch"),
        "a skipped epoch is refused",
    )?;
    let wraps = e(w.a.rotate_collection_at(COL, 2, &NEW_KEY))?;
    check(
        wraps.len() == 1 && w.a.key_book().current_epoch(COL) == Some(2),
        "the epoch after the current one is accepted and wrapped to the other device",
    )?;
    refused(
        w.a.put_revision(COL, "itm_n", v2, 1, sealed("old-epoch")),
        Error::Refused("the envelope epoch is not the collection's current key epoch"),
        "a revision sealed under the retired epoch is refused",
    )?;
    e(w.a.put_revision(COL, "itm_n", v2, 2, sealed("new-epoch")))?;
    sync(&mut w.a, &w.server, &w.clock)?;
    check(
        w.server.snapshot().wraps.len() == wraps_before + 1,
        "the new epoch's wrap reached the server",
    )?;
    let mut fresh = e(SyncClient::create(ACCOUNT, dkeys(11)?, cfg()))?;
    e(fresh.register_collection_at(COL, 3, &COL_KEY))?;
    check(
        fresh.key_book().current_epoch(COL) == Some(3),
        "a collection already at epoch 3 registers at epoch 3",
    )?;
    refused(
        fresh.register_collection_at(COL, 3, &COL_KEY),
        Error::Refused("the collection is already registered"),
        "registering twice",
    )?;
    Ok(())
}

fn proof_wraps() -> R<()> {
    println!("-- key wraps");
    let mut w = world()?;
    let mut c = pair_in(&mut w.a, dkeys(3)?, cfg())?;
    sync(&mut w.a, &w.server, &w.clock)?;
    sync(&mut c, &w.server, &w.clock)?;
    check(
        c.key_book().current_epoch(COL) == Some(1),
        "an enrolled device receives the collection key",
    )?;

    let ke = dkeys(9)?;
    refused(
        KeyWrap::issue(&ke, w.a.roster(), COL, 5, &[66; 32], c.id()),
        Error::NotEnrolled,
        "a device outside the roster cannot issue a wrap",
    )?;
    let mut tampered = e(KeyWrap::issue(
        &dkeys(1)?,
        w.a.roster(),
        COL,
        5,
        &[66; 32],
        c.id(),
    ))?;
    tampered.key_id = key_id(&[1; 32]);
    w.server.inject_wrap(tampered);
    // The server wraps a key of its own choosing to the device's public encryption key: no valid signature.
    let mut server_made = e(KeyWrap::issue(
        &dkeys(1)?,
        w.a.roster(),
        COL,
        6,
        &[67; 32],
        c.id(),
    ))?;
    server_made.signature = vec![0; 64];
    w.server.inject_wrap(server_made);

    e(w.a.revoke(w.b.id()))?;
    sync(&mut w.a, &w.server, &w.clock)?;
    // The roster as it stood before the revocation: the revoked device was still active in it.
    let old = e(w.a.roster().at(3))?;
    let from_revoked = e(KeyWrap::issue(&dkeys(2)?, &old, COL, 7, &[68; 32], c.id()))?;
    w.server.inject_wrap(from_revoked);

    let report = sync(&mut c, &w.server, &w.clock)?;
    check(
        report.wraps_refused == 3,
        "wraps with a broken signature, a forged signature or a revoked issuer are refused",
    )?;
    check(
        c.key_book().current_epoch(COL) == Some(1),
        "no forged key was adopted",
    )?;
    Ok(())
}

fn proof_offline_retry() -> R<()> {
    println!("-- offline queue, retries, idempotent ids");
    let mut w = world()?;
    e(w.a.put(COL, "itm_off", sealed("off")))?;
    w.server.configure(|m| m.down = true);
    let first = w.a.sync(&w.server, 0);
    check(
        matches!(
            first,
            Err(Error::Transport(TransportError::Unavailable { .. }))
        ),
        "an unreachable server is a transport error",
    )?;
    check(w.a.pending_ops().len() == 1, "the write stays queued")?;
    let deferred = e(w.a.sync(&w.server, 500))?;
    check(
        deferred.deferred_until_ms.is_some(),
        "a retry inside the backoff window does not touch the network",
    )?;
    w.server.configure(|m| {
        m.down = false;
        m.fail_after_apply = true;
    });
    let lost_ack = w.a.sync(&w.server, 100_000);
    check(
        lost_ack.is_err() && w.server.ops_len() == 1,
        "the server applied the write but the acknowledgement was lost",
    )?;
    check(
        w.a.pending_ops().len() == 1,
        "so the client still holds it as unsent",
    )?;
    let report = e(w.a.sync(&w.server, 10_000_000))?;
    check(
        w.server.ops_len() == 1 && w.a.pending_ops().is_empty() && report.confirmed_own == 1,
        "the retry resends the same operation id: the log holds it once",
    )?;
    Ok(())
}

/// The enrollment bundle (`enroll`): the transcript rebuilt by hand from the documented layout, then seal and open
/// between two devices with every way of opening it wrongly.
fn proof_enroll() -> R<()> {
    println!("-- enrollment bundle (transcript layout, seal, open)");
    let approver = dkeys(1)?;
    let joiner = dkeys(2)?;
    let stranger = dkeys(3)?;
    fn transcript<'a>(approver: &'a DeviceKeys, joiner: &'a DeviceKeys) -> EnrollTranscript<'a> {
        EnrollTranscript {
            slot: "slot_demo0000000001",
            account: ACCOUNT,
            approver: approver.id().as_str(),
            new_device: joiner.id().as_str(),
            root_device: approver.id().as_str(),
            nonce_new: [0x11; 16],
            nonce_approver: [0x22; 16],
            roster_seq: 3,
            roster_head: [0x33; 32],
        }
    }
    let t = transcript(&approver, &joiner);

    // The documented layout, independent of the crate's encoder.
    let mut m = Vec::new();
    put_str(&mut m, "rightpass-web/enroll-transcript/1");
    put_str(&mut m, "slot_demo0000000001");
    put_str(&mut m, ACCOUNT);
    put_str(&mut m, approver.id().as_str());
    put_str(&mut m, joiner.id().as_str());
    put_str(&mut m, approver.id().as_str());
    put_bytes(&mut m, &[0x11; 16]);
    put_bytes(&mut m, &[0x22; 16]);
    put_u64(&mut m, 3);
    put_bytes(&mut m, &[0x33; 32]);
    check(
        t.hash() == sha(&m),
        "transcript hash is SHA-256 of the documented layout",
    )?;
    check(
        "rightpass-web/enroll-transcript/1".len() == 33,
        "transcript domain is 33 bytes",
    )?;
    let mut other = t;
    other.roster_seq = 4;
    check(
        other.hash() != t.hash(),
        "the roster head sequence is bound",
    )?;
    let mut other = t;
    other.nonce_new = [0x12; 16];
    check(other.hash() != t.hash(), "the new device's nonce is bound")?;
    let mut other = t;
    other.slot = "slot_demo0000000002";
    check(other.hash() != t.hash(), "the slot is bound")?;

    let header = br#"{"format":"synthetic","vaultId":"acct_demo0000000001"}"#.to_vec();
    let contents = BundleContents {
        root: Zeroizing::new([0x5a; 32]),
        generation: 0x0102_0304_0506_0708,
        header_json: header.clone(),
    };
    let sealed = e(seal_bundle(&joiner.enc_public(), &t, &contents))?;
    check(
        sealed.len() == 32 + 24 + 32 + 8 + header.len() + 16,
        "sealed = ephemeral key (32) | nonce (24) | ciphertext of root, generation and header | tag (16)",
    )?;
    let opened = e(open_bundle(&joiner, &t, &sealed))?;
    check(
        *opened.root == [0x5a; 32]
            && opened.generation == 0x0102_0304_0506_0708
            && opened.header_json == header,
        "seal then open returns the root key, generation and header",
    )?;
    let again = e(seal_bundle(&joiner.enc_public(), &t, &contents))?;
    check(
        again != sealed,
        "two seals of one bundle differ (fresh ephemeral key and nonce)",
    )?;
    let shown = format!("{contents:?} {opened:?}");
    check(
        shown.contains("redacted") && !shown.contains("90, 90") && !shown.contains("5a5a"),
        "Debug shows no root key byte",
    )?;

    let refused_open = |r: Result<BundleContents, Error>, what: &str| {
        check(matches!(r, Err(Error::Invalid { .. })), what)
    };
    refused_open(
        open_bundle(&joiner, &other, &sealed),
        "a different transcript does not open the bundle",
    )?;
    refused_open(
        open_bundle(&stranger, &transcript(&approver, &stranger), &sealed),
        "another device does not open the bundle",
    )?;
    refused_open(
        open_bundle(&stranger, &t, &sealed),
        "another device does not open it under the right transcript either",
    )?;
    let every_byte = (0..sealed.len()).all(|i| {
        let mut bad = sealed.clone();
        bad[i] ^= 1;
        matches!(open_bundle(&joiner, &t, &bad), Err(Error::Invalid { .. }))
    });
    check(
        every_byte,
        "flipping any single byte of the bundle refuses it",
    )?;
    refused_open(
        open_bundle(&joiner, &t, &sealed[..sealed.len() - 1]),
        "a truncated bundle is refused",
    )?;
    refused_open(
        open_bundle(&joiner, &t, &sealed[..40]),
        "a bundle cut inside the nonce is refused",
    )?;
    refused_open(open_bundle(&joiner, &t, &[]), "an empty bundle is refused")?;
    let mut longer = sealed.clone();
    longer.push(0);
    refused_open(
        open_bundle(&joiner, &t, &longer),
        "a bundle with a byte appended is refused",
    )?;
    refused(
        seal_bundle(&[0u8; 32], &t, &contents),
        Error::BadKey,
        "a low-order recipient key is refused",
    )?;
    let mut low = sealed.clone();
    low[..32].fill(0);
    refused_open(
        open_bundle(&joiner, &t, &low),
        "a low-order ephemeral key is refused",
    )?;
    Ok(())
}

fn main() {
    let proofs: [(&str, fn() -> R<()>); 19] = [
        ("wire layout", proof_wire_layout),
        ("error tables", proof_error_tables),
        ("roster verifier", proof_roster),
        ("pairing", proof_pairing),
        ("enrollment bundle", proof_enroll),
        ("roster through a hostile server", proof_roster_via_server),
        ("roster contention", proof_contention),
        ("roster refusal", proof_roster_refusal),
        ("sync basics", proof_sync_basic),
        ("push conflict", proof_push_conflict),
        ("behind checkpoint", proof_behind_checkpoint),
        ("revoked refusal", proof_revoked_refusal),
        ("concurrent edits", proof_concurrent),
        ("tombstones", proof_tombstones),
        ("unknown devices", proof_unknown_device),
        ("rollback and fork", proof_rollback_fork),
        ("revocation and rotation", proof_revoke_rotate),
        ("vault bridge", proof_vault_bridge),
        ("key wraps and offline retry", proof_wraps_and_retry),
    ];
    let mut failed = 0;
    for (name, proof) in proofs {
        if let Err(why) = proof() {
            eprintln!("{name}: {why}");
            failed += 1;
        }
    }
    if failed > 0 {
        eprintln!("{failed} proof group(s) failed");
        std::process::exit(1);
    }
    println!("all proof groups passed");
}

fn proof_wraps_and_retry() -> R<()> {
    proof_wraps()?;
    proof_offline_retry()
}
