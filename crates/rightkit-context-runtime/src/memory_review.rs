use crate::memory_provenance::import_may_keep_producer;
use rightkit_fs::digest::sha256_bytes;
use rightkit_memory_store::neutral::{
    NeutralTombstone, NEUTRAL_FORMAT, NEUTRAL_FORMAT_DRAFT, NEUTRAL_TOMBSTONE_FORMAT,
};
use serde_json::{json, Value};
use std::collections::{BTreeMap, HashSet};
use std::io::Write;
use std::path::{Path, PathBuf};

pub const REVIEW_SCHEMA: &str = "membrane.memory.review_list.v1";

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Decision {
    Keep,
    Correct,
    Drop,
}

impl Decision {
    pub fn parse(word: &str) -> Option<Self> {
        match word.trim().to_ascii_lowercase().as_str() {
            "keep" => Some(Self::Keep),
            "correct" => Some(Self::Correct),
            "drop" => Some(Self::Drop),
            _ => None,
        }
    }

    pub fn word(self) -> &'static str {
        match self {
            Self::Keep => "keep",
            Self::Correct => "correct",
            Self::Drop => "drop",
        }
    }
}

pub fn default_input() -> PathBuf {
    crate::paths::state_root()
        .join("runtime")
        .join("membrane")
        .join("memory-return")
        .join("earlier-memories.neutral.jsonl")
}

pub fn default_output() -> PathBuf {
    default_input().with_file_name(format!(
        "approved-memories-{}.neutral.jsonl",
        crate::time::now_millis()
    ))
}

pub fn sidecar_for(input: &Path) -> PathBuf {
    let mut name = input.as_os_str().to_owned();
    name.push(".review.jsonl");
    PathBuf::from(name)
}

struct ExportRow {
    line: usize,
    raw: String,
    value: Value,
}

impl ExportRow {
    fn id(&self) -> &str {
        self.value["id"].as_str().unwrap_or_default()
    }

    fn content(&self) -> &str {
        self.value["content"].as_str().unwrap_or_default()
    }

    fn line_digest(&self) -> String {
        sha256_bytes(self.raw.as_bytes())
    }

    fn additional_bodies(&self) -> impl Iterator<Item = &str> {
        self.value["provenance"]["agent_sources"]
            .as_array()
            .into_iter()
            .flatten()
            .filter_map(|source| source["raw_body"].as_str())
            .filter(|body| *body != self.content())
    }

    fn decision<'a>(&self, decisions: &'a BTreeMap<String, Value>) -> Option<&'a Value> {
        decisions
            .get(self.id())
            .filter(|decision| match decision.get("reviewed_line_sha256") {
                Some(digest) => digest.as_str() == Some(self.line_digest().as_str()),
                None => self.additional_bodies().next().is_none(),
            })
    }

    fn problem(&self) -> Option<&'static str> {
        let content = self.content();
        if self.value["content_bytes"].as_u64() != Some(content.len() as u64) {
            return Some("content_bytes does not match the body");
        }
        let stored = self.value["content_sha256"].as_str().unwrap_or_default();
        if !sha256_bytes(content.as_bytes()).eq_ignore_ascii_case(stored) {
            return Some("content_sha256 does not match the body");
        }
        let producer = self.value["provenance"]["producer"]
            .as_str()
            .unwrap_or_default();
        if !import_may_keep_producer(producer) {
            return Some("its producer is in the reserved push: namespace");
        }
        None
    }
}

struct ReviewExport {
    memories: Vec<ExportRow>,
    tombstones: Vec<NeutralTombstone>,
}

fn read_export(path: &Path) -> Result<ReviewExport, String> {
    let text = std::fs::read_to_string(path)
        .map_err(|error| format!("read {}: {error}", path.display()))?;
    let mut rows = Vec::new();
    let mut tombstones = Vec::new();
    let mut seen = HashSet::new();
    for (index, raw) in text.lines().enumerate() {
        if raw.trim().is_empty() {
            continue;
        }
        let line = index + 1;
        let value: Value = serde_json::from_str(raw)
            .map_err(|error| format!("{} line {line}: not JSON: {error}", path.display()))?;
        let format = value["format"].as_str().unwrap_or_default();
        if format == NEUTRAL_TOMBSTONE_FORMAT {
            let tombstone: NeutralTombstone = serde_json::from_str(raw)
                .map_err(|error| format!("{} line {line}: {error}", path.display()))?;
            if tombstone.id.is_empty() || !seen.insert(tombstone.id.clone()) {
                return Err(format!(
                    "{} line {line}: missing or conflicting deletion id",
                    path.display()
                ));
            }
            tombstones.push(tombstone);
            continue;
        }
        if format != NEUTRAL_FORMAT && format != NEUTRAL_FORMAT_DRAFT {
            return Err(format!(
                "{} line {line}: format `{format}` is not a neutral memory export",
                path.display()
            ));
        }
        let id = value["id"]
            .as_str()
            .filter(|id| !id.is_empty())
            .ok_or_else(|| format!("{} line {line}: no id", path.display()))?;
        if value["content"].as_str().is_none() {
            return Err(format!("{} line {line}: no content", path.display()));
        }
        if !seen.insert(id.to_owned()) {
            return Err(format!(
                "{} line {line}: id `{id}` appears twice",
                path.display()
            ));
        }
        rows.push(ExportRow {
            line,
            raw: raw.to_owned(),
            value,
        });
    }
    Ok(ReviewExport {
        memories: rows,
        tombstones,
    })
}

fn read_sidecar(path: &Path) -> Result<BTreeMap<String, Value>, String> {
    let text = match std::fs::read_to_string(path) {
        Ok(text) => text,
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Ok(BTreeMap::new()),
        Err(error) => return Err(format!("read {}: {error}", path.display())),
    };
    let mut latest = BTreeMap::new();
    for (index, raw) in text.lines().enumerate() {
        if raw.trim().is_empty() {
            continue;
        }
        let line = index + 1;
        let value: Value = serde_json::from_str(raw)
            .map_err(|error| format!("{} line {line}: not JSON: {error}", path.display()))?;
        let id = value["id"].as_str().map(str::to_owned);
        let known = value["decision"]
            .as_str()
            .and_then(Decision::parse)
            .is_some();
        match id {
            Some(id) if known => {
                latest.insert(id, value);
            }
            _ => {
                return Err(format!(
                    "{} line {line}: not a review decision",
                    path.display()
                ));
            }
        }
    }
    Ok(latest)
}

fn item(row: &ExportRow, decision: Option<&Value>) -> Value {
    let value = &row.value;
    json!({
        "id": row.id(),
        "line": row.line,
        "scope": value["scope"],
        "tier": value["tier"],
        "name": value["name"],
        "content": row.content(),
        "additionalSourceBodies": row.additional_bodies().collect::<Vec<_>>(),
        "reviewedLineSha256": row.line_digest(),
        "contentBytes": value["content_bytes"],
        "keywords": value["keywords"],
        "created": value["created"],
        "state": value["state"],
        "producer": value["provenance"]["producer"],
        "authority": value["provenance"]["authority"],
        "score": value["usage"]["score"],
        "accessCount": value["usage"]["access_count"],
        "injectCount": value["usage"]["inject_count"],
        "problem": row.problem(),
        "decision": decision.map(|d| json!({
            "decision": d["decision"],
            "reason": d["reason"],
            "correctedContent": d["corrected_content"],
            "decidedAtMs": d["decided_at_ms"],
        })),
    })
}

pub fn list(input: &Path, sidecar: &Path) -> Result<Value, String> {
    let allowed = rightkit_memory_store::memdb::EARLIER_MEMORIES_RETURN;
    let import_note = if allowed {
        "C-M2 amendment A1 is signed: the prepared file may be imported."
    } else {
        "Importing into the live store waits for sign-off of C-M2 amendment A1. Your decisions are saved beside the export; nothing is written to the store."
    };
    if !input.exists() {
        return Ok(json!({
            "schema": REVIEW_SCHEMA,
            "available": false,
            "reason": format!("no export of the earlier memories at {}", input.display()),
            "input": input,
            "sidecar": sidecar,
            "total": 0,
            "importAllowed": allowed,
            "importNote": import_note,
            "items": [],
        }));
    }
    let export = read_export(input)?;
    let rows = export.memories;
    let decisions = read_sidecar(sidecar)?;
    let (mut keep, mut correct, mut drop_count) = (0usize, 0usize, 0usize);
    let mut items = Vec::with_capacity(rows.len());
    for row in &rows {
        let decision = row.decision(&decisions);
        match decision.and_then(|d| d["decision"].as_str()) {
            Some("keep") => keep += 1,
            Some("correct") => correct += 1,
            Some("drop") => drop_count += 1,
            _ => {}
        }
        items.push(item(row, decision));
    }
    Ok(json!({
        "schema": REVIEW_SCHEMA,
        "available": true,
        "reason": null,
        "input": input,
        "sidecar": sidecar,
        "total": rows.len(),
        "tombstones": export.tombstones.len(),
        "keep": keep,
        "correct": correct,
        "drop": drop_count,
        "undecided": rows.len() - keep - correct - drop_count,
        "importAllowed": allowed,
        "importNote": import_note,
        "items": items,
    }))
}

pub fn decide(
    input: &Path,
    sidecar: &Path,
    id: &str,
    decision: Decision,
    reason: Option<&str>,
    corrected: Option<&str>,
    reviewed_line_sha256: Option<&str>,
) -> Result<Value, String> {
    let rows = read_export(input)?.memories;
    let row = rows
        .iter()
        .find(|row| row.id() == id)
        .ok_or_else(|| format!("no memory `{id}` in {}", input.display()))?;
    let digest = row.line_digest();
    if let Some(expected) = reviewed_line_sha256 {
        if expected != digest {
            return Err("the memory changed since review. Reload it before deciding".into());
        }
    } else if row.additional_bodies().next().is_some() {
        return Err("review the additional source text and pass --reviewed-line-sha256".into());
    }
    let corrected = match (decision, corrected) {
        (Decision::Correct, Some(text)) if !text.trim().is_empty() => Some(text),
        (Decision::Correct, _) => return Err("correct needs the corrected text, not blank".into()),
        (_, Some(_)) => return Err(format!("{} takes no corrected text", decision.word())),
        (_, None) => None,
    };
    if corrected == Some(row.content()) {
        return Err("the corrected text is the original: keep it instead".into());
    }
    let line = json!({
        "id": id,
        "reviewed_line_sha256": digest,
        "decision": decision.word(),
        "reason": reason.map(str::trim).filter(|reason| !reason.is_empty()),
        "corrected_content": corrected,
        "corrected_from_sha256": corrected.map(|_| sha256_bytes(row.content().as_bytes())),
        "decided_at_ms": crate::time::now_millis() as u64,
    });
    let mut file = std::fs::OpenOptions::new()
        .create(true)
        .append(true)
        .open(sidecar)
        .map_err(|error| format!("open {}: {error}", sidecar.display()))?;
    let mut text = line.to_string();
    text.push('\n');
    file.write_all(text.as_bytes())
        .and_then(|()| file.sync_all())
        .map_err(|error| format!("write {}: {error}", sidecar.display()))?;
    Ok(json!({ "id": id, "decision": decision.word(), "sidecar": sidecar }))
}

fn corrected_line(row: &ExportRow, text: &str) -> String {
    let mut value = row.value.clone();
    value["content"] = json!(text);
    value["content_bytes"] = json!(text.len());
    value["content_sha256"] = json!(sha256_bytes(text.as_bytes()));
    value["provenance"]["agent_sources"] = json!([]);
    value.to_string()
}

pub fn prepare(input: &Path, sidecar: &Path, output: &Path) -> Result<Value, String> {
    let export = read_export(input)?;
    let decisions = read_sidecar(sidecar)?;
    let file = std::fs::OpenOptions::new()
        .write(true)
        .create_new(true)
        .open(output)
        .map_err(|error| format!("create {}: {error}", output.display()))?;
    let mut out = std::io::BufWriter::new(file);
    let (mut kept, mut corrected, mut dropped, mut undecided) = (0usize, 0usize, 0usize, 0usize);
    let mut skipped = Vec::new();
    for row in &export.memories {
        let Some(decision) = row.decision(&decisions) else {
            undecided += 1;
            continue;
        };
        let word = decision["decision"].as_str().unwrap_or_default();
        if word == "drop" {
            dropped += 1;
            continue;
        }
        if let Some(problem) = row.problem() {
            skipped.push(json!({ "id": row.id(), "reason": problem }));
            continue;
        }
        let line = if word == "correct" {
            match decision["corrected_content"]
                .as_str()
                .filter(|text| !text.trim().is_empty())
            {
                Some(text) => corrected_line(row, text),
                None => {
                    skipped.push(json!({
                        "id": row.id(),
                        "reason": "the correct decision has no text",
                    }));
                    continue;
                }
            }
        } else {
            row.raw.clone()
        };
        writeln!(out, "{line}").map_err(|error| {
            format!(
                "write {}: {error} (a partial file may remain; it is not removed)",
                output.display()
            )
        })?;
        if word == "correct" {
            corrected += 1;
        } else {
            kept += 1;
        }
    }
    for tombstone in &export.tombstones {
        serde_json::to_writer(&mut out, tombstone).map_err(|error| error.to_string())?;
        writeln!(out).map_err(|error| format!("write {}: {error}", output.display()))?;
    }
    out.flush().map_err(|error| {
        format!(
            "write {}: {error} (a partial file may remain; it is not removed)",
            output.display()
        )
    })?;
    let allowed = rightkit_memory_store::memdb::EARLIER_MEMORIES_RETURN;
    Ok(json!({
        "output": output,
        "written": kept + corrected,
        "tombstones": export.tombstones.len(),
        "keep": kept,
        "correct": corrected,
        "drop": dropped,
        "undecided": undecided,
        "skipped": skipped,
        "importAllowed": allowed,
        "next": if allowed {
            "membrane memory import-neutral <output> --confirm-a1"
        } else {
            "the import waits for sign-off of C-M2 amendment A1"
        },
    }))
}
