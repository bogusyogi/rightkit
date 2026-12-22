import Foundation

/// Written before a recorder stops, so audio survives a termination during finalization.
public struct WatchFinalizationRecord: Codable, Equatable, Sendable {
    public let id: UUID
    public let fileName: String
    public let startedAt: Date
    public let duration: TimeInterval

    public init(id: UUID, fileName: String, startedAt: Date, duration: TimeInterval) {
        self.id = id
        self.fileName = fileName
        self.startedAt = startedAt
        self.duration = duration
    }
}

public struct WatchProcessingResultRecord: Codable, Equatable, Sendable {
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

public struct WatchCaptureJournal: @unchecked Sendable {
    private let defaults: UserDefaults
    private let keys: WatchCaptureKeys

    public init(defaults: UserDefaults = .standard, keys: WatchCaptureKeys = .init()) {
        self.defaults = defaults
        self.keys = keys
    }

    public func savePendingFinalization(_ record: WatchFinalizationRecord) {
        var records = loadPendingFinalizations()
        records.removeAll { $0.id == record.id }
        records.insert(record, at: 0)
        guard let data = try? JSONEncoder().encode(records) else { return }
        defaults.set(data, forKey: keys.pendingFinalization)
    }

    public func loadPendingFinalizations() -> [WatchFinalizationRecord] {
        guard let data = defaults.data(forKey: keys.pendingFinalization) else { return [] }
        return (try? JSONDecoder().decode([WatchFinalizationRecord].self, from: data)) ?? []
    }

    public func clearPendingFinalization(id: UUID? = nil) {
        guard let id else {
            defaults.removeObject(forKey: keys.pendingFinalization)
            return
        }
        var records = loadPendingFinalizations()
        records.removeAll { $0.id == id }
        persistPendingFinalizations(records)
    }

    public func rememberLatestRecordingID(_ id: UUID) {
        defaults.set(id.uuidString, forKey: keys.latestRecordingID)
    }

    public func forgetLatestRecordingID(_ id: String) {
        guard latestRecordingID() == id else { return }
        defaults.removeObject(forKey: keys.latestRecordingID)
    }

    public func latestRecordingID() -> String? {
        defaults.string(forKey: keys.latestRecordingID)
    }

    public func shouldAcceptProcessingResult(recordingID: String) -> Bool {
        if let latest = latestRecordingID() { return latest == recordingID }
        defaults.set(recordingID, forKey: keys.latestRecordingID)
        return true
    }

    public func saveProcessingResult(_ result: WatchProcessingResultRecord) {
        guard let data = try? JSONEncoder().encode(result) else { return }
        defaults.set(data, forKey: keys.processingResult)
    }

    public func loadProcessingResult() -> WatchProcessingResultRecord? {
        guard let data = defaults.data(forKey: keys.processingResult) else { return nil }
        return try? JSONDecoder().decode(WatchProcessingResultRecord.self, from: data)
    }

    public func clearProcessingResult(recordingID: String? = nil) {
        guard let recordingID else {
            defaults.removeObject(forKey: keys.processingResult)
            return
        }
        guard let current = loadProcessingResult(), current.recordingID == recordingID else { return }
        defaults.removeObject(forKey: keys.processingResult)
    }

    private func persistPendingFinalizations(_ records: [WatchFinalizationRecord]) {
        guard !records.isEmpty else {
            defaults.removeObject(forKey: keys.pendingFinalization)
            return
        }
        guard let data = try? JSONEncoder().encode(records) else { return }
        defaults.set(data, forKey: keys.pendingFinalization)
    }
}
