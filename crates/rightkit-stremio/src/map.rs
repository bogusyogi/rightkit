//! The Stremio protocol's JSON to the app's stable camelCase JSON, and stream classification.

use std::collections::HashSet;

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

/// One entry per title, holding every episode its duplicates carry.
pub fn merge_episodes(metas: Vec<Value>) -> Vec<Value> {
    let mut out: Vec<Value> = Vec::new();
    for meta in metas {
        let Some(known) = out.iter_mut().find(|m| m["id"] == meta["id"]) else {
            out.push(meta);
            continue;
        };
        let (Some(have), Some(more)) = (known["videos"].as_array_mut(), meta["videos"].as_array())
        else {
            continue;
        };
        for video in more {
            if !have.iter().any(|v| v["id"] == video["id"]) {
                have.push(video.clone());
            }
        }
    }
    out
}

/// What a stream plays through.
#[derive(Debug, Clone, PartialEq)]
pub enum Candidate {
    /// An http(s) URL on the public web the native player opens directly. No server.
    Direct {
        url: String,
        title: Option<String>,
    },
    /// A torrent for the stream server.
    Torrent {
        info_hash: String,
        file_idx: Option<u64>,
        trackers: Vec<String>,
        title: Option<String>,
    },
    /// A page for the browser (an external link or a YouTube video).
    External {
        url: String,
    },
    Unsupported {
        reason: String,
    },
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
        && rightkit_http::urlguard::ensure_public_http_url(&format!("http://{rest}")).is_ok()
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
                        reason: "streams on this computer or a private network are not played"
                            .into(),
                    },
                }
            }
            Ok(u) => Candidate::Unsupported {
                reason: format!("{} links are not played", u.scheme()),
            },
            Err(_) => Candidate::Unsupported {
                reason: "the stream link is not valid".into(),
            },
        };
    }
    if let Some(hash) = text(raw, "infoHash") {
        let ok = hash.len() == 40 && hash.chars().all(|c| c.is_ascii_hexdigit());
        if !ok {
            return Candidate::Unsupported {
                reason: "the torrent hash is not valid".into(),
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
            reason: "the YouTube id is not valid".into(),
        };
    }
    if let Some(url) = text(raw, "externalUrl") {
        return match url::Url::parse(&url) {
            Ok(u) if u.scheme() == "https" => Candidate::External { url },
            _ => Candidate::Unsupported {
                reason: "only https pages open in the browser".into(),
            },
        };
    }
    for (key, what) in [
        ("rarUrls", "RAR archives"),
        ("zipUrls", "ZIP archives"),
        ("7zipUrls", "7-Zip archives"),
        ("tgzUrls", "tar archives"),
        ("tarUrls", "tar archives"),
        ("nzbUrl", "Usenet (NZB) streams"),
        ("nzbUrls", "Usenet (NZB) streams"),
        ("playerFrameUrl", "embedded web players"),
    ] {
        if raw.get(key).is_some() {
            return Candidate::Unsupported {
                reason: format!("{what} are not supported"),
            };
        }
    }
    Candidate::Unsupported {
        reason: "this kind of stream is not supported".into(),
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
        Candidate::Unsupported { reason } => ("unsupported", Some(reason.clone())),
    };
    let mut out = json!({
        "candidateId": candidate_id,
        "addonName": addon_name,
        "name": text(raw, "name"),
        "title": text(raw, "title").or_else(|| text(raw, "description")),
        "kind": kind,
    });
    if let Some(reason) = reason {
        out["reason"] = Value::String(reason);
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
        let merged = merge_episodes(vec![
            json!({"id": "tt1", "videos": [{"id": "tt1:1:1"}]}),
            json!({"id": "tt2", "videos": []}),
            json!({"id": "tt1", "videos": [{"id": "tt1:1:1"}, {"id": "tt1:1:2"}]}),
        ]);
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
