//! What a brief asks for: render groups, skipped items and the names of the files.

use std::path::Path;

use rightkit_contracts::types::content_brief::{ContentBrief, Deliverable};
use rightkit_contracts::types::delivery_envelope::Aspect;
use rightkit_contracts::Contract;
use rightkit_timeline::Preset;
use serde::Serialize;
use serde_json::{json, Value};

use crate::{io, BatchError, DeliveryConfig};

/// Brief platform id -> (render preset, QA preset).
pub const PLATFORM_PRESETS: &[(&str, &str, &str)] = &[
    ("youtube", "youtube", "youtube"),
    ("youtube_shorts", "reels", "shorts"),
    ("shorts", "reels", "shorts"),
    ("instagram_reels", "reels", "reels"),
    ("instagram", "reels", "reels"),
    ("reels", "reels", "reels"),
    ("tiktok", "tiktok", "tiktok"),
];

/// Longest form of a brief id inside a render name; `sanitize_out_name` allows 100 characters
/// for the whole name.
const NAME_ID_LEN: usize = 48;
const NAME_HASH_LEN: usize = 8;

/// Platforms that share a render and QA preset share one render.
pub(crate) struct Group {
    /// Render preset name (`rightkit_video_project::render::parse_preset`).
    pub preset: &'static str,
    pub qa_preset: &'static str,
    /// Names the render's files. The preset, or `<preset>-<qa preset>` when two groups render
    /// the same preset and would otherwise overwrite each other.
    pub label: String,
    pub platforms: Vec<String>,
}

pub(crate) struct Plan {
    pub groups: Vec<Group>,
    /// `(item, reason)` for everything that will not be produced.
    pub skipped: Vec<(String, &'static str)>,
}

pub(crate) fn enum_name<T: Serialize>(value: &T) -> String {
    serde_json::to_value(value)
        .ok()
        .and_then(|v| v.as_str().map(String::from))
        .unwrap_or_default()
}

pub(crate) fn plan_brief(
    config: &DeliveryConfig,
    brief: &ContentBrief,
) -> Result<Plan, BatchError> {
    let mut skipped = Vec::new();
    let mut wants_video = false;
    for deliverable in &brief.deliverables {
        if *deliverable == Deliverable::Video {
            wants_video = true;
        } else {
            skipped.push((
                format!("deliverable:{}", enum_name(deliverable)),
                config.not_produced,
            ));
        }
    }
    if !wants_video {
        return Err(BatchError::bad("brief requests no video deliverable"));
    }
    let mut groups: Vec<Group> = Vec::new();
    for platform in &brief.platforms {
        match config
            .platforms
            .iter()
            .find(|(id, _, _)| *id == platform.as_str())
        {
            Some(&(_, preset, qa_preset)) => {
                match groups
                    .iter_mut()
                    .find(|g| g.preset == preset && g.qa_preset == qa_preset)
                {
                    Some(group) => group.platforms.push(platform.clone()),
                    None => groups.push(Group {
                        preset,
                        qa_preset,
                        label: String::new(),
                        platforms: vec![platform.clone()],
                    }),
                }
            }
            None => skipped.push((format!("platform:{platform}"), config.unknown_platform)),
        }
    }
    if groups.is_empty() {
        return Err(BatchError::bad(config.no_platform));
    }
    let labels: Vec<String> = groups
        .iter()
        .map(|g| {
            if groups.iter().filter(|o| o.preset == g.preset).count() > 1 {
                format!("{}-{}", g.preset, g.qa_preset)
            } else {
                g.preset.to_string()
            }
        })
        .collect();
    for (group, label) in groups.iter_mut().zip(labels) {
        group.label = label;
    }
    Ok(Plan { groups, skipped })
}

pub(crate) fn skipped_json(plan: &Plan) -> Vec<Value> {
    plan.skipped
        .iter()
        .map(|(item, reason)| json!({"item": item, "reason": reason}))
        .collect()
}

pub(crate) fn plan_json(plan: &Plan) -> Value {
    json!({
        "renders": plan.groups.iter().map(|g| json!({
            "preset": g.preset,
            "qa_preset": g.qa_preset,
            "platforms": g.platforms,
        })).collect::<Vec<_>>(),
        "skipped": skipped_json(plan),
    })
}

pub(crate) fn load_brief(input: &Path) -> Result<ContentBrief, BatchError> {
    let text = std::fs::read_to_string(input)
        .map_err(|e| io(format!("reading {}", input.display()), e))?;
    rightkit_contracts::parse::<ContentBrief>(Contract::ContentBrief, &text)
        .map_err(|e| BatchError::bad(format!("invalid content brief {}: {e}", input.display())))
}

pub(crate) fn aspect(preset: Preset) -> Aspect {
    match preset {
        Preset::YouTube => Aspect::SixteenNine,
        Preset::Reels | Preset::TikTok => Aspect::NineSixteen,
        Preset::Square => Aspect::OneOne,
    }
}

/// The brief id as part of a file name, at most [`NAME_ID_LEN`] characters of `[A-Za-z0-9._-]`.
/// An id that had to be changed or cut ends in a hash of the whole id, so two briefs never render
/// over each other.
fn name_id(brief_id: &str) -> String {
    let safe: String = brief_id
        .chars()
        .map(|c| {
            if c.is_ascii_alphanumeric() || matches!(c, '.' | '_' | '-') {
                c
            } else {
                '_'
            }
        })
        .collect();
    if safe == brief_id && safe.len() <= NAME_ID_LEN {
        return safe;
    }
    let head: String = safe.chars().take(NAME_ID_LEN - NAME_HASH_LEN - 1).collect();
    let hash = rightkit_fs::digest::blake3_bytes(brief_id.as_bytes());
    format!("{head}-{}", &hash[..NAME_HASH_LEN])
}

/// `renders/<name>.mp4` stem.
pub(crate) fn out_name(brief: &ContentBrief, label: &str) -> String {
    format!(
        "brief-{}-r{}-{label}",
        name_id(&brief.brief_id),
        brief.revision
    )
}

/// `<briefId>-r<revision>-<label>-<first 12 hex of the output BLAKE3>`. The schema id pattern is
/// `^[A-Za-z0-9][A-Za-z0-9_.:-]{0,127}$`: the brief id already matches it and the suffix only
/// uses letters, digits and `-`, so the result is valid unless it exceeds 128 characters; then
/// the brief id (ASCII by pattern) is cut, deterministically, to make room for the suffix.
pub(crate) fn envelope_id(brief: &ContentBrief, label: &str, blake3_hex: &str) -> String {
    let suffix = format!("-r{}-{label}-{}", brief.revision, &blake3_hex[..12]);
    let keep = 128usize.saturating_sub(suffix.len());
    let id: String = brief.brief_id.chars().take(keep).collect();
    format!("{id}{suffix}")
}

#[cfg(test)]
mod tests {
    use super::name_id;

    #[test]
    fn ids_that_share_their_first_characters_get_different_names() {
        let shared = "a".repeat(60);
        let first = name_id(&format!("{shared}-one"));
        let second = name_id(&format!("{shared}-two"));
        assert_ne!(first, second);
        assert_eq!(first.len(), 48);
    }

    #[test]
    fn ids_that_differ_only_in_replaced_characters_get_different_names() {
        assert_ne!(name_id("show:1"), name_id("show_1"));
    }

    #[test]
    fn a_short_safe_id_is_used_as_it_is() {
        assert_eq!(name_id("brief-7.a_b"), "brief-7.a_b");
    }
}
