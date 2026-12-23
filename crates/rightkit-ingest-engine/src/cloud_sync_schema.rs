//! `cloud_sync_schema` — the CloudKit wire schema for WS-12, mirrored in Rust.
//! Moved from the shell's `cloud_sync::schema` (#27).
//!
//! KEEP IN SYNC with the iPhone source of truth:
//!   the phone app's record definitions
//! The record names, field keys, tombstone convention, and status/mode raw
//! strings below are the contract with the iOS app; both sides pin them with
//! unit tests. The Swift file's header is authoritative.
//!
//! Records are expressed as a transport-neutral [`RawRecord`] +
//! [`FieldValue`] map (owned by `rightkit-sync`) so the schema codec is fully
//! testable on any platform; the CloudKit helper is pure plumbing between this
//! map and `CKRecord` fields.
//!
//! Transport: CloudKit PRIVATE database, the user's own Apple Account, one
//! custom zone. No server of ours. TEXT ONLY — media never syncs.

use std::collections::BTreeMap;

/// The record model is the RightKit sync crate's (`rightkit-sync`): the same
/// `Text`/`I64`/`F64`/`Date`(epoch ms)/`Bytes`(CKAsset) field kinds the
/// desktop codec always used, plus the crate's `change_tag`. Re-exported so
/// the codec below and its callers keep one path.
pub use rightkit_sync::{FieldValue, RawRecord};

pub mod record_type {
    pub const QUEUE_REQUEST: &str = "QueueRequest";
    pub const TRANSCRIPT: &str = "Transcript";
    pub const DEVICE: &str = "Device";
}

/// Bodies larger than this move out of inline fields into an asset. The
/// 1 MB record cap makes this mandatory for long transcripts.
pub const INLINE_TEXT_LIMIT_BYTES: usize = 200_000;

/// The schema id format is a "lowercased UUID string" on iOS (`UUID().uuidString.lowercased()`):
/// the owner's `rightkit_logs::identity::random_uuid` (RFC 4122 v4 from the OS source, hyphenated,
/// lowercase).
pub fn new_id() -> String {
    rightkit_logs::identity::random_uuid()
}

// ---------------------------------------------------------------------------
// QueueRequest
// ---------------------------------------------------------------------------

#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub enum QueueRequestMode {
    #[serde(rename = "transcribe")]
    Transcribe,
    #[serde(rename = "download_audio")]
    DownloadAudio,
    #[serde(rename = "download_video")]
    DownloadVideo,
    #[serde(rename = "both")]
    TranscribeAndDownload,
    /// #264: standalone image download (`MediaAction::Images`).
    #[serde(rename = "images")]
    Images,
}

impl QueueRequestMode {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Transcribe => "transcribe",
            Self::DownloadAudio => "download_audio",
            Self::DownloadVideo => "download_video",
            Self::TranscribeAndDownload => "both",
            Self::Images => "images",
        }
    }

    pub fn from_tag(s: &str) -> Option<Self> {
        Some(match s {
            "transcribe" => Self::Transcribe,
            "download_audio" => Self::DownloadAudio,
            "download_video" => Self::DownloadVideo,
            "both" => Self::TranscribeAndDownload,
            "images" => Self::Images,
            _ => return None,
        })
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub enum QueueRequestStatus {
    #[serde(rename = "queued")]
    Queued,
    #[serde(rename = "running")]
    Running,
    #[serde(rename = "done")]
    Done,
    #[serde(rename = "failed")]
    Failed,
    #[serde(rename = "cancelled")]
    Cancelled,
}

impl QueueRequestStatus {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Queued => "queued",
            Self::Running => "running",
            Self::Done => "done",
            Self::Failed => "failed",
            Self::Cancelled => "cancelled",
        }
    }

    pub fn from_tag(s: &str) -> Option<Self> {
        Some(match s {
            "queued" => Self::Queued,
            "running" => Self::Running,
            "done" => Self::Done,
            "failed" => Self::Failed,
            "cancelled" => Self::Cancelled,
            _ => return None,
        })
    }

    pub fn is_terminal(self) -> bool {
        matches!(self, Self::Done | Self::Failed | Self::Cancelled)
    }
}

#[derive(Debug, Clone, PartialEq, serde::Serialize, serde::Deserialize)]
pub struct QueueRequestPayload {
    pub id: String,
    pub url: String,
    pub mode: QueueRequestMode,
    /// Wire string matching the desktop MediaSpec snake_case values
    /// ("p720", "p1080", "p2160", "source", "best", "compact"); none = default.
    pub quality: Option<String>,
    /// Epoch milliseconds.
    pub created_at_ms: i64,
    pub requesting_device: String,
    pub status: QueueRequestStatus,
    pub status_detail: Option<String>,
    /// Transcript record id once the Mac finished (links request → transcript).
    pub item_id: Option<String>,
    pub executing_device: Option<String>,
    /// Epoch milliseconds.
    pub updated_at_ms: i64,
}

impl QueueRequestPayload {
    pub fn record_name(&self) -> String {
        format!("qr-{}", self.id)
    }

    pub fn record_name_for(id: &str) -> String {
        format!("qr-{id}")
    }

    /// Write all fields onto `record` (`.allKeys` save-policy semantics).
    pub fn apply_to(&self, record: &mut RawRecord) {
        let f = &mut record.fields;
        set(f, "id", FieldValue::Text(self.id.clone()));
        set(f, "url", FieldValue::Text(self.url.clone()));
        set(f, "mode", FieldValue::Text(self.mode.as_str().into()));
        set_opt(f, "quality", self.quality.clone());
        set(f, "createdAt", FieldValue::Date(self.created_at_ms));
        set(
            f,
            "requestingDevice",
            FieldValue::Text(self.requesting_device.clone()),
        );
        set(f, "status", FieldValue::Text(self.status.as_str().into()));
        set_opt(f, "statusDetail", self.status_detail.clone());
        set_opt(f, "itemID", self.item_id.clone());
        set_opt(f, "executingDevice", self.executing_device.clone());
        set(f, "updatedAt", FieldValue::Date(self.updated_at_ms));
    }

    /// None for a record that is not a well-formed QueueRequest; callers
    /// quarantine it (count it, never crash, never advance past silently).
    pub fn from_record(record: &RawRecord) -> Option<Self> {
        if record.record_type != record_type::QUEUE_REQUEST {
            return None;
        }
        let created = record
            .date_ms("createdAt")
            .or(record.created_ms)
            .unwrap_or_default();
        Some(Self {
            id: record.text("id")?,
            url: record.text("url")?,
            mode: QueueRequestMode::from_tag(&record.text("mode")?)?,
            quality: record.text("quality"),
            created_at_ms: created,
            requesting_device: record.text("requestingDevice")?,
            status: QueueRequestStatus::from_tag(&record.text("status")?)?,
            status_detail: record.text("statusDetail"),
            item_id: record.text("itemID"),
            executing_device: record.text("executingDevice"),
            updated_at_ms: record
                .date_ms("updatedAt")
                .or(record.modified_ms)
                .unwrap_or(created),
        })
    }
}

// ---------------------------------------------------------------------------
// Transcript
// ---------------------------------------------------------------------------

#[derive(Debug, Clone, PartialEq)]
pub struct TranscriptPayload {
    /// The record name is the id itself.
    pub id: String,
    pub title: Option<String>,
    pub text: String,
    pub markdown: Option<String>,
    /// Timed data as an opaque JSON string; None when the source had none.
    pub timed_json: Option<String>,
    /// Source URL or original filename.
    pub source: String,
    /// Wire kind string (desktop `Kind`), informational.
    pub kind: Option<String>,
    pub duration_s: Option<f64>,
    pub created_at_ms: i64,
    pub updated_at_ms: i64,
    pub origin_device_id: String,
    /// The QueueRequest that produced this transcript, if any.
    pub request_id: Option<String>,
}

impl TranscriptPayload {
    pub fn record_name(&self) -> String {
        self.id.clone()
    }

    /// Every field except the text/markdown bodies. The sync engine has
    /// already set `id`/`createdAt`/`updatedAt` from the header; setting them
    /// again from the same values is a no-op.
    pub fn apply_meta(&self, record: &mut RawRecord) {
        let f = &mut record.fields;
        set(f, "id", FieldValue::Text(self.id.clone()));
        set_opt(f, "title", self.title.clone());
        set(f, "source", FieldValue::Text(self.source.clone()));
        set_opt(f, "kind", self.kind.clone());
        match self.duration_s {
            Some(v) => set(f, "durationSeconds", FieldValue::F64(v)),
            None => {
                f.remove("durationSeconds");
            }
        };
        set(f, "createdAt", FieldValue::Date(self.created_at_ms));
        set(f, "updatedAt", FieldValue::Date(self.updated_at_ms));
        f.remove("deletedAt");
        set(
            f,
            "originDeviceID",
            FieldValue::Text(self.origin_device_id.clone()),
        );
        set_opt(f, "requestID", self.request_id.clone());
        set_opt(f, "timedJSON", self.timed_json.clone());
    }

    /// The `text` / `md` body fields: inline up to
    /// [`INLINE_TEXT_LIMIT_BYTES`] UTF-8 bytes, otherwise an asset.
    pub fn apply_body(&self, record: &mut RawRecord) {
        let f = &mut record.fields;
        set_body(f, &self.text, "text", "textAsset");
        match &self.markdown {
            Some(md) => set_body(f, md, "md", "mdAsset"),
            None => {
                f.remove("md");
                f.remove("mdAsset");
            }
        }
    }

    /// Write all fields onto `record` (`.allKeys` save-policy semantics).
    pub fn apply_to(&self, record: &mut RawRecord) {
        self.apply_meta(record);
        self.apply_body(record);
    }

    /// None when the record is malformed or is a tombstone.
    pub fn from_record(record: &RawRecord) -> Option<Self> {
        if record.record_type != record_type::TRANSCRIPT || record.get("deletedAt").is_some() {
            return None;
        }
        let text = body(record, "text", "textAsset")?;
        let created = record
            .date_ms("createdAt")
            .or(record.created_ms)
            .unwrap_or_default();
        Some(Self {
            id: record.text("id")?,
            title: record.text("title"),
            text,
            markdown: body(record, "md", "mdAsset"),
            timed_json: record.text("timedJSON"),
            source: record.text("source")?,
            kind: record.text("kind"),
            duration_s: record.get("durationSeconds").and_then(FieldValue::as_f64),
            created_at_ms: created,
            updated_at_ms: record
                .date_ms("updatedAt")
                .or(record.modified_ms)
                .unwrap_or(created),
            origin_device_id: record
                .text("originDeviceID")
                .unwrap_or_else(|| "unknown".to_string()),
            request_id: record.text("requestID"),
        })
    }
}

fn set_body(f: &mut BTreeMap<String, FieldValue>, value: &str, inline: &str, asset: &str) {
    if value.len() <= INLINE_TEXT_LIMIT_BYTES {
        set(f, inline, FieldValue::Text(value.to_string()));
        f.remove(asset);
    } else {
        set(f, asset, FieldValue::Bytes(value.as_bytes().to_vec()));
        f.remove(inline);
    }
}

fn body(record: &RawRecord, inline: &str, asset: &str) -> Option<String> {
    record
        .get(inline)
        .or_else(|| record.get(asset))
        .and_then(FieldValue::as_text_or_bytes)
}

// ---------------------------------------------------------------------------
// Device registration
// ---------------------------------------------------------------------------

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum DevicePlatform {
    Mac,
    IPhone,
}

impl DevicePlatform {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Mac => "mac",
            Self::IPhone => "iphone",
        }
    }

    pub fn from_tag(s: &str) -> Option<Self> {
        Some(match s {
            "mac" => Self::Mac,
            "iphone" => Self::IPhone,
            _ => return None,
        })
    }
}

/// A device announces itself so the phone can tell "no Mac registered" from
/// "Mac registered but asleep" (the latter queues and waits).
#[derive(Debug, Clone, PartialEq)]
pub struct DevicePayload {
    pub id: String,
    pub name: String,
    pub platform: DevicePlatform,
    /// Epoch milliseconds.
    pub last_seen_at_ms: i64,
}

impl DevicePayload {
    pub fn record_name(&self) -> String {
        format!("device-{}", self.id)
    }

    pub fn apply_to(&self, record: &mut RawRecord) {
        let f = &mut record.fields;
        set(f, "id", FieldValue::Text(self.id.clone()));
        set(f, "name", FieldValue::Text(self.name.clone()));
        set(
            f,
            "platform",
            FieldValue::Text(self.platform.as_str().into()),
        );
        set(f, "lastSeenAt", FieldValue::Date(self.last_seen_at_ms));
    }

    pub fn from_record(record: &RawRecord) -> Option<Self> {
        if record.record_type != record_type::DEVICE {
            return None;
        }
        Some(Self {
            id: record.text("id")?,
            name: record.text("name")?,
            platform: DevicePlatform::from_tag(&record.text("platform")?)?,
            last_seen_at_ms: record
                .date_ms("lastSeenAt")
                .or(record.modified_ms)
                .unwrap_or_default(),
        })
    }
}

fn set(f: &mut BTreeMap<String, FieldValue>, key: &str, value: FieldValue) {
    f.insert(key.to_string(), value);
}

fn set_opt(f: &mut BTreeMap<String, FieldValue>, key: &str, value: Option<String>) {
    match value {
        Some(v) => set(f, key, FieldValue::Text(v)),
        None => {
            f.remove(key);
        }
    };
}

#[cfg(test)]
mod tests {
    //! Wire pins of the record types, field keys, field kinds, body spill rule and tombstone
    //! shape. The phone's codec is the other end of this format; its key list is pinned here.
    use super::*;
    use rightkit_sync::{read_tombstone, write_tombstone};

    #[test]
    fn images_mode_tag_round_trips() {
        assert_eq!(
            QueueRequestMode::from_tag("images"),
            Some(QueueRequestMode::Images)
        );
        assert_eq!(QueueRequestMode::Images.as_str(), "images");
    }

    fn sample() -> TranscriptPayload {
        TranscriptPayload {
            id: "mac-qr-abc".into(),
            title: Some("Title".into()),
            text: "hello".into(),
            markdown: Some("# hello".into()),
            timed_json: Some("[]".into()),
            source: "https://example.com/v".into(),
            kind: Some("youtube".into()),
            duration_s: Some(12.5),
            created_at_ms: 1_700_000_000_000,
            updated_at_ms: 1_700_000_000_500,
            origin_device_id: "dev-1".into(),
            request_id: Some("abc".into()),
        }
    }

    fn keys(record: &RawRecord) -> Vec<String> {
        let mut keys: Vec<String> = record.fields.keys().cloned().collect();
        keys.sort();
        keys
    }

    #[test]
    fn wire_records_keep_their_field_keys_kinds_and_round_trip() {
        // Transcript record: field keys, typed values and round trip.
        {
            let mut record = RawRecord::new(record_type::TRANSCRIPT, "mac-qr-abc");
            sample().apply_to(&mut record);
            let mut expected = vec![
                "id",
                "title",
                "source",
                "kind",
                "durationSeconds",
                "createdAt",
                "updatedAt",
                "originDeviceID",
                "requestID",
                "timedJSON",
                "text",
                "md",
            ];
            expected.sort();
            assert_eq!(keys(&record), expected);
            assert_eq!(
                record.get("createdAt"),
                Some(&FieldValue::Date(1_700_000_000_000))
            );
            assert_eq!(
                record.get("updatedAt"),
                Some(&FieldValue::Date(1_700_000_000_500))
            );
            assert_eq!(record.get("durationSeconds"), Some(&FieldValue::F64(12.5)));
            assert_eq!(record.get("text"), Some(&FieldValue::Text("hello".into())));
            assert!(record.get("deletedAt").is_none());
            assert_eq!(TranscriptPayload::from_record(&record), Some(sample()));
        }

        // Long transcript bodies spill to assets.
        {
            let mut payload = sample();
            payload.text = "x".repeat(INLINE_TEXT_LIMIT_BYTES + 1);
            payload.markdown = None;
            let mut record = RawRecord::new(record_type::TRANSCRIPT, "t");
            payload.apply_to(&mut record);
            assert!(record.get("text").is_none());
            assert!(
                matches!(record.get("textAsset"), Some(FieldValue::Bytes(b)) if b.len() == INLINE_TEXT_LIMIT_BYTES + 1)
            );
            assert!(record.get("md").is_none() && record.get("mdAsset").is_none());
            let decoded = TranscriptPayload::from_record(&record).expect("asset body decodes");
            assert_eq!(decoded.text.len(), INLINE_TEXT_LIMIT_BYTES + 1);
        }

        // Tombstones keep identity fields and clear content.
        {
            let mut record = RawRecord::new(record_type::TRANSCRIPT, "mac-qr-abc");
            sample().apply_to(&mut record);
            write_tombstone(
                &mut record,
                "mac-qr-abc",
                1_700_000_900_000,
                crate::cloud_sync_mapper::TOMBSTONE_KEEP_FIELDS,
            );
            let mut expected = vec![
                "id",
                "updatedAt",
                "deletedAt",
                "createdAt",
                "originDeviceID",
            ];
            expected.sort();
            assert_eq!(keys(&record), expected);
            assert_eq!(
                record.get("updatedAt"),
                Some(&FieldValue::Date(1_700_000_900_000))
            );
            assert_eq!(
                read_tombstone(&record),
                Some(("mac-qr-abc".to_string(), 1_700_000_900_000))
            );
            assert!(TranscriptPayload::from_record(&record).is_none());
        }

        // Queue request and device records.
        {
            let request = QueueRequestPayload {
                id: "r1".into(),
                url: "https://example.com".into(),
                mode: QueueRequestMode::TranscribeAndDownload,
                quality: Some("p1080".into()),
                created_at_ms: 10,
                requesting_device: "phone".into(),
                status: QueueRequestStatus::Running,
                status_detail: Some("Transcribing — 40%".into()),
                item_id: Some("mac-qr-r1".into()),
                executing_device: Some("mac".into()),
                updated_at_ms: 20,
            };
            let mut record = RawRecord::new(record_type::QUEUE_REQUEST, &request.record_name());
            request.apply_to(&mut record);
            let mut expected = vec![
                "id",
                "url",
                "mode",
                "quality",
                "createdAt",
                "requestingDevice",
                "status",
                "statusDetail",
                "itemID",
                "executingDevice",
                "updatedAt",
            ];
            expected.sort();
            assert_eq!(keys(&record), expected);
            assert_eq!(record.record_name, "qr-r1");
            assert_eq!(record.text("mode").as_deref(), Some("both"));
            assert_eq!(QueueRequestPayload::from_record(&record), Some(request));

            let device = DevicePayload {
                id: "mac".into(),
                name: "Studio".into(),
                platform: DevicePlatform::Mac,
                last_seen_at_ms: 5,
            };
            let mut record = RawRecord::new(record_type::DEVICE, &device.record_name());
            device.apply_to(&mut record);
            let mut expected = vec!["id", "name", "platform", "lastSeenAt"];
            expected.sort();
            assert_eq!(keys(&record), expected);
            assert_eq!(record.record_name, "device-mac");
            assert_eq!(DevicePayload::from_record(&record), Some(device));
        }
    }
}
