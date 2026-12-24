//! Typed, read-only views of a channel recipe body and of a project's own recipe, used to validate
//! them.
//!
//! The view exists only to be checked. It is never serialised back: a recipe's stored
//! `body` stays the untyped `Map<String, Value>` and `body_blake3` is the canonical hash of
//! that map, so typing the body cannot reorder, rename, drop or default a key and cannot
//! change the identity of a recipe already saved. Unknown keys are kept in `extra` (and
//! never refused) so a newer build's keys survive an older one.
//!
//! Allowed values come from the code that consumes them at render time: cut presets (`tight`,
//! `natural`, `punchy`), formats (`16:9`, `9:16`, `1:1`), colour ids from `rightkit_color::preset`,
//! audio ids from `rightkit_audio::Preset::builtin`, caption styles from the
//! `rightkit_captions::StyleCatalog` the host passes (its shipped styles plus any library styles).

use std::collections::BTreeMap;
use std::path::Path;

use rightkit_captions::StyleCatalog;
use rightkit_fs::{fold_path_text, is_network_text};
use serde::de::DeserializeOwned;
use serde::Deserialize;
use serde_json::{Map, Value};

use crate::render::{format_preset, FORMATS};
use crate::ProjectError;

pub(crate) const CUT_PRESETS: &[&str] = &["tight", "natural", "punchy"];

/// Project settings keys that change a render's finishing (colour, audio, captions): what a saved
/// recipe captures and clears, and what render resume and batch pins compare.
pub const FINISHING_KEYS: &[&str] = &[
    "caption_style",
    "burn_captions",
    "color_preset",
    "lut_path",
    "lut_intensity",
    "match_shots",
    "grade",
    "grade_by_source",
    "audio_preset",
];

/// Every body key a build reads, each optional and typed; anything else lands in `extra`.
// Fields exist so a wrong type is refused; validation does not read every one of them.
#[allow(dead_code)]
#[derive(Debug, Deserialize)]
struct ChannelRecipe {
    style: Option<String>,
    formats: Option<Vec<String>>,
    captions: Option<Captions>,
    finish: Option<Finish>,
    music: Option<String>,
    music_level: Option<f64>,
    caption_style: Option<String>,
    color_preset: Option<String>,
    audio_preset: Option<String>,
    lut_path: Option<String>,
    lut_intensity: Option<f64>,
    match_shots: Option<bool>,
    burn_captions: Option<bool>,
    grade: Option<Value>,
    #[serde(flatten)]
    extra: BTreeMap<String, Value>,
}

/// `captions`: a plain on/off flag, or an object with `on` / `enabled` and a `style`.
#[allow(dead_code)]
#[derive(Debug, Deserialize)]
#[serde(untagged)]
enum Captions {
    Flag(bool),
    Spec(CaptionsSpec),
}

#[allow(dead_code)]
#[derive(Debug, Deserialize)]
struct CaptionsSpec {
    on: Option<bool>,
    enabled: Option<bool>,
    style: Option<String>,
    #[serde(flatten)]
    extra: BTreeMap<String, Value>,
}

#[allow(dead_code)]
#[derive(Debug, Deserialize)]
struct Finish {
    audio: Option<String>,
    color: Option<String>,
    lut_path: Option<String>,
    lut_intensity: Option<f64>,
    match_shots: Option<bool>,
    music: Option<String>,
    music_level: Option<f64>,
    #[serde(flatten)]
    extra: BTreeMap<String, Value>,
}

const KNOWN_KEYS: &[&str] = &[
    "style",
    "formats",
    "captions",
    "finish",
    "music",
    "music_level",
    "caption_style",
    "color_preset",
    "audio_preset",
    "lut_path",
    "lut_intensity",
    "match_shots",
    "burn_captions",
    "grade",
];

/// The typed view of `map`, or an error naming the first known key with the wrong type.
fn typed<T: DeserializeOwned>(
    map: &Map<String, Value>,
    keys: &[&str],
    name: &str,
    broken: &str,
) -> Result<T, String> {
    let e = match serde_json::from_value::<T>(Value::Object(map.clone())) {
        Ok(typed) => return Ok(typed),
        Err(e) => e,
    };
    for key in keys {
        let Some(value) = map.get(*key) else {
            continue;
        };
        let mut one = Map::new();
        one.insert((*key).to_string(), value.clone());
        if let Err(e) = serde_json::from_value::<T>(Value::Object(one)) {
            return Err(format!("{name}.{key} has the wrong type ({e}): {value}"));
        }
    }
    Err(format!("{name} {broken}: {e}"))
}

fn list(items: impl IntoIterator<Item = impl AsRef<str>>) -> String {
    items
        .into_iter()
        .map(|i| i.as_ref().to_string())
        .collect::<Vec<_>>()
        .join(", ")
}

fn caption_style(catalog: &StyleCatalog, key: &str, id: &str) -> Result<(), String> {
    if catalog.get(id).is_some() {
        return Ok(());
    }
    Err(format!(
        "{key} {id:?} is not a caption style: expected {}",
        list(catalog.styles.iter().map(|s| s.id.as_str()))
    ))
}

fn colour(key: &str, id: &str) -> Result<(), String> {
    if id.is_empty() || id == "custom" || rightkit_color::preset(id).is_some() {
        return Ok(());
    }
    let ids = rightkit_color::presets().into_iter().map(|p| p.id);
    Err(format!(
        "{key} {id:?} is not a colour preset: expected an empty string (none), custom or {}",
        list(ids)
    ))
}

fn audio(key: &str, id: &str) -> Result<(), String> {
    if id.is_empty() || rightkit_audio::Preset::builtin(id).is_ok() {
        return Ok(());
    }
    Err(format!(
        "{key} {id:?} is not an audio preset: expected an empty string (none) or {}",
        list(rightkit_audio::Preset::builtin_names())
    ))
}

/// A recipe travels between projects and computers. Reading a LUT from a network share would send
/// the person's sign-in to whoever serves it.
fn local_lut(key: &str, path: &str) -> Result<(), String> {
    if is_network_text(&fold_path_text(path)) {
        return Err(format!(
            "{key} {path:?} is a network path: copy the .cube file to this computer"
        ));
    }
    Ok(())
}

fn intensity(key: &str, value: f64) -> Result<(), String> {
    if (0.0..=100.0).contains(&value) {
        return Ok(());
    }
    Err(format!(
        "{key} {value} is out of range: expected a number from 0 to 100"
    ))
}

pub(crate) fn music_level(key: &str, value: f64) -> Result<(), String> {
    if value <= 0.0 {
        return Ok(());
    }
    Err(format!(
        "{key} {value} is above 0: expected a level in dB under the mix, 0 or less"
    ))
}

/// Checks a body against what a render will accept, with `styles` as the caption styles in force.
/// Unknown keys are not an error.
pub fn validate(body: &Map<String, Value>, styles: &StyleCatalog) -> Result<(), String> {
    let recipe: ChannelRecipe = typed(body, KNOWN_KEYS, "body", "has the wrong shape")?;
    let finish = recipe.finish.as_ref();

    if let Some(style) = &recipe.style {
        if !CUT_PRESETS.contains(&style.as_str()) {
            return Err(format!(
                "body.style {style:?} is not an edit preset: expected {}",
                list(CUT_PRESETS)
            ));
        }
    }
    for format in recipe.formats.iter().flatten() {
        if !FORMATS.contains(&format.as_str()) {
            return Err(format!(
                "body.formats entry {format:?} is not a supported format: expected {}",
                list(FORMATS)
            ));
        }
    }
    if let Some(Captions::Spec(spec)) = &recipe.captions {
        if let Some(style) = &spec.style {
            caption_style(styles, "body.captions.style", style)?;
        }
    }
    if let Some(id) = &recipe.caption_style {
        caption_style(styles, "body.caption_style", id)?;
    }

    if let Some(id) = &recipe.color_preset {
        colour("body.color_preset", id)?;
    }
    if let Some(id) = finish.and_then(|f| f.color.as_ref()) {
        colour("body.finish.color", id)?;
    }
    // Rendering reads the flat key first and falls back to `finish`, so that order decides
    // which colour id and which LUT path are in force.
    let effective_colour = recipe
        .color_preset
        .as_deref()
        .or_else(|| finish.and_then(|f| f.color.as_deref()));
    let effective_lut = recipe
        .lut_path
        .as_deref()
        .or_else(|| finish.and_then(|f| f.lut_path.as_deref()))
        .filter(|p| !p.is_empty());
    if effective_colour == Some("custom") && effective_lut.is_none() {
        return Err(
            "colour \"custom\" needs a .cube file: set body.lut_path or body.finish.lut_path"
                .to_string(),
        );
    }

    if let Some(path) = &recipe.lut_path {
        local_lut("body.lut_path", path)?;
    }
    if let Some(path) = finish.and_then(|f| f.lut_path.as_ref()) {
        local_lut("body.finish.lut_path", path)?;
    }

    if let Some(id) = &recipe.audio_preset {
        audio("body.audio_preset", id)?;
    }
    if let Some(id) = finish.and_then(|f| f.audio.as_ref()) {
        audio("body.finish.audio", id)?;
    }

    if let Some(v) = recipe.lut_intensity {
        intensity("body.lut_intensity", v)?;
    }
    if let Some(v) = finish.and_then(|f| f.lut_intensity) {
        intensity("body.finish.lut_intensity", v)?;
    }
    if let Some(v) = recipe.music_level {
        music_level("body.music_level", v)?;
    }
    if let Some(v) = finish.and_then(|f| f.music_level) {
        music_level("body.finish.music_level", v)?;
    }
    Ok(())
}

/// Keys of the per-project recipe (`settings.json` → `recipe`) that `recipe.run` reads.
const PROJECT_KEYS: &[&str] = &[
    "style",
    "formats",
    "sources",
    "captions",
    "language",
    "music",
    "music_level",
    "finish",
    "opening",
    "end_card",
];

/// The per-project recipe, typed for the keys `recipe.run` reads. A checked view only: the stored
/// value is never rewritten, and unknown keys are never refused, so a newer build's keys survive
/// an older one.
#[derive(Debug, Default, Deserialize)]
pub struct ProjectRecipe {
    pub style: Option<String>,
    pub formats: Option<Vec<String>>,
    pub sources: Option<Vec<String>>,
    captions: Option<Captions>,
    /// Speech language for transcription (e.g. "en"). A source whose stored transcript names a
    /// different language is transcribed again.
    pub language: Option<String>,
    pub music: Option<String>,
    pub music_level: Option<f64>,
    pub finish: Option<ProjectFinish>,
    /// A card before the cut programme.
    pub opening: Option<Card>,
    /// A card after the cut programme.
    pub end_card: Option<Card>,
}

#[derive(Debug, Deserialize)]
pub struct ProjectFinish {
    pub music: Option<String>,
    pub music_level: Option<f64>,
    /// Unknown keys. Flattening also makes this an object only, never an array.
    #[serde(flatten)]
    pub extra: BTreeMap<String, Value>,
}

/// An opening or end card: a solid colour with `text` centred on it for `duration_ms`.
/// `colour` is `#RRGGBB`. `audio` is `silence` (default) or `bed`, where the music bed runs
/// through the card.
#[derive(Debug, Deserialize)]
pub struct Card {
    pub text: String,
    pub duration_ms: u64,
    pub colour: Option<String>,
    pub audio: Option<String>,
    /// Unknown keys. Flattening also makes this an object only, never an array.
    #[serde(flatten)]
    pub extra: BTreeMap<String, Value>,
}

/// The typed view of a project's stored recipe. An absent or null recipe is an empty one; a
/// non-object recipe, or a known key of the wrong type or value, is refused naming the key.
/// `dir` is the project whose own caption styles count; `library` is asked only for a style
/// that neither the project nor the shipped styles hold.
pub fn project_recipe(
    recipe: &Value,
    dir: Option<&Path>,
    library: impl FnOnce() -> Result<StyleCatalog, ProjectError>,
    max_card_ms: u64,
) -> Result<ProjectRecipe, ProjectError> {
    let bad = ProjectError::BadInput;
    let object = match recipe {
        Value::Null => return Ok(ProjectRecipe::default()),
        Value::Object(map) => map,
        other => return Err(bad(format!("recipe must be an object, got {other}"))),
    };
    let view: ProjectRecipe = typed(object, PROJECT_KEYS, "recipe", "is malformed").map_err(bad)?;
    if let Some(Captions::Spec(spec)) = &view.captions {
        if let Some(style) = spec.style.as_deref().filter(|s| !s.is_empty()) {
            let styles = match dir {
                Some(dir) => StyleCatalog::with_project(dir).map_err(bad)?,
                None => StyleCatalog::builtin(),
            };
            if styles.get(style).is_none() && library()?.get(style).is_none() {
                return Err(bad(format!(
                    "recipe.captions.style {style:?} is not a caption style"
                )));
            }
        }
    }
    if let Some(language) = &view.language {
        if language.trim().is_empty() {
            return Err(bad(
                "recipe.language is empty: name a language such as \"en\"".into(),
            ));
        }
    }
    if let Some(style) = &view.style {
        if !CUT_PRESETS.contains(&style.as_str()) {
            return Err(bad(format!(
                "recipe.style {style:?} is not an edit preset: expected tight, natural or punchy"
            )));
        }
    }
    if let Some(formats) = &view.formats {
        if formats.is_empty() {
            return Err(bad(
                "recipe.formats is empty: name at least one of 16:9, 9:16 or 1:1".into(),
            ));
        }
        for format in formats {
            if format_preset(format).is_err() {
                return Err(bad(format!(
                    "recipe.formats {format:?} has no render preset: 16:9, 9:16 and 1:1 are supported"
                )));
            }
        }
    }
    for (key, card) in [("opening", &view.opening), ("end_card", &view.end_card)] {
        if let Some(card) = card {
            check_card(key, card, max_card_ms).map_err(bad)?;
        }
    }
    Ok(view)
}

/// Refuses a card that cannot render: blank text, no time, an unknown audio mode, or a colour
/// that is not `#RRGGBB`.
fn check_card(key: &str, card: &Card, max_ms: u64) -> Result<(), String> {
    if card.text.trim().is_empty() {
        return Err(format!("recipe.{key}.text is blank"));
    }
    if card.duration_ms == 0 || card.duration_ms > max_ms {
        return Err(format!(
            "recipe.{key}.duration_ms must be between 1 and {max_ms}"
        ));
    }
    match card.audio.as_deref().unwrap_or("silence") {
        "silence" | "bed" => {}
        other => {
            return Err(format!(
                "recipe.{key}.audio {other:?} is not silence or bed"
            ))
        }
    }
    if let Some(colour) = card.colour.as_deref() {
        let hex = colour
            .strip_prefix('#')
            .is_some_and(|h| h.len() == 6 && h.chars().all(|c| c.is_ascii_hexdigit()));
        if !hex {
            return Err(format!("recipe.{key}.colour must be #RRGGBB"));
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn body(v: Value) -> Map<String, Value> {
        v.as_object().cloned().unwrap_or_default()
    }

    #[test]
    fn a_lut_on_the_network_is_refused() {
        let styles = StyleCatalog::builtin();
        for path in [
            r"\\host\share\a.cube",
            "//host/share/a.cube",
            r"\\?\UNC\host\share\a.cube",
        ] {
            for refused in [
                body(json!({"lut_path": path})),
                body(json!({"finish": {"lut_path": path}})),
            ] {
                assert!(validate(&refused, &styles)
                    .unwrap_err()
                    .contains("network path"));
            }
        }
        let local = body(json!({"lut_path": r"C:\luts\a.cube"}));
        assert!(validate(&local, &styles).is_ok());
    }

    #[test]
    fn a_card_or_finish_written_as_an_array_is_refused() {
        for (key, value) in [
            ("opening", json!(["Hello", 1000, null, null])),
            ("end_card", json!(["Bye", 1000, null, null])),
            ("finish", json!(["bed", -24.0])),
        ] {
            let mut recipe = Map::new();
            recipe.insert(key.to_string(), value);
            let refused = project_recipe(
                &Value::Object(recipe),
                None,
                || Ok(StyleCatalog::builtin()),
                600_000,
            );
            assert!(refused.unwrap_err().to_string().contains(key));
        }
    }

    #[test]
    fn a_plain_body_and_unknown_keys_pass() {
        let styles = StyleCatalog::builtin();
        let ok = body(json!({"style": "natural", "formats": ["9:16"], "future_key": 1}));
        assert!(validate(&ok, &styles).is_ok());
    }

    #[test]
    fn wrong_values_are_refused_by_key() {
        let styles = StyleCatalog::builtin();
        let bad_style = body(json!({"style": "frantic"}));
        assert!(validate(&bad_style, &styles)
            .unwrap_err()
            .contains("body.style"));
        let bad_format = body(json!({"formats": ["4:3"]}));
        assert!(validate(&bad_format, &styles)
            .unwrap_err()
            .contains("body.formats"));
        let bad_caption = body(json!({"caption_style": "no-such-style"}));
        assert!(validate(&bad_caption, &styles)
            .unwrap_err()
            .contains("caption style"));
        let bad_type = body(json!({"music_level": "loud"}));
        assert!(validate(&bad_type, &styles)
            .unwrap_err()
            .contains("music_level"));
        let custom = body(json!({"color_preset": "custom"}));
        assert!(validate(&custom, &styles).unwrap_err().contains(".cube"));
    }
}
