//! The acquisition contract's vocabulary: platforms, counter names, provenance methods, the reel decoder's label
//! keys, the sample minimum, retention and the stage order. These are the ScrapeRight contract values, so they live
//! here and not in the host.

/// Platforms a creator may be on (contract 2.1).
pub const ACQ_PLATFORMS: [&str; 3] = ["instagram", "youtube", "tiktok"];

/// Counter names (contract 2.4).
pub const ACQ_COUNTER_NAMES: [&str; 6] = ["plays", "views", "likes", "comments", "shares", "saves"];

/// Counter provenance methods. Only the first two may be correlated with plays; the third is research medians only
/// (decision 1); any other method is stored as forbidden for both.
pub const ACQ_METHOD_OFFICIAL: &str = "official_api_field";
pub const ACQ_METHOD_EXPORT: &str = "user_export_row";
pub const ACQ_METHOD_PUBLIC: &str = "public_page_text";

/// The eight labels of the reel decoder (contract 2.6).
pub const ACQ_LABEL_KEYS: [&str; 8] = [
    "hook",
    "structure",
    "opening",
    "evidence",
    "emotion",
    "advice",
    "topic",
    "cta",
];

/// Fewest items with permitted counters before a median is written (decision 2). A caller may raise it, never lower it.
pub const ACQ_MIN_SAMPLE: i64 = 10;

/// Days raw reference media is kept after download (decision 5).
pub const ACQ_RETENTION_DAYS: i64 = 30;

/// The stages of the acquisition chain after creator intake, in order (contract 1).
pub const ACQ_STAGES: [&str; 6] = [
    "catalogue",
    "media",
    "transcript",
    "labels",
    "correlation",
    "playbook",
];

/// The uses a media record may be offered to for `acquisition.media_use`.
pub const ACQ_MEDIA_TARGETS: [&str; 5] = ["brief", "genright", "cutright", "export", "publish"];
