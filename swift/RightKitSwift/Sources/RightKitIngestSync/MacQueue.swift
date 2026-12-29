import Foundation

/// Why a Mac-bound job could not be queued. The host words each case.
public enum MacQueueUnavailable: Equatable, Sendable {
    case syncOff
    case noMacRegistered
    case iCloudUnavailable(String)
    case queueFailed(String)
}

public enum MacQueueOutcome: Equatable, Sendable {
    /// Request saved to the user's private CloudKit zone.
    case queued(requestID: String)
    case unavailable(MacQueueUnavailable)
}

enum MacRouting {
    /// Build the CloudKit request for a Mac-bound job.
    static func request(
        id: String? = nil,
        input: String,
        createdAt: Date,
        deviceID: String,
        mode: QueueRequestMode = .transcribe,
        quality: String? = nil
    ) -> QueueRequestPayload {
        QueueRequestPayload(
            id: id ?? IngestCloud.newID(),
            url: input,
            mode: mode,
            quality: quality,
            createdAt: createdAt,
            requestingDevice: deviceID
        )
    }
}
