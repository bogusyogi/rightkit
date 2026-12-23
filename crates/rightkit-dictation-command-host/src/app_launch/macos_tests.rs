#![cfg(target_os = "macos")]

use super::*;

/// Serializes the tests that write the process-wide shortcut cache.
static SHORTCUT_STATE: std::sync::Mutex<()> = std::sync::Mutex::new(());

fn names(list: &[&str]) -> Vec<String> {
    list.iter().map(|name| name.to_string()).collect()
}

fn set_refresh_times(
    last_success: Option<std::time::Instant>,
    last_attempt: Option<std::time::Instant>,
) {
    *MAC_SHORTCUT_LAST_SUCCESS
        .get_or_init(|| std::sync::Mutex::new(None))
        .lock()
        .expect("last success lock") = last_success;
    *MAC_SHORTCUT_LAST_ATTEMPT
        .get_or_init(|| std::sync::Mutex::new(None))
        .lock()
        .expect("last attempt lock") = last_attempt;
}

fn seed_cache(list: &[&str]) {
    MAC_SHORTCUT_CACHE_GENERATION.fetch_add(1, Ordering::AcqRel);
    *shortcut_cache().write().expect("cache lock") = Some(names(list));
    set_refresh_times(Some(std::time::Instant::now()), None);
}

#[test]
fn failed_scan_falls_back_to_the_cached_snapshot() {
    let cached = names(&["Morning Routine"]);
    assert_eq!(
        resolve_shortcut_with("morning routine", None, Some(&cached)),
        Some("Morning Routine".to_string())
    );
}

#[test]
fn failed_scan_without_a_cache_resolves_nothing() {
    assert_eq!(resolve_shortcut_with("morning routine", None, None), None);
}

#[test]
fn authoritative_empty_scan_beats_the_cache() {
    let cached = names(&["Morning Routine"]);
    assert_eq!(
        resolve_shortcut_with("morning routine", Some(Vec::new()), Some(&cached)),
        None
    );
}

#[test]
fn successful_scan_resolves() {
    assert_eq!(
        resolve_shortcut_with("morning routine", Some(names(&["Morning Routine"])), None),
        Some("Morning Routine".to_string())
    );
}

#[test]
fn matches_common_app_names() {
    let apps: Vec<String> = [
        "Google Chrome",
        "Figma",
        "Visual Studio Code",
        "Spotify",
        "Mail",
    ]
    .iter()
    .map(|s| s.to_string())
    .collect();
    assert_eq!(
        best_match("chrome", &apps).as_deref(),
        Some("Google Chrome")
    );
    assert_eq!(best_match("figma", &apps).as_deref(), Some("Figma"));
    assert_eq!(
        best_match("code", &apps).as_deref(),
        Some("Visual Studio Code")
    );
    assert_eq!(best_match("spotify", &apps).as_deref(), Some("Spotify"));
    // Mishear still resolves.
    assert_eq!(best_match("spotofy", &apps).as_deref(), Some("Spotify"));
}

#[test]
fn stray_dictation_finds_nothing() {
    let apps: Vec<String> = ["Google Chrome", "Figma"]
        .iter()
        .map(|s| s.to_string())
        .collect();
    assert_eq!(best_match("the door", &apps), None);
    assert_eq!(best_match("my report", &apps), None);
}

#[test]
fn short_common_words_do_not_collide() {
    // Real installed-app names that previously mis-fired on short words.
    let apps: Vec<String> = [
        "Microsoft Teams",
        "Microsoft Edge",
        "iTerm2",
        "Logic Pro",
        "Script Editor",
        "Zoom",
    ]
    .iter()
    .map(|s| s.to_string())
    .collect();
    for word in ["mic", "it", "pro", "edit", "loom"] {
        assert_eq!(best_match(word, &apps), None, "{word:?} should not launch");
    }
    // But real app words still resolve.
    assert_eq!(best_match("zoom", &apps).as_deref(), Some("Zoom"));
    assert_eq!(
        best_match("teams", &apps).as_deref(),
        Some("Microsoft Teams")
    );
}

#[test]
fn failed_refresh_does_not_make_old_snapshot_fire_again() {
    let _guard = SHORTCUT_STATE.lock().expect("shortcut state");
    seed_cache(&["Good Night"]);
    let old_success = std::time::Instant::now()
        .checked_sub(SHORTCUT_REFRESH_INTERVAL + std::time::Duration::from_secs(1));
    set_refresh_times(old_success, Some(std::time::Instant::now()));

    assert!(shortcut_cache_is_stale());
    // A failed attempt advances throttle time only; successful snapshot age
    // remains old, so streaming keeps waiting for a retry.
    set_refresh_times(old_success, Some(std::time::Instant::now()));
    assert!(shortcut_cache_is_stale());
}

#[test]
fn stale_background_generation_cannot_replace_authoritative_snapshot() {
    let _guard = SHORTCUT_STATE.lock().expect("shortcut state");
    seed_cache(&["Current"]);
    let generation = MAC_SHORTCUT_CACHE_GENERATION.load(Ordering::Acquire);
    MAC_SHORTCUT_CACHE_GENERATION.fetch_add(1, Ordering::AcqRel);
    store_shortcut_cache(generation, vec!["Stale".to_string()]);

    let cache = shortcut_cache().read().expect("cache lock").clone();
    let cache = cache.expect("snapshot stays ready");
    assert_eq!(
        certain_shortcut_match("current", &cache).as_deref(),
        Some("Current")
    );
    assert_eq!(certain_shortcut_match("stale", &cache), None);
}
