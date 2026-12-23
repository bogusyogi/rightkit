// CloudKit wire schema of a desktop ingestion app's phone -> Mac queue and transcript library.
// The record types, field keys, record-name prefixes and tombstone convention are also written by the
// desktop side; both must stay equal. TEXT ONLY: media never syncs.

import Foundation

public enum IngestCloud {
    public enum RecordType {
        public static let queueRequest = "QueueRequest"
        public static let transcript = "Transcript"
        public static let device = "Device"
    }

    /// Records larger than this move their body into a CKAsset. A CKRecord is
    /// capped at 1 MB total, and a long podcast transcript exceeds that.
    public static let inlineTextLimitBytes = 200_000

    public static func newID() -> String { UUID().uuidString.lowercased() }
}

// MARK: - QueueRequest

public enum QueueRequestMode: String, Codable, Equatable, Sendable {
    case transcribe
    case downloadAudio = "download_audio"
    case downloadVideo = "download_video"
    case transcribeAndDownload = "both"

    /// Any mode that saves media on the Mac. The phone never saves media, so
    /// these always route to the Mac (the media itself never syncs back).
    public var savesMedia: Bool { self != .transcribe }
}

public enum QueueRequestStatus: String, Codable, Equatable, Sendable {
    case queued
    case running
    case done
    case failed
    case cancelled

    public var isTerminal: Bool { self == .done || self == .failed || self == .cancelled }
}

public struct QueueRequestPayload: Equatable, Sendable {
    public var id: String
    public var url: String
    public var mode: QueueRequestMode
    /// Wire string matching the desktop MediaSpec snake_case values
    /// ("p720", "p1080", "p2160", "source", "best", "compact"); nil = default.
    public var quality: String?
    public var createdAt: Date
    public var requestingDevice: String
    public var status: QueueRequestStatus
    public var statusDetail: String?
    /// Transcript record id once the Mac finished (links request -> transcript).
    public var itemID: String?
    public var executingDevice: String?
    public var updatedAt: Date

    public var recordName: String { "qr-" + id }

    public static func recordName(forID id: String) -> String { "qr-" + id }

    public init(
        id: String = IngestCloud.newID(),
        url: String,
        mode: QueueRequestMode = .transcribe,
        quality: String? = nil,
        createdAt: Date = Date(),
        requestingDevice: String,
        status: QueueRequestStatus = .queued,
        statusDetail: String? = nil,
        itemID: String? = nil,
        executingDevice: String? = nil,
        updatedAt: Date = Date()
    ) {
        self.id = id
        self.url = url
        self.mode = mode
        self.quality = quality
        self.createdAt = createdAt
        self.requestingDevice = requestingDevice
        self.status = status
        self.statusDetail = statusDetail
        self.itemID = itemID
        self.executingDevice = executingDevice
        self.updatedAt = updatedAt
    }
}

// MARK: - Transcript

public struct TranscriptPayload: Equatable, Sendable {
    public var id: String
    public var title: String?
    public var text: String
    public var markdown: String?
    /// Timed data as an opaque JSON string (segments); nil when the source had
    /// no timings (macOS CoreML ASR is text-only today).
    public var timedJSON: String?
    /// Source URL or original filename.
    public var source: String
    /// Wire kind string (desktop `Kind`), informational.
    public var kind: String?
    public var durationSeconds: Double?
    public var createdAt: Date
    public var updatedAt: Date
    public var originDeviceID: String
    /// The QueueRequest that produced this transcript, if any.
    public var requestID: String?

    public var recordName: String { id }

    public init(
        id: String,
        title: String? = nil,
        text: String,
        markdown: String? = nil,
        timedJSON: String? = nil,
        source: String,
        kind: String? = nil,
        durationSeconds: Double? = nil,
        createdAt: Date,
        updatedAt: Date,
        originDeviceID: String,
        requestID: String? = nil
    ) {
        self.id = id
        self.title = title
        self.text = text
        self.markdown = markdown
        self.timedJSON = timedJSON
        self.source = source
        self.kind = kind
        self.durationSeconds = durationSeconds
        self.createdAt = createdAt
        self.updatedAt = updatedAt
        self.originDeviceID = originDeviceID
        self.requestID = requestID
    }
}

// MARK: - Device registration

/// A device announces itself so the phone can tell "no Mac registered" from
/// "Mac registered but asleep" (the latter queues and waits).
public struct DevicePayload: Equatable, Sendable {
    public enum Platform: String, Sendable { case mac, iphone }
    public var id: String
    public var name: String
    public var platform: Platform
    public var lastSeenAt: Date

    public var recordName: String { "device-" + id }

    public init(id: String, name: String, platform: Platform, lastSeenAt: Date = Date()) {
        self.id = id
        self.name = name
        self.platform = platform
        self.lastSeenAt = lastSeenAt
    }
}
