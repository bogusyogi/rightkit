# rightkit-memory-store 0.2.5 registry consumer

Standalone consumer, outside the workspace, pinning `rightkit-memory-store =0.2.5` exactly. It also
depends on `serde_json = "1"`, already in the crate's own dependency closure, to write and read the
neutral lines. It is built from the sealed archive through the offline directory registry, so the
staged version is resolved from the sealed bytes and never from crates.io, and it runs `src/main.rs`
on Windows, macOS and Linux with the same assertions. Nothing in it is platform-gated.

`src/main.rs` runs eight scenarios, each end to end through the public API (`MemDb`,
`neutral::import_neutral`, `neutral::export_neutral_from_path`). Each one opens file stores under a
temp directory of its own, removes the directory afterwards, prints one `PASS` or `FAIL` line and
lets the others run; the process exits non-zero if any scenario failed. Before them it checks its own
SHA-256 against the published vectors, because the neutral form verifies every body by that digest.

## What it proves

- That the published store opens an in-memory database and a file database under the temp directory.
- A fact written and then forgotten (its row deleted, its id on the `deletions` list) exports as a
  `rightkit.memory.neutral-tombstone.v1` line (`format`, `id`, `deleted_at`, nothing else) after the
  memory lines, in id order, with the time it was deleted; the export count includes the tombstones;
  a body with CRLF, an emoji and trailing whitespace comes back byte for byte with a matching
  `content_bytes` and `content_sha256`.
- The tombstone travels: an empty second store imports that export and holds the same memories and
  the same tombstones, and the forgotten facts are not live there. A later re-write of a forgotten id
  is refused as `tombstoned` whether it is dated before or after the tombstone's time (the deletions
  list decides; no clock is compared), an id never forgotten is still accepted, and importing the
  same export again is `already_present` on every line, tombstones included.
- A tombstone line for an id that is live in the target is `tombstone_conflict`: the row is kept,
  nothing is recorded, whatever the dates. A tombstone for an id the store never had is recorded
  once, is `already_present` the second time, and then refuses that id.
- A store with no `deletions` table refuses a tombstone line as `no_tombstone_list`, still adds the
  memory lines, and exports no tombstone lines.
- An export of memory lines only (the older shape, no tombstone line) leaves stored facts alone: a
  fact already stored is `already_present`, a locally forgotten id stays `tombstoned`, a changed body
  is an `id_conflict` and is not overwritten, and a stored fact that is not in the file is not
  removed.
- Malformed tombstone lines (an empty id, an unknown format version, no `deleted_at`, a `deleted_at`
  that is a number or null) are refused and record nothing, and the ids they name can still be
  imported as live memories afterwards.
- A tombstone whose `deleted_at` is not a time the store itself writes is refused as
  `invalid_deleted_at` and its id is not recorded. The store writes UTC `YYYY-MM-DDTHH:MM:SSZ`
  (20 bytes, uppercase `T` and `Z`); the scenario feeds sixteen other values (empty, `not-a-date`, a
  date with no time, a space or slash for a separator, month 13, 29 February in a common year, 31
  April, hour 24, minute 60, second 60, lowercase `t` and `z`, a fraction, a `+00:00` offset, trailing
  text, a leading space), each on its own id, with valid tombstones in the same file (one a real leap
  day, 29 February 2028) that are still recorded. The export then holds only the two valid
  tombstones, a later live import of every refused id is `inserted` (the invalid line did not block
  it), and the recorded id is still `tombstoned`.

It does not prove the older 0.2.4 reader's handling of a tombstone line, a store file produced by an
older schema layout, or concurrent writers. The store's `forget` is not part of this crate's public
API, so the consumer forgets a fact with the two statements the owner runs (`DELETE FROM memories`,
`INSERT INTO deletions`) on the connection `MemDb::lock` returns.
