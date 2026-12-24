//! stremio-core types to the crate's stable camelCase JSON, and stream classification.
//!
//! Mapping goes through each type's own serialisation (the Stremio protocol's JSON), so a field stremio-core
//! renames internally does not change what the app receives.

use std::collections::HashSet;

use serde_json::{json, Map, Value};
use stremio_core::types::addon::Descriptor;
use stremio_core::types::library::LibraryItem;
use stremio_core::types::resource::{MetaItem, MetaItemPreview};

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

fn preview_value(raw: &Value) -> Value {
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
        ],
    );
    if let Some(rating) = links_named(raw, "imdb").into_iter().next() {
        out.insert("imdbRating".into(), rating);
    }
    Value::Object(out)
}

pub fn preview(item: &MetaItemPreview) -> Value {
    preview_value(&serde_json::to_value(item).unwrap_or(Value::Null))
}

pub fn meta(item: &MetaItem) -> Value {
    let raw = serde_json::to_value(item).unwrap_or(Value::Null);
    let mut out = match preview_value(&raw) {
        Value::Object(map) => map,
        _ => Map::new(),
    };
    if let Some(runtime) = raw.get("runtime").filter(|v| !v.is_null()) {
        out.insert("runtime".into(), runtime.clone());
    }
    out.insert("genres".into(), Value::Array(links_named(&raw, "Genres")));
    out.insert("cast".into(), Value::Array(links_named(&raw, "Cast")));
    let videos: Vec<Value> = raw
        .get("videos")
        .and_then(Value::as_array)
        .map(|videos| {
            videos
                .iter()
                .map(|v| {
                    let mut o = pick(
                        v,
                        &["id", "title", "season", "episode", "released", "thumbnail"],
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

pub fn addon(d: &Descriptor) -> Value {
    let catalogs: Vec<Value> = d
        .manifest
        .catalogs
        .iter()
        .map(|c| {
            let required: Vec<String> = c.extra.iter().filter(|p| p.is_required).map(|p| p.name.clone()).collect();
            json!({ "type": c.r#type, "id": c.id, "name": c.name.clone().unwrap_or_else(|| c.id.clone()), "extraRequired": required })
        })
        .collect();
    json!({
        "transportUrl": d.transport_url.as_str(),
        "id": d.manifest.id,
        "name": d.manifest.name,
        "version": d.manifest.version.to_string(),
        "description": d.manifest.description,
        "logo": d.manifest.logo.as_ref().map(|u| u.as_str()),
        "types": d.manifest.types,
        "catalogs": catalogs,
        "official": d.flags.official,
        "protected": d.flags.protected,
    })
}

pub fn library_item(item: &LibraryItem) -> Value {
    json!({
        "id": item.id,
        "type": item.r#type,
        "name": item.name,
        "poster": item.poster.as_ref().map(|u| u.as_str()),
        "lastWatched": item.state.last_watched.map(|t| t.to_rfc3339()),
        "timeOffsetSec": item.state.time_offset / 1000,
        "durationSec": item.state.duration / 1000,
        "videoId": item.state.video_id,
    })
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
