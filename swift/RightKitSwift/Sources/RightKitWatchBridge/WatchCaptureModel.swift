import Foundation

/// One finished recording on the watch. The Codable form is the persisted manifest & ledger payload.
public struct WatchCaptureRecording: Codable, Identifiable, Equatable, Sendable {
    public let id: UUID
    public let fileName: String
    public let startedAt: Date
    public let duration: TimeInterval
    public let byteCount: Int64

    public init(id: UUID, fileName: String, startedAt: Date, duration: TimeInterval, byteCount: Int64) {
        self.id = id
        self.fileName = fileName
        self.startedAt = startedAt
        self.duration = duration
        self.byteCount = byteCount
    }

    /// File metadata sent with the transfer; the receiver reads these keys.
    public var transferMetadata: [String: Any] {
        [
            "sourceTag": "appleWatch",
            "id": id.uuidString,
            "startedAt": startedAt.timeIntervalSince1970,
            "duration": duration,
            "byteCount": byteCount,
            "fileName": fileName,
        ]
    }
}

public struct WatchProcessingResult: Equatable, Sendable {
    public let recordingID: String
    public let succeeded: Bool
    public let message: String
    public let preview: String?

    public init(recordingID: String, succeeded: Bool, message: String, preview: String?) {
        self.recordingID = recordingID
        self.succeeded = succeeded
        self.message = message
        self.preview = preview
    }
}

public enum WatchTransferStatus: Equatable, Sendable {
    case idle
    case queued(Int)
    case awaitingAcknowledgement(Int)
    case failed(String, pending: Int)
}

public struct WatchTransferSnapshot: Equatable, Sendable {
    public let status: WatchTransferStatus
    public let pendingCount: Int

    public init(status: WatchTransferStatus, pendingCount: Int) {
        self.status = status
        self.pendingCount = pendingCount
    }
}

/// User-facing text. Hosts pass their own wording.
public struct WatchCaptureMessages: Sendable {
    public var microphonePermission = "Allow microphone access."
    public var recorderUnavailable = "Recorder is unavailable."
    public var startFailed = "Recording could not start."
    public var tooShort = "Recording is too short."
    public var storageFull = "Watch storage is full."
    public var metadataUnavailable = "Recording stopped, but its audio metadata is unavailable. It will be recovered on next launch."
    public var cleanupFailed = "Recording stopped, but its temporary audio could not be removed."
    public var savedAudioUnavailable = "Saved audio unavailable."
    public init() {}
}

public struct WatchCaptureError: LocalizedError, Sendable {
    public enum Kind: Sendable, Equatable {
        case microphonePermission, recorderUnavailable, startFailed, tooShort, storageFull
    }
    public let kind: Kind
    public let errorDescription: String?

    public init(_ kind: Kind, messages: WatchCaptureMessages) {
        self.kind = kind
        switch kind {
        case .microphonePermission: errorDescription = messages.microphonePermission
        case .recorderUnavailable: errorDescription = messages.recorderUnavailable
        case .startFailed: errorDescription = messages.startFailed
        case .tooShort: errorDescription = messages.tooShort
        case .storageFull: errorDescription = messages.storageFull
        }
    }
}

/// `UserDefaults` keys. The defaults are the persisted names of shipped builds.
public struct WatchCaptureKeys: Sendable {
    public var manifest = "watch.recordings.v1"
    public var pendingTransfers = "watch.pending-transfers.v1"
    public var acknowledgedFiles = "watch.acknowledged-files.v1"
    public var processingResults = "watch.processing-results.v1"
    public var lastReachable = "watch.last-reachable-at.v1"
    public var lastRecoveryTelemetry = "watch.recovery-telemetry-at.v1"
    public var pendingFinalization = "watch.pending-finalization.v1"
    public var processingResult = "watch.processing-result.v1"
    public var latestRecordingID = "watch.latest-recording-id.v1"
    public var availableModes = "watch.available-modes.v1"
    public var selectedMode = "watch.selected-mode-id.v1"
    public init() {}
}

/// Host diagnostics. `record` receives event names & JSON-safe fields.
public struct WatchCaptureTelemetry: Sendable {
    public let record: @Sendable (String, [String: Any]) -> Void
    public let flushPending: @Sendable () -> Void
    public let setTransferEnabled: @Sendable (Bool) -> Void

    public init(record: @escaping @Sendable (String, [String: Any]) -> Void = { _, _ in },
                flushPending: @escaping @Sendable () -> Void = {},
                setTransferEnabled: @escaping @Sendable (Bool) -> Void = { _ in }) {
        self.record = record
        self.flushPending = flushPending
        self.setTransferEnabled = setTransferEnabled
    }
}

public struct WatchCaptureConfiguration: Sendable {
    public var delivery: WatchRecordingDelivery
    public var pendingKeys: WatchPendingKeys
    public var pendingPolicy: WatchPendingPolicy
    public var keys = WatchCaptureKeys()
    public var messages = WatchCaptureMessages()
    public var telemetry = WatchCaptureTelemetry()
    /// Application-context key that switches diagnostic transfer on.
    public var telemetryEnabledKey = "watchTelemetryEnabled"
    /// Folder under Documents holding the audio.
    public var directoryName = "Recordings"
    public var fileNamePrefix = "Recording"
    public var stateStore: WatchRecordingStateStore?
    /// WidgetKit kind to reload when recording or pending state changes.
    public var widgetKind: String?

    public init(delivery: WatchRecordingDelivery = .init(), pendingKeys: WatchPendingKeys = .init(),
                pendingPolicy: WatchPendingPolicy = .init()) {
        self.delivery = delivery
        self.pendingKeys = pendingKeys
        self.pendingPolicy = pendingPolicy
    }
}
