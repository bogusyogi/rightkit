import Foundation

/// Captured audio kept as WAV files so a failed or recovered recording can be retried.
public final class SavedAudioStore: @unchecked Sendable {
    public let maximumSavedCaptures: Int

    private let fileManager = FileManager.default
    private let root: URL
    private let record: @Sendable (String, [String: Any]) -> Void

    public init(
        root: URL,
        maximumSavedCaptures: Int = 50,
        record: @escaping @Sendable (String, [String: Any]) -> Void = { _, _ in }
    ) {
        self.root = root
        self.maximumSavedCaptures = maximumSavedCaptures
        self.record = record
        try? fileManager.createDirectory(at: root, withIntermediateDirectories: true)
    }

    /// ``save(samples:sessionID:)`` off the caller's actor.
    public func saveDetached(samples: [Float], sessionID: String) async -> URL? {
        await Task.detached(priority: .utility) {
            self.save(samples: samples, sessionID: sessionID)
        }.value
    }

    @discardableResult
    public func save(samples: [Float], sessionID: String) -> URL? {
        guard !samples.isEmpty else { return nil }
        let url = url(for: sessionID)
        do {
            try PCMWavWriter.write(
                samples: samples,
                sampleRate: Int(WarmAudioCapture.targetSampleRate),
                to: url
            )
            prune()
            return url
        } catch {
            record("saved_audio_write_failed", [
                "session_id": sessionID,
                "error": error.localizedDescription
            ])
            return nil
        }
    }

    public func url(for sessionID: String) -> URL {
        root.appendingPathComponent("\(sessionID).wav")
    }

    public func delete(sessionID: String) {
        try? fileManager.removeItem(at: url(for: sessionID))
    }

    public func prune() {
        guard let urls = try? fileManager.contentsOfDirectory(
            at: root,
            includingPropertiesForKeys: [.contentModificationDateKey],
            options: [.skipsHiddenFiles]
        ) else { return }
        let sorted = urls.filter { $0.pathExtension == "wav" }.sorted {
            modificationDate(for: $0) > modificationDate(for: $1)
        }
        for url in sorted.dropFirst(maximumSavedCaptures) {
            try? fileManager.removeItem(at: url)
        }
    }

    private func modificationDate(for url: URL) -> Date {
        guard let values = try? url.resourceValues(forKeys: [.contentModificationDateKey]),
              let date = values.contentModificationDate else { return .distantPast }
        return date
    }
}
