//! The Stremio protocol's JSON to the app's stable camelCase JSON, and stream classification.

use std::collections::{HashMap, HashSet};

use serde_json::{json, Map, Value};

fn pick(from: &Value, keys: &[&str]) -> Map<String, Value> {
    let mut out = Map::new();
    for key in keys {
        if let Some(v) = from.get(*key) {
            if !v.is_null() {
                out.insert((*key).to_owned(), v.clone());
            }
        }
    }
    out
}

fn links_named(raw: &Value, category: &str) -> Vec<Value> {
    raw.get("links")
        .and_then(Value::as_array)
        .map(|links| {
            links
                .iter()
                .filter(|l| {
                    l.get("category")
                        .and_then(Value::as_str)
                        .is_some_and(|c| c.eq_ignore_ascii_case(category))
                })
                .filter_map(|l| l.get("name").cloned())
                .collect()
        })
        .unwrap_or_default()
}

/// The YouTube id of the first trailer, when it is one.
fn trailer(raw: &Value) -> Option<String> {
    raw.get("trailerStreams")?
        .as_array()?
        .iter()
        .filter_map(|t| t.get("ytId").and_then(Value::as_str))
        .find(|id| {
            !id.is_empty()
                && id
                    .chars()
                    .all(|c| c.is_ascii_alphanumeric() || c == '-' || c == '_')
        })
        .map(str::to_owned)
}

/// A catalogue entry, from the protocol's meta preview.
pub fn preview(raw: &Value) -> Value {
    let mut out = pick(
        raw,
        &[
            "id",
            "type",
            "name",
            "poster",
            "background",
            "logo",
            "description",
            "releaseInfo",
            "released",
            "runtime",
        ],
    );
    let genres = links_named(raw, "Genres");
    if !genres.is_empty() {
        out.insert("genres".into(), Value::Array(genres));
    }
    if let Some(trailer) = trailer(raw) {
        out.insert("trailer".into(), Value::String(trailer));
    }
    if let Some(rating) = links_named(raw, "imdb").into_iter().next() {
        out.insert("imdbRating".into(), rating);
    }
    Value::Object(out)
}

/// A title's details and videos, from the protocol's meta item.
pub fn meta(raw: &Value) -> Value {
    let mut out = match preview(raw) {
        Value::Object(map) => map,
        _ => Map::new(),
    };
    out.insert("genres".into(), Value::Array(links_named(raw, "Genres")));
    out.insert("cast".into(), Value::Array(links_named(raw, "Cast")));
    let videos: Vec<Value> = raw
        .get("videos")
        .and_then(Value::as_array)
        .map(|videos| {
            videos
                .iter()
                .map(|v| {
                    let mut o = pick(
                        v,
                        &[
                            "id",
                            "title",
                            "season",
                            "episode",
                            "released",
                            "thumbnail",
                            "overview",
                        ],
                    );
                    if !o.contains_key("title") {
                        if let Some(name) = v.get("name") {
                            o.insert("title".into(), name.clone());
                        }
                    }
                    Value::Object(o)
                })
                .collect()
        })
        .unwrap_or_default();
    out.insert("videos".into(), Value::Array(videos));
    Value::Object(out)
}

/// Merge result lists by type and id, never by title. The first list to carry a title wins.
pub fn merge_by_id(batches: Vec<Vec<Value>>) -> Vec<Value> {
    let mut seen = HashSet::new();
    let mut out = Vec::new();
    for batch in batches {
        for item in batch {
            let Some(id) = item.get("id").and_then(Value::as_str) else {
                continue;
            };
            let key = format!(
                "{}:{}",
                item.get("type").and_then(Value::as_str).unwrap_or(""),
                id
            );
            if seen.insert(key) {
                out.push(item);
            }
        }
    }
    out
}

fn string_id(value: &Value) -> Option<String> {
    value.get("id").and_then(Value::as_str).map(str::to_owned)
}

/// One entry per title id, holding every episode its duplicates carry, in first-seen order. Entries and episodes
/// without a string id are dropped; no more than `max_titles` titles, and `max_videos` episodes of each, are kept.
pub fn merge_episodes(metas: Vec<Value>, max_titles: usize, max_videos: usize) -> Vec<Value> {
    let mut at: HashMap<String, usize> = HashMap::new();
    let mut titles: Vec<(Value, Vec<Value>, HashSet<String>)> = Vec::new();
    for mut meta in metas {
        let Some(id) = string_id(&meta) else {
            continue;
        };
        let videos = meta.get_mut("videos").map(Value::take);
        let index = match at.get(&id) {
            Some(&index) => index,
            None if titles.len() < max_titles => {
                at.insert(id, titles.len());
                titles.push((meta, Vec::new(), HashSet::new()));
                titles.len() - 1
            }
            None => continue,
        };
        let (_, kept, seen) = &mut titles[index];
        if let Some(Value::Array(videos)) = videos {
            for video in videos {
                if kept.len() < max_videos && string_id(&video).is_some_and(|id| seen.insert(id)) {
                    kept.push(video);
                }
            }
        }
    }
    titles
        .into_iter()
        .map(|(mut meta, videos, _)| {
            meta["videos"] = Value::Array(videos);
            meta
        })
        .collect()
}

/// What a stream plays through.
#[derive(Clone, PartialEq)]
pub enum Candidate {
    /// An http(s) URL on the public web the native player opens directly. No server.
    Direct { url: String, title: Option<String> },
    /// A torrent for the stream server.
    Torrent {
        info_hash: String,
        file_idx: Option<u64>,
        trackers: Vec<String>,
        title: Option<String>,
    },
    /// A page for the browser (an external link or a YouTube video).
    External { url: String },
    /// `reason` is a code for the app to word: `private_network`, `unsupported_scheme`, `invalid_link`,
    /// `invalid_hash`, `invalid_youtube_id`, `external_not_https`, `rar`, `zip`, `7zip`, `tar`, `usenet`,
    /// `web_player` or `unknown_kind`.
    Unsupported { reason: &'static str },
}

/// Only the host of an address is shown: the rest of it can carry the person's key.
fn host_of(address: &str) -> String {
    url::Url::parse(address)
        .ok()
        .and_then(|url| url.host_str().map(str::to_owned))
        .unwrap_or_default()
}

impl std::fmt::Debug for Candidate {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Candidate::Direct { url, .. } => f
                .debug_struct("Direct")
                .field("host", &host_of(url))
                .finish_non_exhaustive(),
            Candidate::Torrent {
                info_hash,
                file_idx,
                trackers,
                ..
            } => f
                .debug_struct("Torrent")
                .field("info_hash", info_hash)
                .field("file_idx", file_idx)
                .field(
                    "tracker_hosts",
                    &trackers.iter().map(|t| host_of(t)).collect::<Vec<_>>(),
                )
                .finish_non_exhaustive(),
            Candidate::External { url } => f
                .debug_struct("External")
                .field("host", &host_of(url))
                .finish(),
            Candidate::Unsupported { reason } => f
                .debug_struct("Unsupported")
                .field("reason", reason)
                .finish(),
        }
    }
}

fn text(raw: &Value, key: &str) -> Option<String> {
    raw.get(key).and_then(Value::as_str).map(str::to_owned)
}

/// A tracker the stream server may announce to: a tracker protocol, on the public web. `dht:` entries are no trackers.
fn is_public_tracker(tracker: &str) -> bool {
    let Some((scheme, rest)) = tracker.split_once("://") else {
        return false;
    };
    ["udp", "http", "https", "ws", "wss"]
        .iter()
        .any(|known| scheme.eq_ignore_ascii_case(known))
        && {
            // The host rules of an address and of a name: no private range, single label, `.local` or `.internal`.
            let host = format!("https://{rest}");
            rightkit_http::urlguard::ensure_public_http_url(&host).is_ok()
                && rightkit_http::validate_public_https_url(&host).is_ok()
        }
}

/// Classify one stream as the add-on described it (the Stremio protocol's JSON).
pub fn classify_stream(raw: &Value) -> Candidate {
    let title = text(raw, "title")
        .or_else(|| text(raw, "description"))
        .or_else(|| text(raw, "name"));
    if let Some(url) = text(raw, "url") {
        return match url::Url::parse(&url) {
            Ok(u) if matches!(u.scheme(), "https" | "http") && u.host_str().is_some() => {
                // The player is outside the HTTP client's address policy, so the rule is applied here.
                match rightkit_http::urlguard::ensure_public_http_url(&url) {
                    Ok(()) => Candidate::Direct { url, title },
                    Err(_) => Candidate::Unsupported {
                        reason: "private_network",
                    },
                }
            }
            Ok(_) => Candidate::Unsupported {
                reason: "unsupported_scheme",
            },
            Err(_) => Candidate::Unsupported {
                reason: "invalid_link",
            },
        };
    }
    if let Some(hash) = text(raw, "infoHash") {
        let ok = hash.len() == 40 && hash.chars().all(|c| c.is_ascii_hexdigit());
        if !ok {
            return Candidate::Unsupported {
                reason: "invalid_hash",
            };
        }
        let trackers = raw
            .get("announce")
            .or_else(|| raw.get("sources"))
            .and_then(Value::as_array)
            .map(|a| {
                a.iter()
                    .filter_map(Value::as_str)
                    .map(|s| s.strip_prefix("tracker:").unwrap_or(s).to_owned())
                    .filter(|s| is_public_tracker(s))
                    .collect()
            })
            .unwrap_or_default();
        return Candidate::Torrent {
            info_hash: hash.to_ascii_lowercase(),
            file_idx: raw.get("fileIdx").and_then(Value::as_u64),
            trackers,
            title,
        };
    }
    if let Some(yt) = text(raw, "ytId") {
        if !yt.is_empty()
            && yt
                .chars()
                .all(|c| c.is_ascii_alphanumeric() || c == '-' || c == '_')
        {
            return Candidate::External {
                url: format!("https://www.youtube.com/watch?v={yt}"),
            };
        }
        return Candidate::Unsupported {
            reason: "invalid_youtube_id",
        };
    }
    if let Some(url) = text(raw, "externalUrl") {
        return match url::Url::parse(&url) {
            Ok(u) if u.scheme() == "https" => Candidate::External { url },
            _ => Candidate::Unsupported {
                reason: "external_not_https",
            },
        };
    }
    for (key, reason) in [
        ("rarUrls", "rar"),
        ("zipUrls", "zip"),
        ("7zipUrls", "7zip"),
        ("tgzUrls", "tar"),
        ("tarUrls", "tar"),
        ("nzbUrl", "usenet"),
        ("nzbUrls", "usenet"),
        ("playerFrameUrl", "web_player"),
    ] {
        if raw.get(key).is_some() {
            return Candidate::Unsupported { reason };
        }
    }
    Candidate::Unsupported {
        reason: "unknown_kind",
    }
}

/// The view of a candidate the app gets: no URL, only what it needs to choose.
pub fn candidate_view(
    candidate_id: &str,
    addon_name: &str,
    raw: &Value,
    candidate: &Candidate,
) -> Value {
    let (kind, reason) = match candidate {
        Candidate::Direct { .. } => ("direct", None),
        Candidate::Torrent { .. } => ("torrent", None),
        Candidate::External { .. } => ("external", None),
        Candidate::Unsupported { reason } => ("unsupported", Some(*reason)),
    };
    let mut out = json!({
        "candidateId": candidate_id,
        "addonName": crate::shown(addon_name, 100),
        "name": text(raw, "name"),
        "title": text(raw, "title").or_else(|| text(raw, "description")),
        "kind": kind,
    });
    if let Some(reason) = reason {
        out["reason"] = Value::from(reason);
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    // rk-test: pure
    #[test]
    fn streams_are_classified() {
        assert!(matches!(
            classify_stream(&json!({"url": "https://cdn.example/a.mkv"})),
            Candidate::Direct { .. }
        ));
        assert!(matches!(
            classify_stream(&json!({"url": "file:///etc/passwd"})),
            Candidate::Unsupported { .. }
        ));
        let t = classify_stream(&json!({
            "infoHash": "ABCDEF0123456789ABCDEF0123456789ABCDEF01",
            "fileIdx": 2,
            "sources": ["tracker:udp://tracker.example:80", "dht:abc"],
        }));
        assert_eq!(
            t,
            Candidate::Torrent {
                info_hash: "abcdef0123456789abcdef0123456789abcdef01".into(),
                file_idx: Some(2),
                trackers: vec!["udp://tracker.example:80".into()],
                title: None,
            }
        );
        assert!(matches!(
            classify_stream(&json!({"infoHash": "xyz"})),
            Candidate::Unsupported { .. }
        ));
        assert_eq!(
            classify_stream(&json!({"ytId": "dQw4w9WgXcQ"})),
            Candidate::External {
                url: "https://www.youtube.com/watch?v=dQw4w9WgXcQ".into()
            }
        );
        assert!(matches!(
            classify_stream(&json!({"ytId": "a&b=c"})),
            Candidate::Unsupported { .. }
        ));
        assert!(matches!(
            classify_stream(&json!({"externalUrl": "javascript:alert(1)"})),
            Candidate::Unsupported { .. }
        ));
        assert!(matches!(
            classify_stream(&json!({"rarUrls": []})),
            Candidate::Unsupported { .. }
        ));
    }

    // rk-test: pure
    #[test]
    fn private_addresses_are_neither_played_nor_announced_to() {
        for url in [
            "http://192.168.1.1/x",
            "http://127.0.0.1:11470/x",
            "http://localhost/x",
            "https://[::1]/x",
            "http://169.254.169.254/latest",
        ] {
            assert!(
                matches!(
                    classify_stream(&json!({ "url": url })),
                    Candidate::Unsupported { .. }
                ),
                "{url}"
            );
        }
        assert!(matches!(
            classify_stream(&json!({"url": "http://cdn.example/a.mkv"})),
            Candidate::Direct { .. }
        ));
        let torrent = classify_stream(&json!({
            "infoHash": "abcdef0123456789abcdef0123456789abcdef01",
            "sources": [
                "tracker:udp://10.0.0.1:80",
                "tracker:http://127.0.0.1/announce",
                "tracker:file:///etc/passwd",
                "tracker:https://tracker.example/announce",
            ],
        }));
        assert!(matches!(
            torrent,
            Candidate::Torrent { trackers, .. } if trackers == ["https://tracker.example/announce"]
        ));
    }

    // rk-test: pure
    #[test]
    fn only_trackers_on_public_hosts_are_kept() {
        for (tracker, kept) in [
            ("udp://tracker.example:6969", true),
            ("https://tracker.example/announce", true),
            ("wss://tracker.example", true),
            ("udp://router:6969", false),
            ("udp://nas.local:6969", false),
            ("http://tracker.internal/announce", false),
            ("http://localhost/announce", false),
            ("udp://10.0.0.1:80", false),
            ("http://127.1/announce", false),
            ("file:///etc/passwd", false),
            ("dht:abcdef", false),
        ] {
            assert_eq!(is_public_tracker(tracker), kept, "{tracker}");
        }
    }

    // rk-test: pure
    #[test]
    fn debug_shows_hosts_only() {
        for raw in [
            json!({"url": "https://cdn.example/secret-key/a.mkv"}),
            json!({"externalUrl": "https://cdn.example/secret-key"}),
            json!({"infoHash": "a".repeat(40), "sources": ["tracker:https://t.example/secret-key/announce"]}),
        ] {
            let shown = format!("{:?}", classify_stream(&raw));
            assert!(!shown.contains("secret-key"), "{shown}");
            assert!(shown.contains(".example"), "{shown}");
        }
    }

    // rk-test: pure
    #[test]
    fn candidate_views_carry_no_url() {
        let raw = json!({"url": "https://cdn.example/secret-token/a.mkv", "name": "1080p"});
        let view = candidate_view("abc", "Add-on", &raw, &classify_stream(&raw));
        assert!(!view.to_string().contains("secret-token"));
        assert_eq!(view["kind"], "direct");
    }

    // rk-test: pure
    #[test]
    fn a_title_keeps_what_the_screens_show() {
        let raw = json!({
            "id": "tt1", "type": "series", "name": "A", "runtime": "49 min",
            "released": "2022-02-18T00:00:00Z",
            "links": [
                {"name": "8.6", "category": "imdb", "url": "https://imdb.com/title/tt1"},
                {"name": "Drama", "category": "Genres", "url": "stremio:///discover"},
            ],
            "trailerStreams": [{"ytId": "bad id"}, {"ytId": "xEQP4VVuyrY"}],
            "videos": [{"id": "tt1:1:1", "title": "One", "season": 1, "episode": 1, "overview": "It begins."}],
        });
        let view = preview(&raw);
        assert_eq!(view["imdbRating"], "8.6");
        assert_eq!(view["genres"], json!(["Drama"]));
        assert_eq!(view["runtime"], "49 min");
        assert_eq!(view["released"], "2022-02-18T00:00:00Z");
        assert_eq!(view["trailer"], "xEQP4VVuyrY");
        assert_eq!(meta(&raw)["videos"][0]["overview"], "It begins.");
    }

    // rk-test: pure
    #[test]
    fn episodes_of_one_title_are_merged() {
        let metas = vec![
            json!("not an object"),
            json!(7),
            json!({"videos": []}),
            json!({"id": "tt1", "videos": [{"id": "tt1:1:1"}, {"title": "no id"}]}),
            json!({"id": "tt2", "videos": []}),
            json!({"id": "tt1", "videos": [{"id": "tt1:1:1"}, {"id": "tt1:1:2"}]}),
        ];
        let capped = merge_episodes(metas.clone(), 1, 1);
        assert_eq!(
            capped,
            vec![json!({"id": "tt1", "videos": [{"id": "tt1:1:1"}]})]
        );
        let merged = merge_episodes(metas, 10, 10);
        assert_eq!(merged.len(), 2);
        assert_eq!(
            merged[0]["videos"],
            json!([{"id": "tt1:1:1"}, {"id": "tt1:1:2"}])
        );
    }

    // rk-test: pure
    #[test]
    fn merging_is_by_type_and_id_only() {
        let merged = merge_by_id(vec![
            vec![json!({"id": "tt1", "type": "movie", "name": "A"})],
            vec![
                json!({"id": "tt1", "type": "movie", "name": "A (other add-on)"}),
                json!({"id": "tt1", "type": "series", "name": "A"}),
                json!({"id": "tt2", "type": "movie", "name": "A"}),
            ],
        ]);
        assert_eq!(merged.len(), 3);
        assert_eq!(merged[0]["name"], "A");
    }
}
