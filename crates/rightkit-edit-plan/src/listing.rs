//! `editplan.list`: the editorial plans stored in a project (`analysis/editplan-*.json`, written
//! by the automatic edit), with every item and take mapped through the live clip ranges, so a
//! review screen can show what an applied edit did and seek to each change. Nothing here writes.
//!
//! Requires the `engine-commands` feature.

use std::path::Path;

use rightkit_video_project::engine::{analysis_dir, clip_ranges, read_json, ClipRange};
use rightkit_video_project::{Access, Project, ProjectError};
use serde_json::{json, Value};

/// Output ranges (ms) covering a source window, plus the seek position to use
/// when the window was cut (the output point where it used to sit).
fn map_out(ranges: &[ClipRange], start_ms: i64, end_ms: i64) -> (Vec<Value>, u64) {
    let (a, b) = (start_ms.max(0) as u64, end_ms.max(0) as u64);
    let mut out = Vec::new();
    for r in ranges {
        let lo = a.max(r.in_ms);
        let hi = b.min(r.out_ms);
        if hi > lo {
            out.push(json!({
                "start_ms": r.out_off_ms + (lo - r.in_ms),
                "end_ms": r.out_off_ms + (hi - r.in_ms),
            }));
        }
    }
    // Seek hint for spans no longer placed: the output position of the first
    // kept range starting at/after the window, else the timeline's end.
    let at = if let Some(first) = out.first() {
        first["start_ms"].as_u64().unwrap_or(0)
    } else {
        ranges
            .iter()
            .find(|r| r.in_ms >= b)
            .map(|r| r.out_off_ms)
            .or_else(|| ranges.last().map(|r| r.out_off_ms + (r.out_ms - r.in_ms)))
            .unwrap_or(0)
    };
    (out, at)
}

/// Adds `out` and `at_ms` to one plan entry from its `start_ms` and `end_ms`.
fn place(entry: &mut Value, ranges: &[ClipRange]) {
    let (s, e) = (
        entry.get("start_ms").and_then(Value::as_i64).unwrap_or(0),
        entry.get("end_ms").and_then(Value::as_i64).unwrap_or(0),
    );
    let (out, at) = map_out(ranges, s, e);
    entry["out"] = json!(out);
    entry["at_ms"] = json!(at);
}

/// `editplan.list {dir}` — every stored edit plan, items and takes mapped
/// through the live timeline. `out` lists the output ranges a source window
/// still occupies; empty means the change is already cut (applied auto-tier
/// items) or unplaced. `at_ms` is the output position to seek to either way.
pub fn m_editplan_list(dir: &Path) -> Result<Value, ProjectError> {
    let p = Project::open(dir, Access::Read)?;
    let tl = p.timeline();
    let ranges = clip_ranges(tl);
    let adir = analysis_dir(dir);
    let mut plans = Vec::new();
    if adir.is_dir() {
        let mut files: Vec<_> = std::fs::read_dir(&adir)
            .map_err(|e| ProjectError::io(format!("reading {}", adir.display()), e))?
            .filter_map(|e| e.ok())
            .map(|e| e.path())
            .filter(|f| {
                f.file_name()
                    .and_then(|n| n.to_str())
                    .map(|n| n.starts_with("editplan-") && n.ends_with(".json"))
                    .unwrap_or(false)
            })
            .collect();
        files.sort();
        for f in files {
            // A plan file that exists but fails to parse is a hard error —
            // a review screen never shows partial editorial evidence.
            let mut plan: Value = read_json(&f)?;
            if !plan.is_object() {
                return Err(ProjectError::Corrupt(format!(
                    "{}: plan must be a JSON object",
                    f.display()
                )));
            }
            let source = plan
                .get("source_blake3")
                .and_then(Value::as_str)
                .unwrap_or("")
                .to_string();
            let empty: &[ClipRange] = &[];
            let rs = ranges.get(&source).map(Vec::as_slice).unwrap_or(empty);
            if let Some(items) = plan.get_mut("items").and_then(Value::as_array_mut) {
                for item in items.iter_mut() {
                    place(item, rs);
                }
            }
            if let Some(groups) = plan.get_mut("take_groups").and_then(Value::as_array_mut) {
                for group in groups.iter_mut() {
                    if let Some(takes) = group.get_mut("takes").and_then(Value::as_array_mut) {
                        for take in takes.iter_mut() {
                            place(take, rs);
                        }
                    }
                }
            }
            plans.push(plan);
        }
    }
    Ok(json!({
        "status": "ok",
        "plans": plans,
    }))
}

#[cfg(test)]
mod tests {
    use rightkit_video_project::engine::ClipRange;
    use serde_json::json;

    use super::map_out;

    fn kept(in_ms: u64, out_ms: u64, out_off_ms: u64) -> ClipRange {
        ClipRange {
            clip_id: "c".to_string(),
            video: true,
            in_ms,
            out_ms,
            out_off_ms,
        }
    }

    #[test]
    fn a_placed_window_maps_to_output_time_and_a_cut_one_seeks_to_where_it_was() {
        let ranges = [kept(0, 1_000, 0), kept(2_000, 3_000, 1_000)];
        let (out, at) = map_out(&ranges, 2_500, 4_000);
        assert_eq!(out, vec![json!({"start_ms": 1_500, "end_ms": 2_000})]);
        assert_eq!(at, 1_500);
        assert_eq!(map_out(&ranges, 1_200, 1_800), (Vec::new(), 1_000));
        assert_eq!(map_out(&ranges, 3_500, 3_600), (Vec::new(), 2_000));
    }
}
