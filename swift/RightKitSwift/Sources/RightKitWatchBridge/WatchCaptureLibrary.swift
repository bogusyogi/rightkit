import Foundation

/// The watch's recording manifest & the recovery of recordings interrupted during finalization.
public struct WatchCaptureLibrary: @unchecked Sendable {
    public static let maximumRecords = 250
    private let defaults: UserDefaults
    private let key: String
    private let journal: WatchCaptureJournal
    public let documents: URL
    private let directoryName: String

    public init(defaults: UserDefaults = .standard, keys: WatchCaptureKeys = .init(),
                documents: URL = FileManager.default.urls(for: .documentDirectory, in: .userDomainMask)[0],
                directoryName: String = "Recordings") {
        self.defaults = defaults
        self.key = keys.manifest
        self.journal = WatchCaptureJournal(defaults: defaults, keys: keys)
        self.documents = documents
        self.directoryName = directoryName
    }

    public func directory() throws -> URL {
        let root = documents.appendingPathComponent(directoryName, isDirectory: true)
        try FileManager.default.createDirectory(at: root, withIntermediateDirectories: true)
        return root
    }

    /// The URL of a stored file name under the current sandbox.
    public func url(fileName: String) -> URL {
        WatchRecordingDelivery.restoredURL(fileName: fileName, documents: documents, directoryName: directoryName)
    }

    /// Manifest entries whose audio is still on disk; nil when no manifest can be read.
    public func load() -> [WatchCaptureRecording]? {
        guard let data = defaults.data(forKey: key),
              let decoded = try? JSONDecoder().decode([WatchCaptureRecording].self, from: data)
        else { return nil }
        return decoded.filter { recording in
            guard let directory = try? directory() else { return false }
            return FileManager.default.fileExists(atPath: directory.appendingPathComponent(recording.fileName).path)
        }
    }

    public func persist(_ recordings: [WatchCaptureRecording]) {
        let retained = Array(recordings.prefix(Self.maximumRecords))
        guard let data = try? JSONEncoder().encode(retained) else { return }
        defaults.set(data, forKey: key)
    }

    /// Re-adds & re-queues every journalled recording whose audio exists. The journal entry is
    /// cleared only after `enqueue` returns. A recording that was still running when the app ended has a
    /// journalled length of 0 and is sent only when its file can be read; otherwise the file stays.
    public func recover(into recordings: inout [WatchCaptureRecording],
                        maximumDuration: TimeInterval = WatchRecordingDelivery().maximumDuration,
                        enqueue: (WatchCaptureRecording, URL) -> Void,
                        record: (String, [String: Any]) -> Void) {
        guard let directory = try? directory() else { return }
        let pendingFinalizations = journal.loadPendingFinalizations()
        func length(of pending: WatchFinalizationRecord) -> TimeInterval {
            WatchCaptureLength(
                file: WatchCaptureLength.seconds(in: directory.appendingPathComponent(pending.fileName)),
                clock: pending.duration
            ).reported(maximum: maximumDuration)
        }
        if let newest = pendingFinalizations.first(where: {
            FileManager.default.fileExists(atPath: directory.appendingPathComponent($0.fileName).path) && length(of: $0) > 0
        }) {
            journal.rememberLatestRecordingID(newest.id)
        }
        for pending in pendingFinalizations {
            let fileURL = directory.appendingPathComponent(pending.fileName)
            guard FileManager.default.fileExists(atPath: fileURL.path) else {
                record("recording_orphan_pending", [
                    "recording_id": pending.id.uuidString,
                    "reason": "audio_file_missing",
                ])
                continue
            }
            let recording: WatchCaptureRecording
            if let existing = recordings.first(where: { $0.id == pending.id }) {
                recording = existing
            } else {
                guard let attributes = try? FileManager.default.attributesOfItem(atPath: fileURL.path),
                      let byteCount = (attributes[.size] as? NSNumber)?.int64Value else {
                    record("recording_orphan_pending", [
                        "recording_id": pending.id.uuidString,
                        "reason": "metadata_unavailable",
                    ])
                    continue
                }
                let duration = length(of: pending)
                guard duration > 0 else {
                    record("recording_orphan_pending", [
                        "recording_id": pending.id.uuidString,
                        "reason": "audio_unreadable",
                    ])
                    continue
                }
                recording = WatchCaptureRecording(
                    id: pending.id,
                    fileName: pending.fileName,
                    startedAt: pending.startedAt,
                    duration: duration,
                    byteCount: byteCount
                )
                recordings.insert(recording, at: 0)
                persist(recordings)
            }
            enqueue(recording, fileURL)
            journal.clearPendingFinalization(id: pending.id)
            record("recording_orphan_recovered", [
                "recording_id": pending.id.uuidString,
                "bytes": recording.byteCount,
            ])
        }
    }
}
