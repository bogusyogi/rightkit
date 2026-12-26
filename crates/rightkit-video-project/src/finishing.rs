//! Which finishing settings are in force for a project and, with the `engine-commands` feature,
//! the filters and encoder arguments they turn into.
//!
//! One precedence for colour, audio, LUT and caption style: project setting > project recipe >
//! app-wide setting.

use std::path::{Path, PathBuf};

use serde_json::{Map, Value};

use crate::render::EncoderChoice;
use crate::ProjectError;

#[cfg(feature = "engine-commands")]
mod post;
#[cfg(feature = "engine-commands")]
pub(crate) use post::parse_stored_grade;
#[cfg(feature = "engine-commands")]
pub use post::{
    automatic_framing, framing_auto_approves, saved_encoder, FinishRequest, Finishing, OneSource,
    PostFinish,
};

/// The value a project's saved recipe supplies for one finishing key. Recipe `finish` holds
/// colour, audio, LUT and match settings; recipe `captions` holds the caption style and the burn
/// decision (`bool`, or `{on}` / `{enabled}`).
fn recipe_value(recipe: Option<&Value>, key: &str) -> Option<Value> {
    let finish = recipe.and_then(|r| r.get("finish"));
    let captions = recipe.and_then(|r| r.get("captions"));
    let value: Option<Value> = match key {
        "color_preset" => finish.and_then(|f| f.get("color")).cloned(),
        "audio_preset" => finish.and_then(|f| f.get("audio")).cloned(),
        "lut_path" | "lut_intensity" | "match_shots" => finish.and_then(|f| f.get(key)).cloned(),
        "caption_style" => captions
            .and_then(|c| c.get("style"))
            .filter(|s| s.as_str().is_some_and(|s| !s.is_empty()))
            .cloned(),
        "burn_captions" => captions.and_then(recipe_burn).map(Value::Bool),
        _ => None,
    };
    value.filter(|v| !v.is_null())
}

fn recipe_burn(captions: &Value) -> Option<bool> {
    captions.as_bool().or_else(|| {
        captions
            .get("on")
            .or_else(|| captions.get("enabled"))
            .and_then(Value::as_bool)
    })
}

/// Fills each unset `app_wide_keys` entry of a project's `settings` from the first layer that
/// holds it: the project's saved recipe, then the `app`-wide settings. A project's own top-level
/// value is never replaced, and no other key is resolved.
pub fn resolve_finishing(
    settings: &mut Map<String, Value>,
    app: &Map<String, Value>,
    app_wide_keys: &[&str],
) {
    let recipe = settings.get("recipe").cloned();
    for key in app_wide_keys {
        if settings.get(*key).is_some_and(|v| !v.is_null()) {
            continue;
        }
        let value = recipe_value(recipe.as_ref(), key)
            .or_else(|| app.get(*key).filter(|v| !v.is_null()).cloned());
        if let Some(value) = value {
            settings.insert((*key).to_string(), value);
        }
    }
}

/// Where the chain `colour.chain` builds for `project` is saved: the cache folder under the
/// application's own `app_cache`, and the id that keys this project in it. The saved chain is
/// FFmpeg filter text and a project (an imported bundle) can carry any file in its own folder, so
/// it is never written to or read from there.
pub fn saved_chain_location(app_cache: &Path, project: &Path) -> (PathBuf, String) {
    let project = std::fs::canonicalize(project).unwrap_or_else(|_| project.to_path_buf());
    (
        app_cache.join("colour-chains"),
        rightkit_fs::digest::blake3_bytes(project.as_os_str().as_encoded_bytes()),
    )
}

/// The caption look in force for a resolved settings object: `caption_style`, else the recipe's
/// `captions.style`, empty meaning unset.
pub fn caption_style_in_force(settings: &Map<String, Value>) -> Option<String> {
    settings
        .get("caption_style")
        .and_then(Value::as_str)
        .or_else(|| {
            settings
                .get("recipe")
                .and_then(|r| r.get("captions"))
                .and_then(|c| c.get("style"))
                .and_then(Value::as_str)
        })
        .filter(|s| !s.is_empty())
        .map(String::from)
}

/// The one rule for whether a render burns captions: an explicit top-level `burn_captions` bool
/// wins; otherwise the recipe's `captions` decides; otherwise on. Every render kind calls this, so
/// they cannot disagree.
pub fn captions_burn(settings: &Map<String, Value>) -> bool {
    if let Some(explicit) = settings.get("burn_captions").and_then(Value::as_bool) {
        return explicit;
    }
    settings
        .get("recipe")
        .and_then(|r| r.get("captions"))
        .and_then(recipe_burn)
        .unwrap_or(true)
}

/// Whether a render lays a room-tone bed in its cut gaps: only a `room_tone` of `true` turns it on.
pub fn room_tone_on(settings: &Map<String, Value>) -> bool {
    settings
        .get("room_tone")
        .and_then(Value::as_bool)
        .unwrap_or(false)
}

/// The export encoder one settings object asks for; `None` when it says nothing. A value this
/// build no longer has (the retired software encoder) is `auto`.
pub fn encoder_setting(settings: &Map<String, Value>) -> Option<EncoderChoice> {
    match settings.get("encoder") {
        Some(Value::String(v)) if !v.is_empty() => {
            Some(EncoderChoice::parse(v).unwrap_or(EncoderChoice::Auto))
        }
        _ => None,
    }
}

/// Whether one settings object asks for framing to be approved automatically; `None` when it says
/// nothing (null clears an override).
pub fn framing_setting(settings: &Map<String, Value>) -> Result<Option<bool>, ProjectError> {
    match settings.get("framing_approval").filter(|v| !v.is_null()) {
        Some(Value::String(v)) if v == "auto" => Ok(Some(true)),
        Some(Value::String(v)) if v == "review" => Ok(Some(false)),
        Some(_) => Err(ProjectError::BadInput(
            "framing_approval must be review or auto".into(),
        )),
        None => Ok(None),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn object(v: Value) -> Map<String, Value> {
        v.as_object().cloned().expect("an object")
    }

    #[cfg(feature = "engine-commands")]
    #[test]
    fn framing_is_approved_as_the_settings_say_and_never_on_a_dry_run() {
        let tmp = tempfile::tempdir().expect("a temp dir");
        let suite = rightkit_roots::Suite::per_run_temp("video-project-framing").expect("a suite");
        let app = suite.app_root("app").expect("an app root");
        let app_settings = app.path("settings.json").expect("the app settings");
        let env = rightkit_engine_host::env::Env::new("windows", None, app, None);
        let approves =
            |dry_run| framing_auto_approves(tmp.path(), &env, dry_run).expect("readable settings");
        let save = |path: &Path, value: &str| {
            let body = json!({"framing_approval": value}).to_string();
            std::fs::write(path, body).expect("settings written");
        };
        assert!(!approves(false), "no setting asks");
        save(&app_settings, "auto");
        assert!(approves(false), "the app's setting");
        assert!(!approves(true), "a dry run");
        save(&tmp.path().join("settings.json"), "review");
        assert!(!approves(false), "the project's value wins");
    }

    #[test]
    fn the_saved_colour_chain_is_outside_the_project_and_per_project() {
        let tmp = tempfile::tempdir().expect("a temp dir");
        let app_cache = tmp.path().join("app").join("cache");
        let (one, two) = (tmp.path().join("one"), tmp.path().join("two"));
        std::fs::create_dir_all(&one).expect("project one");
        std::fs::create_dir_all(&two).expect("project two");

        let (root, id) = saved_chain_location(&app_cache, &one);
        assert!(root.starts_with(&app_cache));
        assert!(!root.starts_with(&one));
        let respelled = one.join("..").join("one");
        assert_eq!(
            saved_chain_location(&app_cache, &respelled),
            (root, id.clone())
        );
        assert_ne!(saved_chain_location(&app_cache, &two).1, id);
    }

    #[test]
    fn project_then_recipe_then_app() {
        let mut settings = object(json!({
            "audio_preset": "",
            "recipe": {"finish": {"audio": "podcast", "color": "warm"}, "captions": {"on": false}},
        }));
        let app = object(json!({"color_preset": "cool", "lut_path": "a.cube", "other": 1}));
        let keys = [
            "audio_preset",
            "color_preset",
            "lut_path",
            "burn_captions",
            "other_unset",
        ];
        resolve_finishing(&mut settings, &app, &keys);
        assert_eq!(settings["audio_preset"], "");
        assert_eq!(settings["color_preset"], "warm");
        assert_eq!(settings["lut_path"], "a.cube");
        assert_eq!(settings["burn_captions"], false);
        assert!(!settings.contains_key("other"));
        assert!(!captions_burn(&settings));
    }

    #[test]
    fn a_retired_encoder_is_auto_and_an_empty_one_says_nothing() {
        assert_eq!(
            encoder_setting(&object(json!({"encoder": "libx264"}))),
            Some(EncoderChoice::Auto)
        );
        assert_eq!(encoder_setting(&object(json!({"encoder": ""}))), None);
    }
}
