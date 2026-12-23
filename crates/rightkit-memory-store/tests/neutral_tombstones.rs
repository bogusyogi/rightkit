//! Integration tests for the neutral tombstone export and import of rightkit-memory-store.
//!
//! Every scenario is end to end through the public neutral export and import, the same scenarios
//! the registry consumer in `ci/consumers/rightkit-memory-store` runs against the published crate
//! (rightkit#2374, Reviewer 7685862080), so `cargo test` runs them on every host. Each test opens
//! file stores under a temp directory of its own and removes the directory afterwards.
use rightkit_memory_store::neutral::{
    export_neutral_from_path, import_neutral, NeutralLineOutcome, NeutralOutcome, NeutralSource,
    NEUTRAL_FORMAT, NEUTRAL_TOMBSTONE_FORMAT,
};
use rightkit_memory_store::MemDb;
use serde_json::{json, Value};
use std::fs::{self, File};
use std::io::{BufReader, Write};
use std::path::{Path, PathBuf};

type Check = Result<(), String>;

const TOMBSTONE_FORMAT: &str = "rightkit.memory.neutral-tombstone.v1";
const DELETED_AT: &str = "2026-03-04T05:06:07Z";
const DELETED_AT_LATE: &str = "2026-03-05T06:07:08Z";
const BEFORE_DELETE: &str = "2026-01-01T00:00:00Z";
const AFTER_DELETE: &str = "2026-12-01T00:00:00Z";
/// A leap day in a leap year: a real date the store's own clock can write.
const DELETED_AT_LEAP_DAY: &str = "2028-02-29T23:59:59Z";

/// `deleted_at` values an import refuses as `invalid_deleted_at`: the store writes only
/// `YYYY-MM-DDTHH:MM:SSZ` in UTC, so anything else is not a time it recorded.
const BAD_DELETED_AT: &[(&str, &str)] = &[
    ("empty", ""),
    ("not a date", "not-a-date"),
    ("a date with no time", "2026-03-04"),
    ("a space for the T", "2026-03-04 05:06:07"),
    ("a slash for a dash", "2026/03/04T05:06:07Z"),
    ("month 13", "2026-13-04T05:06:07Z"),
    ("29 February in a common year", "2026-02-29T05:06:07Z"),
    ("31 April", "2026-04-31T05:06:07Z"),
    ("hour 24", "2026-03-04T24:06:07Z"),
    ("minute 60", "2026-03-04T05:60:07Z"),
    ("second 60", "2026-03-04T05:06:60Z"),
    ("lowercase t and z", "2026-03-04t05:06:07z"),
    ("a fraction of a second", "2026-03-04T05:06:07.5Z"),
    ("an offset in place of Z", "2026-03-04T05:06:07+00:00"),
    ("trailing text", "2026-03-04T05:06:07Z junk"),
    ("a leading space", " 2026-03-04T05:06:07Z"),
];

const BODY_ONE: &str = "first memory\nsecond line";
const BODY_TWO: &str = "second memory";
const BODY_THREE: &str = "third memory, to be deleted";
const BODY_FOUR: &str = "fourth memory, also deleted";
const BODY_ODD: &str = "crlf line\r\nemoji \u{1F600} and \u{e9}\r\ntrailing spaces and a tab \t  ";

fn need(ok: bool, what: &str) -> Check {
    if ok {
        println!("  ok: {what}");
        Ok(())
    } else {
        Err(what.to_string())
    }
}

fn need_eq<T: PartialEq + std::fmt::Debug>(got: T, want: T, what: &str) -> Check {
    if got == want {
        println!("  ok: {what}");
        Ok(())
    } else {
        Err(format!("{what}: got {got:?}, want {want:?}"))
    }
}

fn owned(items: &[&str]) -> Vec<String> {
    items.iter().map(|item| item.to_string()).collect()
}

const K: [u32; 64] = [
    0x428a2f98, 0x71374491, 0xb5c0fbcf, 0xe9b5dba5, 0x3956c25b, 0x59f111f1, 0x923f82a4, 0xab1c5ed5,
    0xd807aa98, 0x12835b01, 0x243185be, 0x550c7dc3, 0x72be5d74, 0x80deb1fe, 0x9bdc06a7, 0xc19bf174,
    0xe49b69c1, 0xefbe4786, 0x0fc19dc6, 0x240ca1cc, 0x2de92c6f, 0x4a7484aa, 0x5cb0a9dc, 0x76f988da,
    0x983e5152, 0xa831c66d, 0xb00327c8, 0xbf597fc7, 0xc6e00bf3, 0xd5a79147, 0x06ca6351, 0x14292967,
    0x27b70a85, 0x2e1b2138, 0x4d2c6dfc, 0x53380d13, 0x650a7354, 0x766a0abb, 0x81c2c92e, 0x92722c85,
    0xa2bfe8a1, 0xa81a664b, 0xc24b8b70, 0xc76c51a3, 0xd192e819, 0xd6990624, 0xf40e3585, 0x106aa070,
    0x19a4c116, 0x1e376c08, 0x2748774c, 0x34b0bcb5, 0x391c0cb3, 0x4ed8aa4a, 0x5b9cca4f, 0x682e6ff3,
    0x748f82ee, 0x78a5636f, 0x84c87814, 0x8cc70208, 0x90befffa, 0xa4506ceb, 0xbef9a3f7, 0xc67178f2,
];

/// SHA-256 of `data` as lower-case hex (FIPS 180-4). The neutral form checks each body against
/// this digest, and this consumer depends on nothing but the crate and `serde_json`, so it
/// carries its own and checks it against the published vectors before anything else runs.
fn sha256_hex(data: &[u8]) -> String {
    let mut state: [u32; 8] = [
        0x6a09e667, 0xbb67ae85, 0x3c6ef372, 0xa54ff53a, 0x510e527f, 0x9b05688c, 0x1f83d9ab,
        0x5be0cd19,
    ];
    let mut padded = data.to_vec();
    padded.push(0x80);
    while padded.len() % 64 != 56 {
        padded.push(0);
    }
    padded.extend_from_slice(&(data.len() as u64).wrapping_mul(8).to_be_bytes());
    for block in padded.as_chunks::<64>().0 {
        let mut w = [0u32; 64];
        for (i, word) in block.as_chunks::<4>().0.iter().enumerate() {
            w[i] = u32::from_be_bytes([word[0], word[1], word[2], word[3]]);
        }
        for i in 16..64 {
            let s0 = w[i - 15].rotate_right(7) ^ w[i - 15].rotate_right(18) ^ (w[i - 15] >> 3);
            let s1 = w[i - 2].rotate_right(17) ^ w[i - 2].rotate_right(19) ^ (w[i - 2] >> 10);
            w[i] = w[i - 16]
                .wrapping_add(s0)
                .wrapping_add(w[i - 7])
                .wrapping_add(s1);
        }
        let [mut a, mut b, mut c, mut d, mut e, mut f, mut g, mut h] = state;
        for i in 0..64 {
            let s1 = e.rotate_right(6) ^ e.rotate_right(11) ^ e.rotate_right(25);
            let ch = (e & f) ^ (!e & g);
            let t1 = h
                .wrapping_add(s1)
                .wrapping_add(ch)
                .wrapping_add(K[i])
                .wrapping_add(w[i]);
            let s0 = a.rotate_right(2) ^ a.rotate_right(13) ^ a.rotate_right(22);
            let maj = (a & b) ^ (a & c) ^ (b & c);
            let t2 = s0.wrapping_add(maj);
            h = g;
            g = f;
            f = e;
            e = d.wrapping_add(t1);
            d = c;
            c = b;
            b = a;
            a = t1.wrapping_add(t2);
        }
        for (slot, value) in state.iter_mut().zip([a, b, c, d, e, f, g, h]) {
            *slot = slot.wrapping_add(value);
        }
    }
    state
        .iter()
        .map(|word| format!("{word:08x}"))
        .collect::<String>()
}

/// One memory line of the neutral form, id `qa/<name>`, as an older or foreign exporter writes it.
fn memory_line(name: &str, content: &str, created: &str) -> String {
    json!({
        "format": NEUTRAL_FORMAT,
        "id": format!("qa/{name}"),
        "scope": "qa",
        "tier": "Episodic",
        "name": name,
        "name_source": "id_suffix_after_scope_prefix",
        "content": content,
        "content_bytes": content.len(),
        "content_sha256": sha256_hex(content.as_bytes()),
        "keywords": ["qa"],
        "created": created,
        "updated": null,
        "state": "active",
        "provenance": {
            "producer": "manual",
            "authority": "A2",
            "artifact_family": "memory",
            "record_type": "memory",
            "influence_class": "reference",
            "derivation": "unavailable_legacy",
            "sensitivity": "unavailable_legacy",
            "source_ids": [],
            "confidence": null,
            "confidence_basis": null,
            "identity": null,
            "agent_sources": []
        },
        "lifecycle": {
            "effective_from_ms": null,
            "effective_until_ms": null,
            "expires_at_ms": null,
            "review_after_ms": null,
            "superseded_by": null,
            "priority_class": "normal"
        },
        "usage": { "score": 0.5, "access_count": 0, "inject_count": 0 },
        "derived_not_exported": {
            "embed_model": null,
            "embedding_q_bytes": null,
            "embedding_dropped": false
        }
    })
    .to_string()
}

/// One tombstone line, written from the published wire name rather than the crate's constant.
fn tombstone_line(id: &str, deleted_at: &str) -> String {
    json!({ "format": TOMBSTONE_FORMAT, "id": id, "deleted_at": deleted_at }).to_string()
}

fn lines(items: &[String]) -> String {
    let mut text = items.join("\n");
    text.push('\n');
    text
}

fn verdicts(outcomes: &[NeutralLineOutcome]) -> Vec<String> {
    outcomes
        .iter()
        .map(|item| {
            let id = match item.id.as_deref() {
                Some("") => "(empty)",
                Some(id) => id,
                None => "-",
            };
            let what = match &item.outcome {
                NeutralOutcome::Inserted => "inserted".to_string(),
                NeutralOutcome::AlreadyPresent => "already_present".to_string(),
                NeutralOutcome::Rejected(rejection) => format!("rejected {}", rejection.code),
            };
            format!("{}: {id} {what}", item.line)
        })
        .collect()
}

/// The outcomes must be exactly `want` (id and verdict per line, lines numbered from 1).
fn expect_outcomes(what: &str, got: &[NeutralLineOutcome], want: &[&str]) -> Check {
    let want: Vec<String> = want
        .iter()
        .enumerate()
        .map(|(index, item)| format!("{}: {item}", index + 1))
        .collect();
    need_eq(verdicts(got), want, what)
}

/// What an export holds, in order: `memory <id>` or `tombstone <id> <deleted_at>` per line.
fn shape(exported: &[Value]) -> Vec<String> {
    exported
        .iter()
        .map(|line| {
            let format = line["format"].as_str().unwrap_or("?");
            let id = line["id"].as_str().unwrap_or("?");
            if format == NEUTRAL_FORMAT {
                format!("memory {id}")
            } else if format == TOMBSTONE_FORMAT {
                format!(
                    "tombstone {id} {}",
                    line["deleted_at"].as_str().unwrap_or("?")
                )
            } else {
                format!("unknown {format} {id}")
            }
        })
        .collect()
}

fn body_intact(line: &Value, body: &str, what: &str) -> Check {
    let digest = sha256_hex(body.as_bytes());
    need_eq(
        line["content"].as_str(),
        Some(body),
        &format!("{what}: the body comes back byte for byte"),
    )?;
    need_eq(
        line["content_bytes"].as_u64(),
        Some(body.len() as u64),
        &format!("{what}: content_bytes is the UTF-8 length"),
    )?;
    need_eq(
        line["content_sha256"].as_str(),
        Some(digest.as_str()),
        &format!("{what}: content_sha256 is the SHA-256 of the body"),
    )
}

struct Store {
    db: MemDb,
    path: PathBuf,
}

fn open_store(dir: &Path, name: &str) -> Result<Store, String> {
    let home = dir.join(name);
    fs::create_dir_all(&home).map_err(|error| format!("create the {name} directory: {error}"))?;
    let path = home.join("memory.db");
    let db = MemDb::open(&path).map_err(|error| format!("open store {name}: {error}"))?;
    Ok(Store { db, path })
}

impl Store {
    fn import_text(&self, text: &str) -> Result<Vec<NeutralLineOutcome>, String> {
        let mut input = text.as_bytes();
        let mut conn = self.db.lock();
        import_neutral(&mut conn, &mut input).map_err(|error| format!("import: {error}"))
    }

    fn import_file(&self, path: &Path) -> Result<Vec<NeutralLineOutcome>, String> {
        let file = File::open(path).map_err(|error| format!("open {}: {error}", path.display()))?;
        let mut input = BufReader::new(file);
        let mut conn = self.db.lock();
        import_neutral(&mut conn, &mut input).map_err(|error| format!("import: {error}"))
    }

    /// Forget a fact the way the store's owner does: the row goes and its id joins `deletions`.
    fn forget(&self, id: &str, deleted_at: &str) -> Check {
        let conn = self.db.lock();
        let removed = conn
            .execute("DELETE FROM memories WHERE id = ?1", [id])
            .map_err(|error| format!("delete {id}: {error}"))?;
        need_eq(
            removed,
            1,
            &format!("{id} was a live row before it was forgotten"),
        )?;
        conn.execute(
            "INSERT INTO deletions (id, deleted_at) VALUES (?1, ?2)",
            [id, deleted_at],
        )
        .map_err(|error| format!("record the deletion of {id}: {error}"))?;
        Ok(())
    }

    /// The layout of a store that never had a tombstone list.
    fn drop_deletions_table(&self) -> Check {
        self.db
            .lock()
            .execute_batch("DROP TABLE deletions")
            .map_err(|error| format!("drop the deletions table: {error}"))
    }

    /// Export the store to `out` through `export_neutral_from_path` and read the file back.
    fn export(&self, out: &Path) -> Result<Vec<Value>, String> {
        let mut file =
            File::create(out).map_err(|error| format!("create {}: {error}", out.display()))?;
        let count = export_neutral_from_path(&self.path, &mut file, &NeutralSource::default())
            .map_err(|error| format!("export: {error}"))?;
        file.flush()
            .map_err(|error| format!("flush {}: {error}", out.display()))?;
        drop(file);
        let text =
            fs::read_to_string(out).map_err(|error| format!("read {}: {error}", out.display()))?;
        let mut exported = Vec::new();
        for (index, raw) in text.lines().enumerate() {
            let line: Value = serde_json::from_str(raw)
                .map_err(|error| format!("export line {} is not JSON: {error}", index + 1))?;
            exported.push(line);
        }
        if count != exported.len() {
            return Err(format!(
                "export reported {count} lines but the file holds {}",
                exported.len()
            ));
        }
        Ok(exported)
    }
}

/// A source store with four facts, the last two forgotten, and its export on disk.
fn seed_source(dir: &Path) -> Result<(Store, PathBuf), String> {
    let source = open_store(dir, "source")?;
    let written = source.import_text(&lines(&[
        memory_line("m1", BODY_ODD, BEFORE_DELETE),
        memory_line("m2", BODY_TWO, BEFORE_DELETE),
        memory_line("m3", BODY_THREE, BEFORE_DELETE),
        memory_line("m4", BODY_FOUR, BEFORE_DELETE),
    ]))?;
    expect_outcomes(
        "four facts are written to the source store",
        &written,
        &[
            "qa/m1 inserted",
            "qa/m2 inserted",
            "qa/m3 inserted",
            "qa/m4 inserted",
        ],
    )?;
    source.forget("qa/m4", DELETED_AT_LATE)?;
    source.forget("qa/m3", DELETED_AT)?;
    let export_path = dir.join("source-export.jsonl");
    source.export(&export_path)?;
    Ok((source, export_path))
}

fn stores_open(dir: &Path) -> Check {
    let _db = MemDb::open_in_memory();
    println!("  ok: an in-memory store opens");
    let file_store = MemDb::open(dir.join("memory.db"));
    need(
        file_store.is_ok(),
        "a file store opens under the temp directory",
    )
}

fn forgotten_fact_exports_as_tombstone(dir: &Path) -> Check {
    need_eq(
        NEUTRAL_TOMBSTONE_FORMAT,
        TOMBSTONE_FORMAT,
        "the crate names the tombstone format rightkit.memory.neutral-tombstone.v1",
    )?;
    let source = open_store(dir, "source")?;
    let written = source.import_text(&lines(&[
        memory_line("m1", BODY_ODD, BEFORE_DELETE),
        memory_line("m2", BODY_TWO, BEFORE_DELETE),
        memory_line("m3", BODY_THREE, BEFORE_DELETE),
        memory_line("m4", BODY_FOUR, BEFORE_DELETE),
    ]))?;
    expect_outcomes(
        "four facts are written",
        &written,
        &[
            "qa/m1 inserted",
            "qa/m2 inserted",
            "qa/m3 inserted",
            "qa/m4 inserted",
        ],
    )?;
    let before = source.export(&dir.join("before.jsonl"))?;
    need_eq(
        shape(&before),
        owned(&[
            "memory qa/m1",
            "memory qa/m2",
            "memory qa/m3",
            "memory qa/m4",
        ]),
        "before anything is forgotten the export holds the four memories and no tombstone",
    )?;
    source.forget("qa/m4", DELETED_AT_LATE)?;
    source.forget("qa/m3", DELETED_AT)?;
    let after = source.export(&dir.join("after.jsonl"))?;
    need_eq(
        shape(&after),
        owned(&[
            "memory qa/m1",
            "memory qa/m2",
            "tombstone qa/m3 2026-03-04T05:06:07Z",
            "tombstone qa/m4 2026-03-05T06:07:08Z",
        ]),
        "the two forgotten facts leave the memory lines and export as tombstones after them, in id order, with the time each was deleted",
    )?;
    body_intact(
        &after[0],
        BODY_ODD,
        "qa/m1 (CRLF, an emoji, trailing whitespace)",
    )?;
    body_intact(&after[1], BODY_TWO, "qa/m2")?;
    let mut keys: Vec<String> = after[2]
        .as_object()
        .map(|object| object.keys().cloned().collect())
        .unwrap_or_default();
    keys.sort();
    need_eq(
        keys,
        owned(&["deleted_at", "format", "id"]),
        "a tombstone line carries exactly format, id and deleted_at",
    )
}

fn tombstone_travels_to_an_empty_store(dir: &Path) -> Check {
    let (_source, export_path) = seed_source(dir)?;
    let target = open_store(dir, "target")?;
    let taken = target.import_file(&export_path)?;
    expect_outcomes(
        "an empty store takes the two memories and records the two tombstones",
        &taken,
        &[
            "qa/m1 inserted",
            "qa/m2 inserted",
            "qa/m3 inserted",
            "qa/m4 inserted",
        ],
    )?;
    let travelled = target.export(&dir.join("target-export.jsonl"))?;
    need_eq(
        shape(&travelled),
        owned(&[
            "memory qa/m1",
            "memory qa/m2",
            "tombstone qa/m3 2026-03-04T05:06:07Z",
            "tombstone qa/m4 2026-03-05T06:07:08Z",
        ]),
        "the second store holds the same two facts and the same two tombstones, and neither forgotten fact is live there",
    )?;
    body_intact(&travelled[0], BODY_ODD, "qa/m1 in the second store")?;

    let later = target.import_text(&lines(&[memory_line(
        "m3",
        "rewritten after the delete",
        AFTER_DELETE,
    )]))?;
    expect_outcomes(
        "a re-write of a forgotten id made after the tombstone's time is refused: the deletions list decides, no clock is compared",
        &later,
        &["qa/m3 rejected tombstoned"],
    )?;
    let earlier = target.import_text(&lines(&[memory_line("m4", BODY_FOUR, BEFORE_DELETE)]))?;
    expect_outcomes(
        "the original fact, dated before the tombstone, is refused as well",
        &earlier,
        &["qa/m4 rejected tombstoned"],
    )?;
    let control = target.import_text(&lines(&[memory_line("m9", BODY_ONE, AFTER_DELETE)]))?;
    expect_outcomes(
        "an id that was never forgotten is still accepted",
        &control,
        &["qa/m9 inserted"],
    )?;
    let after = target.export(&dir.join("target-after.jsonl"))?;
    need_eq(
        shape(&after),
        owned(&[
            "memory qa/m1",
            "memory qa/m2",
            "memory qa/m9",
            "tombstone qa/m3 2026-03-04T05:06:07Z",
            "tombstone qa/m4 2026-03-05T06:07:08Z",
        ]),
        "after the refused re-writes the forgotten facts are still absent and the tombstones unchanged",
    )?;

    let again = target.import_file(&export_path)?;
    expect_outcomes(
        "importing the same export a second time changes nothing: every line is already present, tombstones included",
        &again,
        &[
            "qa/m1 already_present",
            "qa/m2 already_present",
            "qa/m3 already_present",
            "qa/m4 already_present",
        ],
    )
}

fn live_fact_survives_an_incoming_tombstone(dir: &Path) -> Check {
    let target = open_store(dir, "target")?;
    let written = target.import_text(&lines(&[
        memory_line("m3", BODY_THREE, AFTER_DELETE),
        memory_line("m4", BODY_FOUR, BEFORE_DELETE),
    ]))?;
    expect_outcomes(
        "two live facts are written, one dated after the tombstone's time and one before",
        &written,
        &["qa/m3 inserted", "qa/m4 inserted"],
    )?;
    let conflict = target.import_text(&lines(&[
        tombstone_line("qa/m3", DELETED_AT),
        tombstone_line("qa/m4", DELETED_AT),
    ]))?;
    expect_outcomes(
        "a tombstone for a live id is a conflict whatever the times: an import never deletes",
        &conflict,
        &[
            "qa/m3 rejected tombstone_conflict",
            "qa/m4 rejected tombstone_conflict",
        ],
    )?;
    let kept = target.export(&dir.join("kept.jsonl"))?;
    need_eq(
        shape(&kept),
        owned(&["memory qa/m3", "memory qa/m4"]),
        "both facts are still live and no tombstone was recorded for them",
    )?;
    body_intact(&kept[0], BODY_THREE, "qa/m3")?;
    body_intact(&kept[1], BODY_FOUR, "qa/m4")?;

    let unseen = target.import_text(&lines(&[
        tombstone_line("qa/m7", DELETED_AT),
        tombstone_line("qa/m7", DELETED_AT),
    ]))?;
    expect_outcomes(
        "a tombstone for an id the store never had is recorded once and is already present the second time",
        &unseen,
        &["qa/m7 inserted", "qa/m7 already_present"],
    )?;
    let revive = target.import_text(&lines(&[memory_line("m7", BODY_ONE, AFTER_DELETE)]))?;
    expect_outcomes(
        "the recorded tombstone then refuses that id",
        &revive,
        &["qa/m7 rejected tombstoned"],
    )?;
    let after = target.export(&dir.join("kept-after.jsonl"))?;
    need_eq(
        shape(&after),
        owned(&[
            "memory qa/m3",
            "memory qa/m4",
            "tombstone qa/m7 2026-03-04T05:06:07Z",
        ]),
        "the export holds the two live facts and the one recorded tombstone",
    )
}

fn store_without_a_tombstone_list_refuses_tombstones(dir: &Path) -> Check {
    let target = open_store(dir, "target")?;
    target.drop_deletions_table()?;
    let got = target.import_text(&lines(&[
        memory_line("m1", BODY_ONE, BEFORE_DELETE),
        tombstone_line("qa/m3", DELETED_AT),
    ]))?;
    expect_outcomes(
        "the memory line is added and the tombstone line is refused as no_tombstone_list",
        &got,
        &["qa/m1 inserted", "qa/m3 rejected no_tombstone_list"],
    )?;
    let exported = target.export(&dir.join("no-list.jsonl"))?;
    need_eq(
        shape(&exported),
        owned(&["memory qa/m1"]),
        "the export of a store with no deletions table holds the memory and no tombstone line",
    )?;
    body_intact(&exported[0], BODY_ONE, "qa/m1")
}

fn export_without_tombstones_leaves_stored_facts_alone(dir: &Path) -> Check {
    let target = open_store(dir, "target")?;
    let seeded = target.import_text(&lines(&[
        memory_line("m1", BODY_ONE, BEFORE_DELETE),
        memory_line("m2", BODY_TWO, BEFORE_DELETE),
        memory_line("m5", BODY_THREE, BEFORE_DELETE),
        memory_line("m8", BODY_FOUR, BEFORE_DELETE),
    ]))?;
    expect_outcomes(
        "four facts are stored",
        &seeded,
        &[
            "qa/m1 inserted",
            "qa/m2 inserted",
            "qa/m5 inserted",
            "qa/m8 inserted",
        ],
    )?;
    target.forget("qa/m5", DELETED_AT)?;

    let older_shape = target.import_text(&lines(&[
        memory_line("m1", BODY_ONE, BEFORE_DELETE),
        memory_line("m5", BODY_THREE, BEFORE_DELETE),
        memory_line("m6", BODY_FOUR, AFTER_DELETE),
        memory_line("m2", "a different body than the stored one", AFTER_DELETE),
    ]))?;
    expect_outcomes(
        "an export of memory lines only (the older shape, no tombstone line): the same fact is already present, the locally forgotten one stays refused, a new one is added, a changed body is an id_conflict",
        &older_shape,
        &[
            "qa/m1 already_present",
            "qa/m5 rejected tombstoned",
            "qa/m6 inserted",
            "qa/m2 rejected id_conflict",
        ],
    )?;
    let exported = target.export(&dir.join("older-shape.jsonl"))?;
    need_eq(
        shape(&exported),
        owned(&[
            "memory qa/m1",
            "memory qa/m2",
            "memory qa/m6",
            "memory qa/m8",
            "tombstone qa/m5 2026-03-04T05:06:07Z",
        ]),
        "no stored fact is removed (qa/m8 is not in the file and stays), none is added to the tombstones and the local tombstone is unchanged",
    )?;
    body_intact(&exported[0], BODY_ONE, "qa/m1")?;
    body_intact(
        &exported[1],
        BODY_TWO,
        "qa/m2 (the stored body, not overwritten)",
    )?;
    body_intact(&exported[3], BODY_FOUR, "qa/m8")
}

fn malformed_tombstone_lines_record_nothing(dir: &Path) -> Check {
    let target = open_store(dir, "target")?;
    let unknown_version = json!({
        "format": "rightkit.memory.neutral-tombstone.v2",
        "id": "qa/m9",
        "deleted_at": DELETED_AT
    })
    .to_string();
    let no_time = json!({ "format": TOMBSTONE_FORMAT, "id": "qa/m9" }).to_string();
    let got = target.import_text(&lines(&[
        tombstone_line("", DELETED_AT),
        unknown_version,
        no_time,
    ]))?;
    need_eq(
        got.len(),
        3,
        "each of the three malformed tombstone lines has an outcome",
    )?;
    need_eq(
        verdicts(&got[..1]),
        owned(&["1: (empty) rejected empty_id"]),
        "a tombstone with an empty id is refused as empty_id",
    )?;
    need(
        got[1..]
            .iter()
            .all(|item| matches!(item.outcome, NeutralOutcome::Rejected(_))),
        "a tombstone of an unknown format version, and one with no deleted_at, are refused",
    )?;
    let exported = target.export(&dir.join("malformed.jsonl"))?;
    need_eq(
        shape(&exported),
        Vec::<String>::new(),
        "nothing was recorded: the export is empty",
    )?;
    let fine = target.import_text(&lines(&[memory_line("m9", BODY_ONE, AFTER_DELETE)]))?;
    expect_outcomes(
        "the id named by the refused lines is not tombstoned",
        &fine,
        &["qa/m9 inserted"],
    )?;

    let typed_line = |time: Value| {
        json!({ "format": TOMBSTONE_FORMAT, "id": "qa/m10", "deleted_at": time }).to_string()
    };
    let typed = target.import_text(&lines(&[
        typed_line(json!(20260304)),
        typed_line(Value::Null),
    ]))?;
    need_eq(
        typed.len(),
        2,
        "each of the two typed tombstone lines has an outcome",
    )?;
    need(
        typed
            .iter()
            .all(|item| matches!(item.outcome, NeutralOutcome::Rejected(_))),
        "a deleted_at that is a number, and one that is null, are refused",
    )?;
    let after_typed = target.export(&dir.join("malformed-typed.jsonl"))?;
    need_eq(
        shape(&after_typed),
        owned(&["memory qa/m9"]),
        "still nothing recorded: the export holds the one live fact and no tombstone",
    )?;
    let live = target.import_text(&lines(&[memory_line("m10", BODY_TWO, AFTER_DELETE)]))?;
    expect_outcomes(
        "the id named by those refused lines is not tombstoned either",
        &live,
        &["qa/m10 inserted"],
    )
}

fn invalid_deleted_at_is_refused_and_not_recorded(dir: &Path) -> Check {
    let target = open_store(dir, "target")?;
    // Every refused time on its own id, a valid tombstone among them, and a leap-day one at the
    // end: the refused lines must not stop or alter the lines around them.
    let mut input = Vec::new();
    let mut want = Vec::new();
    for (index, &(_, value)) in BAD_DELETED_AT.iter().enumerate() {
        if index == 3 {
            input.push(tombstone_line("qa/ok1", DELETED_AT));
            want.push("qa/ok1 inserted".to_string());
        }
        input.push(tombstone_line(&format!("qa/d{index}"), value));
        want.push(format!("qa/d{index} rejected invalid_deleted_at"));
    }
    input.push(tombstone_line("qa/ok2", DELETED_AT_LEAP_DAY));
    want.push("qa/ok2 inserted".to_string());
    let got = target.import_text(&lines(&input))?;
    need_eq(
        got.len(),
        want.len(),
        "every tombstone line has an outcome, the refused ones included",
    )?;
    let want: Vec<String> = want
        .iter()
        .enumerate()
        .map(|(index, item)| format!("{}: {item}", index + 1))
        .collect();
    need_eq(
        verdicts(&got),
        want,
        "an empty, unparseable, impossible, lowercase or padded deleted_at is invalid_deleted_at, and the valid dates in the same file (a leap day too) are recorded",
    )?;
    for (item, &(what, value)) in got
        .iter()
        .filter(|item| matches!(item.outcome, NeutralOutcome::Rejected(_)))
        .zip(BAD_DELETED_AT)
    {
        let detail_names_it = match &item.outcome {
            NeutralOutcome::Rejected(rejection) => rejection.detail.contains(value),
            _ => false,
        };
        need(
            detail_names_it,
            &format!("the refusal of {what} ({value:?}) says which deleted_at it refused"),
        )?;
    }

    let exported = target.export(&dir.join("invalid-dates.jsonl"))?;
    need_eq(
        shape(&exported),
        owned(&[
            "tombstone qa/ok1 2026-03-04T05:06:07Z",
            "tombstone qa/ok2 2028-02-29T23:59:59Z",
        ]),
        "only the two valid tombstones were recorded: no refused id is on the deletions list",
    )?;

    let mut live = Vec::new();
    let mut live_want = Vec::new();
    for index in 0..BAD_DELETED_AT.len() {
        let body = format!("memory {index} behind a refused tombstone");
        live.push(memory_line(&format!("d{index}"), &body, AFTER_DELETE));
        live_want.push(format!("qa/d{index} inserted"));
    }
    live.push(memory_line("ok1", BODY_TWO, AFTER_DELETE));
    live_want.push("qa/ok1 rejected tombstoned".to_string());
    let live_want: Vec<String> = live_want
        .iter()
        .enumerate()
        .map(|(index, item)| format!("{}: {item}", index + 1))
        .collect();
    let revived = target.import_text(&lines(&live))?;
    need_eq(
        verdicts(&revived),
        live_want,
        "a later live import of each refused id succeeds, and the recorded tombstone still refuses its own id",
    )?;
    let last = target.export(&dir.join("invalid-dates-after.jsonl"))?;
    let tombstones: Vec<String> = shape(&last)
        .into_iter()
        .filter(|item| item.starts_with("tombstone "))
        .collect();
    need_eq(
        tombstones,
        owned(&[
            "tombstone qa/ok1 2026-03-04T05:06:07Z",
            "tombstone qa/ok2 2028-02-29T23:59:59Z",
        ]),
        "the later import added no tombstone",
    )
}

const SHA256_ABC: &str = "ba7816bf8f01cfea414140de5dae2223b00361a396177a9cb410ff61f20015ad";
const SHA256_EMPTY: &str = "e3b0c44298fc1c149afbf4c8996fb92427ae41e4649b934ca495991b7852b855";

/// Run one scenario in a temp directory of its own and fail the test with the scenario's reason.
fn run(name: &str, scenario: fn(&Path) -> Check) {
    let dir = std::env::temp_dir().join(format!(
        "rightkit-memory-store-tombstones-{}-{name}",
        std::process::id()
    ));
    let _ = fs::remove_dir_all(&dir);
    fs::create_dir_all(&dir).unwrap_or_else(|error| panic!("create {}: {error}", dir.display()));
    let verdict = scenario(&dir);
    let _ = fs::remove_dir_all(&dir);
    if let Err(why) = verdict {
        panic!("{name}: {why}");
    }
}

#[test]
fn the_tests_own_sha256_matches_the_published_vectors() {
    assert_eq!(sha256_hex(b"abc"), SHA256_ABC);
    assert_eq!(sha256_hex(b""), SHA256_EMPTY);
}

#[test]
fn stores_open_in_memory_and_as_a_file() {
    run("stores_open", stores_open);
}

#[test]
fn a_forgotten_fact_exports_as_a_tombstone_after_the_memory_lines() {
    run("export_tombstone", forgotten_fact_exports_as_tombstone);
}

#[test]
fn the_tombstone_travels_to_an_empty_store_and_refuses_the_fact() {
    run("travels", tombstone_travels_to_an_empty_store);
}

#[test]
fn a_live_fact_survives_an_incoming_tombstone() {
    run("live_survives", live_fact_survives_an_incoming_tombstone);
}

#[test]
fn a_store_with_no_deletions_table_refuses_a_tombstone() {
    run("no_list", store_without_a_tombstone_list_refuses_tombstones);
}

#[test]
fn an_export_without_tombstones_leaves_stored_facts_alone() {
    run(
        "older_shape",
        export_without_tombstones_leaves_stored_facts_alone,
    );
}

#[test]
fn malformed_tombstone_lines_are_refused_and_record_nothing() {
    run("malformed", malformed_tombstone_lines_record_nothing);
}

#[test]
fn a_tombstone_with_an_invalid_deleted_at_is_refused_and_not_recorded() {
    run(
        "invalid_deleted_at",
        invalid_deleted_at_is_refused_and_not_recorded,
    );
}

/// rightkit#2499: an agent source may spell its digest bare or with one `sha256:` prefix. The
/// spelling is kept, and any other digest is refused.
fn tagged_agent_source_digest_is_accepted(dir: &Path) -> Check {
    let target = open_store(dir, "sources")?;
    target
        .db
        .lock()
        .execute_batch(
            "CREATE TABLE cortex_agent_memory_source_v1 (
                 memory_id TEXT, request_id TEXT, repository_id TEXT, scope_id TEXT,
                 caller_id TEXT, raw_body BLOB, raw_sha256 TEXT, caller_input_json TEXT,
                 recorded_at_ms INTEGER)",
        )
        .map_err(|error| format!("create the agent source table: {error}"))?;
    let line = |name: &str, digest: String| -> Result<String, String> {
        let mut line: Value = serde_json::from_str(&memory_line(name, "abc", BEFORE_DELETE))
            .map_err(|error| error.to_string())?;
        line["provenance"]["agent_sources"] = json!([{
            "request_id": name, "repository_id": "repo", "scope_id": "qa",
            "caller_id": "agent", "raw_sha256": digest, "recorded_at_ms": 1
        }]);
        Ok(line.to_string())
    };
    let tagged = format!("sha256:{SHA256_ABC}");
    let outcomes = target.import_text(&lines(&[
        line("tagged", tagged.clone())?,
        line("twice", format!("sha256:{tagged}"))?,
        line("other", format!("sha256:{SHA256_EMPTY}"))?,
    ]))?;
    expect_outcomes(
        "tagged digests",
        &outcomes,
        &[
            "qa/tagged inserted",
            "qa/twice rejected agent_source_mismatch",
            "qa/other rejected agent_source_mismatch",
        ],
    )?;
    let stored: String = target
        .db
        .lock()
        .query_row(
            "SELECT group_concat(raw_sha256) FROM cortex_agent_memory_source_v1",
            [],
            |row| row.get(0),
        )
        .map_err(|error| format!("read the agent sources: {error}"))?;
    need_eq(stored, tagged, "stored digest spelling")
}

#[test]
fn an_agent_source_digest_may_carry_one_sha256_prefix() {
    run("tagged_digest", tagged_agent_source_digest_is_accepted);
}
