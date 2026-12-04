# rightkit-vault-sync 0.1.1 registry consumer

Standalone consumer, outside the workspace, pinning `rightkit-vault-sync =0.1.1` exactly and running `src/main.rs` through the offline directory registry.

Offline proof of `rightkit-vault-sync` against an in-memory server. No network, no clock, synthetic data. The server in
`src/main.rs` implements `SyncServer` and can be told to fork, roll back, replay, reorder pages, serve stale checkpoints,
inject operations, wraps and roster entries, drop acknowledgements and accept writes from a revoked device. By default
it keeps the chain the way the sync worker does (a push lands only at head + 1 after the head link, a repeat is a
duplicate at its original position, the floors it reports are the checkpoints it holds), and it can race another
writer between a pull and a push, claim a device is revoked, lie about a chain link and refuse with a code.

It prints one
`ok` line per proof and exits non-zero on the first failing proof of a group.

Proof groups: wire layout (every signed and hashed string rebuilt by hand from the table in `codec.rs` and compared
with the crate's, which is the other half of `src/v2/codec.ts`); worker codes, HTTP statuses, base64 and push cutting
(pure functions of the HTTP adapter); roster verifier (replay, fork, reorder, broken chain, unknown and revoked signer, root pin, key reuse,
tampering, last device, log position); pairing (commit-reveal, wrong codes burn the session, key substitution, foreign
draft); enrollment bundle (the transcript rebuilt by hand from the documented layout and compared, seal and open between two devices, a different transcript, another device, any flipped byte, truncation and low-order keys refused, Debug shows no root key byte); roster through a hostile server; roster contention; a coded roster refusal; sync and paging; push conflict
(`seq_taken`: refetch and retry in the same pass, duplicate at the original position, a lying chain link); log behind a
checkpoint, a lost checkpoint and checkpoint refusals; revoked-device refusals checked against the signed roster (a lying
server cannot make a device drop its queue or wipe); concurrent edit gives two conflict heads and
a delete against an edit is a conflict; tombstone propagation, replay, resurrection and collection; unknown devices and
forged operations; rollback (including after a snapshot restart), checkpoint rollback, fork, page reorder; revocation,
a revoked device's later operations refused, key rotation; the vault revision map and epochs; key wrap forgery; offline queue, retry and idempotent ids.
