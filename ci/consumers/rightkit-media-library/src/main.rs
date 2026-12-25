use std::time::{Duration, SystemTime, UNIX_EPOCH};

use rightkit_media_library::{is_imdb_id, provider_offers, Config, Library, Limits};
use serde_json::{json, Value};

fn check(name: &str, ok: bool) {
    if !ok {
        eprintln!("FAIL: {name}");
        std::process::exit(1);
    }
    println!("ok: {name}");
}

fn items(list: Value) -> Vec<Value> {
    list["items"].as_array().cloned().unwrap_or_default()
}

fn config() -> Config {
    Config {
        tmdb_account: "consumer".to_owned(),
        user_agent: "registry-consumer".to_owned(),
        limits: Limits {
            history_cap: 10,
            history_page: 10,
            progress_scan: 10,
            watched_page: 10,
            marked_videos: 10,
            min_resume_sec: 30.0,
            finished: 0.95,
            provider_lookups: 1,
            tmdb_timeout: Duration::from_secs(1),
            tmdb_response_bytes: 1024,
            tmdb_key_bytes: 128,
            service_id_chars: 64,
            url_chars: 512,
            title_chars: 100,
            watchlist_id_chars: 64,
            media_id_chars: 64,
            type_chars: 16,
            name_chars: 100,
        },
    }
}

fn main() {
    let nanos = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .expect("clock after epoch")
        .as_nanos();
    let dir = std::env::temp_dir().join(format!("rk-media-library-{}-{nanos}", std::process::id()));
    std::fs::create_dir_all(&dir).expect("create temp dir");
    let library = match Library::open(&dir.join("library.db"), None, config()) {
        Ok(library) => library,
        Err(e) => {
            eprintln!("FAIL: open: {e}");
            std::process::exit(1);
        }
    };

    check(
        "a plain http page is refused",
        matches!(
            library.record_history(&json!({"serviceId": "a", "url": "http://x.example/"})),
            Err(e) if e.code == "invalid_input"
        ),
    );
    let page = json!({"serviceId": "a", "url": "https://x.example/1", "title": "One"});
    check(
        "a page is recorded once",
        library.record_history(&page).is_ok()
            && library.record_history(&page).is_ok()
            && library.history(None).map(items).is_ok_and(|i| i.len() == 1),
    );
    check(
        "the watchlist adds and removes",
        library
            .watchlist_add(&json!({"id": "tt1", "type": "movie", "name": "A"}))
            .is_ok()
            && library.watchlist().map(items).is_ok_and(|i| i.len() == 1)
            && library.watchlist_remove("tt1").is_ok()
            && library.watchlist().map(items).is_ok_and(|i| i.is_empty()),
    );
    let save = |id: &str, position: f64| {
        library.save_progress(&json!({
            "mediaId": id, "type": "movie", "name": id,
            "positionSec": position, "durationSec": 1000.0,
        }))
    };
    check(
        "progress is saved",
        save("tt1", 500.0).is_ok() && save("tt2", 990.0).is_ok(),
    );
    check(
        "only an unfinished title resumes",
        matches!(library.resume_position("tt1", None), Ok(Some(p)) if p == 500.0)
            && matches!(library.resume_position("tt2", None), Ok(None))
            && library.progress().map(items).is_ok_and(|i| i.len() == 1),
    );
    check(
        "without a credential store TMDB is off",
        library.tmdb_status()["configured"] == false
            && matches!(library.tmdb_set(Some("key")), Err(e) if e.code == "credentials_unavailable"),
    );
    let merged = library.unified(vec![json!({"id": "tt1", "type": "movie"})], Some("in"));
    check(
        "unified search keeps the results and adds no providers",
        merged["results"].as_array().is_some_and(|r| r.len() == 1)
            && merged["providers"].as_object().is_some_and(|p| p.is_empty()),
    );
    let answer = json!({"results": {"IN": {"flatrate": [{"provider_id": 8, "provider_name": "N"}]}}});
    check(
        "provider offers are read per region",
        provider_offers(&answer, "IN").len() == 1 && provider_offers(&answer, "US").is_empty(),
    );
    check(
        "IMDb ids are recognised",
        is_imdb_id("tt0111161") && !is_imdb_id("tmdb:1"),
    );

    drop(library);
    if let Err(e) = std::fs::remove_dir_all(&dir) {
        eprintln!("temp dir left behind: {e}");
    }
    println!("OK rightkit-media-library 0.1.0 (registry consumer, public API)");
}
